use crate::{Error, Package, Project, RemoteInstallerMetadata, io};
use regex::Regex;
use std::{fs, path::Path, sync::LazyLock};
use vaelpack_archive::installer;

const TEMPLATE: &str = "{name}-{version}-{os}-{arch}{libc_suffix}.{ext}";
const FIELDS: [&str; 7] = [
    "{name}",
    "{version}",
    "{os}",
    "{arch}",
    "{libc}",
    "{libc_suffix}",
    "{ext}",
];

static BASE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\Ahttps://[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*(?::[0-9]{1,5})?(/[a-zA-Z0-9._~+/-]*)?\z",
    )
    .expect("valid installer URL pattern")
});
static TARGET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(linux-(amd64|amd32|arm64|arm32)(-(glibc|musl))?|(macos|windows)-(amd64|amd32|arm64|arm32))\z")
        .expect("valid installer target pattern")
});

pub(crate) fn is_release(package: &Package) -> bool {
    package
        .remote_installer
        .as_ref()
        .is_some_and(|m| m.base_url.is_some())
}

pub(crate) fn base_url(value: &str) -> bool {
    value.len() <= 2048
        && BASE_URL.is_match(value)
        && !value.split('/').any(|part| matches!(part, "." | ".."))
        && !value
            .strip_prefix("https://")
            .and_then(|v| v.split('/').next())
            .and_then(|v| v.split_once(':'))
            .is_some_and(|(_, port)| port.parse::<u16>().map_or(true, |p| p == 0))
}

fn asset_name(value: &str) -> bool {
    value.len() <= 240
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        && !value.ends_with('.')
}

pub(crate) fn binary_name(value: &str) -> bool {
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    asset_name(value)
        && !value.contains('+')
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

pub(crate) fn app_prefix(meta: &RemoteInstallerMetadata, project: &str) -> Result<String, Error> {
    let Some(prefix) = &meta.env_prefix else {
        return Ok(installer::env_prefix(project));
    };
    if !prefix
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_uppercase() || *b == b'_')
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("invalid remote installer environment prefix".into());
    }
    Ok(prefix.clone())
}

pub(crate) fn bin_name<'a>(meta: &'a RemoteInstallerMetadata, project: &'a str) -> &'a str {
    meta.bin_name.as_deref().unwrap_or_else(|| {
        if meta.name.is_empty() {
            project
        } else {
            &meta.name
        }
    })
}

pub(crate) struct Release<'a> {
    settings: [(&'static str, &'a str); 9],
    env_prefix: String,
    targets: String,
}

impl<'a> Release<'a> {
    pub(crate) fn new(
        project: &'a Project,
        meta: &'a RemoteInstallerMetadata,
    ) -> Result<Self, Error> {
        let base = meta
            .base_url
            .as_deref()
            .filter(|url| base_url(url))
            .ok_or("invalid release installer HTTPS base URL")?;
        if !meta.url.is_empty() || !meta.sha256.is_empty() {
            return Err("release installer base_url cannot be combined with url or sha256".into());
        }
        let bin = bin_name(meta, &project.name);
        let name = if meta.name.is_empty() {
            bin
        } else {
            &meta.name
        };
        let version = meta.version.as_deref().unwrap_or(&project.version);
        let latest = meta.latest_file.as_deref().unwrap_or("latest.txt");
        let checksums = meta.checksums_file.as_deref().unwrap_or("SHA256SUMS.txt");
        let libc = meta.linux_libc.as_deref().unwrap_or("glibc");
        let pattern = meta.archive_template.as_deref().unwrap_or(TEMPLATE);
        if !binary_name(bin) || ![name, latest, checksums].into_iter().all(asset_name) {
            return Err("invalid release installer filename".into());
        }
        if !asset_name(version.strip_prefix('v').unwrap_or(version))
            || !matches!(libc, "glibc" | "musl" | "")
            || !meta.targets.iter().all(|t| TARGET.is_match(t))
        {
            return Err("invalid release installer version, libc, or target".into());
        }
        let sample = FIELDS
            .iter()
            .fold(pattern.to_owned(), |s, field| s.replace(field, "x"));
        if !asset_name(&sample) {
            return Err("invalid release installer archive template".into());
        }
        Ok(Self {
            settings: [
                ("ReleaseBase", base.trim_end_matches('/')),
                ("ReleaseVersion", version),
                ("LatestFile", latest),
                ("ChecksumsFile", checksums),
                ("ArchiveTemplate", pattern),
                ("ReleaseName", name),
                ("ArchiveBin", bin),
                ("AutoExe", if meta.bin_name.is_none() { "1" } else { "0" }),
                ("LinuxLibc", libc),
            ],
            env_prefix: app_prefix(meta, &project.name)?,
            targets: meta.targets.join(" "),
        })
    }

    pub(crate) fn write(&self, output: &Path, format: &str) -> Result<(), Error> {
        let mut settings = self.settings.to_vec();
        settings.push((
            if format == "remote-sh" { "app" } else { "App" },
            &self.env_prefix,
        ));
        settings.push(("ReleaseTargets", &self.targets));
        let script = if format == "remote-sh" {
            installer::bash(&settings, include_str!("installer/release.sh"))
        } else {
            let body = concat!(
                include_str!("installer/download.ps1"),
                include_str!("installer/release.ps1"),
            );
            installer::powershell(
                &settings,
                include_str!("installer/release_parameters.ps1").trim_end(),
                body,
            )
        };
        fs::write(output, script).map_err(|e| io("cannot write release installer", output, e))
    }
}
