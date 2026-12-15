use crate::{
    Error, Package, Plan, RemoteInstallerMetadata, io, release_installer, remote_ps1, scoop,
};
use std::{fs, path::Path};

pub(crate) fn validate_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if !matches!(package.format.as_str(), "remote-sh" | "remote-ps1") {
            if package.remote_installer.is_some() {
                return Err(
                    "remote installer metadata requires remote-sh or remote-ps1 format".into(),
                );
            }
            continue;
        }
        let m = package
            .remote_installer
            .as_ref()
            .ok_or("remote installer requires metadata")?;
        if release_installer::is_release(package) {
            if !package.artifacts.is_empty() || package.target.is_some() {
                return Err(
                    "release installers select targets at runtime and take no artifacts".into(),
                );
            }
            release_installer::Release::new(&plan.project, m)?;
            continue;
        }
        if package.format == "remote-ps1" {
            remote_ps1::validate(m, &plan.project.name)?;
            continue;
        }
        if plan.packages.len() != 1
            || !plan.artifacts.is_empty()
            || plan.targets != crate::host_targets()
            || !package.artifacts.is_empty()
            || package.target.is_some()
            || package.deb.is_some()
            || package.rpm.is_some()
            || package.pacman.is_some()
            || package.npm.is_some()
            || package.scoop.is_some()
            || package.winget.is_some()
            || package.brew.is_some()
        {
            return Err("remote installer requires one package and no artifacts, targets, or other metadata".into());
        }
        if !scoop::public_url(&m.url) {
            return Err("invalid remote installer HTTPS URL".into());
        }
        if m.sha256.len() != 64 || !m.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid remote installer SHA256".into());
        }
        if m.name.is_empty()
            || m.name.len() > 100
            || !m.name.as_bytes()[0].is_ascii_alphanumeric()
            || !m
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("invalid remote installer filename".into());
        }
    }
    Ok(())
}

pub(crate) fn write(output: &Path, plan: &Plan, package: &Package) -> Result<(), Error> {
    let meta = package
        .remote_installer
        .as_ref()
        .ok_or("remote installer requires metadata")?;
    if release_installer::is_release(package) {
        release_installer::Release::new(&plan.project, meta)?.write(output, &package.format)
    } else if package.format == "remote-ps1" {
        remote_ps1::write_pinned(output, meta, &plan.project.name)
    } else {
        write_pinned_bash(output, meta)
    }
}

fn write_pinned_bash(output: &Path, m: &RemoteInstallerMetadata) -> Result<(), Error> {
    let digest = m.sha256.to_ascii_lowercase();
    let script = format!(
        r#"#!/usr/bin/env bash
set -eu
# The prefix and bin directory and all their parents must be trusted and not
# concurrently modified. This script does not run the downloaded executable.
[ "$#" -eq 1 ] && [ -n "$1" ] || {{ echo 'usage: installer PREFIX' >&2; exit 1; }}
[ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] || {{ echo 'unsupported target' >&2; exit 1; }}
prefix=$1
while [[ "$prefix" = */ && "$prefix" != / ]]; do prefix=${{prefix%/}}; done
[ ! -L "$prefix" ] && [ -d "$prefix" ] && [ ! -L "$prefix/bin" ] && [ -d "$prefix/bin" ] || {{ echo 'prefix and bin must be existing directories, not symlinks' >&2; exit 1; }}
umask 077
stage=$(mktemp -d -- "$prefix/bin/.vpack.XXXXXXXXXX" 2>/dev/null) || {{ echo 'cannot create staging directory' >&2; exit 1; }}
trap 'rm -rf -- "$stage" 2>/dev/null' EXIT
trap 'exit 1' HUP INT TERM
# Bound writes even when a server does not send Content-Length.
# Bash uses 512-byte units in POSIX mode and 1024-byte units otherwise.
unset POSIXLY_CORRECT
set +o posix
ulimit -f 65536
status=$(curl -q --globoff --proto '=https' --max-redirs 0 --connect-timeout 10 --max-time 120 --max-filesize 67108864 --silent --output "$stage/payload" --write-out '%{{http_code}}' -- '{url}' 2>/dev/null) || {{ echo 'download failed' >&2; exit 1; }}
[ "$status" = 200 ] || {{ echo 'download failed' >&2; exit 1; }}
actual=$(cd -- "$stage" 2>/dev/null && sha256sum -- payload 2>/dev/null) || {{ echo 'cannot hash download' >&2; exit 1; }}
actual=${{actual%% *}}
[ "$actual" = '{digest}' ] || {{ echo 'digest mismatch' >&2; exit 1; }}
chmod 755 -- "$stage/payload" 2>/dev/null || {{ echo 'cannot set executable permissions' >&2; exit 1; }}
# GNU ln -T uses link(2) for a file: creation fails if any destination exists.
ln -T -- "$stage/payload" "$prefix/bin/{name}" 2>/dev/null || {{ echo 'cannot install without replacement' >&2; exit 1; }}
"#,
        url = m.url,
        name = m.name
    );
    fs::write(output, script).map_err(|e| io("cannot write remote installer", output, e))
}
