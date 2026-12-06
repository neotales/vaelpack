use crate::{Error, Package, Plan, io, scoop};
use std::path::Path;

// A deliberately narrower subset of Microsoft's singleton 1.10.0 schema.
fn identifier(value: &str) -> bool {
    let parts: Vec<_> = value.split('.').collect();
    (2..=8).contains(&parts.len())
        && value.len() <= 128
        && !scoop::reserved_device(value)
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 32
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn text(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && !value.trim().is_empty()
        && value.bytes().all(|b| (32..=126).contains(&b))
}

pub(crate) fn validate_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if package.format != "winget" {
            if package.winget.is_some() {
                return Err("winget metadata requires winget format".into());
            }
            continue;
        }
        let m = package.winget.as_ref().ok_or("winget requires metadata")?;
        if !plan.artifacts.is_empty()
            || plan.targets != crate::host_targets()
            || plan.packages.len() != 1
            || !package.artifacts.is_empty()
            || package.target.is_some()
            || package.deb.is_some()
            || package.rpm.is_some()
            || package.pacman.is_some()
            || package.npm.is_some()
            || package.scoop.is_some()
        {
            return Err("winget requires one manifest package and no artifacts or targets".into());
        }
        if !identifier(&m.identifier) {
            return Err("invalid winget identifier".into());
        }
        if plan.project.version.is_empty()
            || plan.project.version.len() > 128
            || !plan
                .project
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        {
            return Err("invalid winget version".into());
        }
        if m.locale != "en-US" {
            return Err("invalid winget locale".into());
        }
        if !text(&m.publisher, 2, 256) {
            return Err("invalid winget publisher".into());
        }
        if !text(&m.name, 2, 256) {
            return Err("invalid winget name".into());
        }
        if !text(&m.license, 3, 512) {
            return Err("invalid winget license".into());
        }
        if !text(&m.description, 3, 256) {
            return Err("invalid winget description".into());
        }
        if !scoop::public_url(&m.url) {
            return Err("winget installer URL must use HTTPS with a DNS-style public-name suffix, labels of at most 63 bytes, and an unescaped path; local-only names, IP literals, ports, credentials, queries, and fragments are unsupported".into());
        }
        if m.sha256.len() != 64 || !m.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid winget SHA256".into());
        }
        if !matches!(m.architecture.as_str(), "x86" | "x64" | "arm" | "arm64") {
            return Err("invalid winget architecture".into());
        }
        if !matches!(m.installer_type.as_str(), "exe" | "msi" | "msix" | "appx") {
            return Err("invalid winget installer_type".into());
        }
    }
    Ok(())
}

pub(crate) fn write(output: &Path, version: &str, package: &Package) -> Result<(), Error> {
    let m = package.winget.as_ref().ok_or("winget requires metadata")?;
    let data = serde_json::json!({
        "PackageIdentifier": m.identifier,
        "PackageVersion": version,
        "PackageLocale": m.locale,
        "Publisher": m.publisher,
        "PackageName": m.name,
        "License": m.license,
        "ShortDescription": m.description,
        "InstallerType": m.installer_type,
        "Installers": [{
            "Architecture": m.architecture,
            "InstallerUrl": m.url,
            "InstallerSha256": m.sha256
        }],
        "ManifestType": "singleton",
        "ManifestVersion": "1.10.0"
    });
    let mut temp = tempfile::NamedTempFile::new_in(output.parent().ok_or("invalid winget output")?)
        .map_err(|e| io("cannot create winget manifest", output, e))?;
    serde_yaml::to_writer(&mut temp, &data).map_err(Error::Yaml)?;
    temp.persist(output)
        .map_err(|e| io("cannot replace winget manifest", output, e.error))?;
    Ok(())
}
