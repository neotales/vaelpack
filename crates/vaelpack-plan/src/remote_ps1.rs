//! Pinned PowerShell installer generation.

use crate::{Error, RemoteInstallerMetadata, io, release_installer};
use std::{fs, path::Path};
use vaelpack_archive::installer;

/// Generates a PowerShell installer for a pinned executable.
///
/// # Errors
/// Returns an error if the metadata is invalid or the installer cannot be written.
pub fn write(dest: &Path, meta: &RemoteInstallerMetadata) -> Result<(), Error> {
    write_pinned(
        dest,
        meta,
        meta.name.strip_suffix(".exe").unwrap_or(&meta.name),
    )
}

pub(crate) fn validate(meta: &RemoteInstallerMetadata, project: &str) -> Result<(), Error> {
    let authority = meta
        .url
        .strip_prefix("https://")
        .and_then(|url| url.split(['/', '?']).next())
        .and_then(|host| meta.url.get(..("https://".len() + host.len())));
    if meta.base_url.is_some()
        || !authority.is_some_and(release_installer::base_url)
        || meta.url.contains(['#', '\\'])
        || !meta.url.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("remote-ps1 requires a safe https:// url".into());
    }
    if meta.sha256.len() != 64 || !meta.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("remote-ps1 requires a 64-character hex sha256".into());
    }
    let name = release_installer::bin_name(meta, project);
    if name.is_empty()
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("remote-ps1 requires a safe destination filename".into());
    }
    release_installer::app_prefix(meta, project)?;
    Ok(())
}

pub(crate) fn write_pinned(
    dest: &Path,
    meta: &RemoteInstallerMetadata,
    project: &str,
) -> Result<(), Error> {
    validate(meta, project)?;
    let settings = [
        ("App", &*release_installer::app_prefix(meta, project)?),
        ("PinnedUrl", &*meta.url),
        ("ExpectedSha256", &*meta.sha256.to_ascii_lowercase()),
        ("Payload", release_installer::bin_name(meta, project)),
    ];
    let body = concat!(
        include_str!("installer/download.ps1"),
        include_str!("installer/pinned.ps1")
    );
    fs::write(dest, installer::powershell(&settings, "", body))
        .map_err(|e| io("cannot write remote-ps1 installer", dest, e))
}
