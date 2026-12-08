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
        if m.installers.is_empty() {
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
        } else {
            for entry in &m.installers {
                if !scoop::public_url(&entry.url) {
                    return Err("winget installer URL must use HTTPS with a DNS-style public-name suffix, labels of at most 63 bytes, and an unescaped path; local-only names, IP literals, ports, credentials, queries, and fragments are unsupported".into());
                }
                if entry.sha256.len() != 64 || !entry.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err("invalid winget SHA256".into());
                }
                if !matches!(entry.architecture.as_str(), "x86" | "x64" | "arm" | "arm64") {
                    return Err("invalid winget architecture".into());
                }
                if !matches!(
                    entry.installer_type.as_str(),
                    "exe" | "msi" | "msix" | "appx" | "zip" | "portable"
                ) {
                    return Err("invalid winget installer_type".into());
                }
            }
            if let Some(homepage) = &m.homepage
                && !scoop::public_url(homepage)
            {
                return Err("invalid winget homepage URL".into());
            }
            if let Some(pub_url) = &m.publisher_url
                && !scoop::public_url(pub_url)
            {
                return Err("invalid winget publisher_url".into());
            }
        }
    }
    Ok(())
}

fn write_yaml_atomic(output: &Path, data: &serde_json::Value) -> Result<(), Error> {
    let mut temp = tempfile::NamedTempFile::new_in(output.parent().ok_or("invalid winget output")?)
        .map_err(|e| io("cannot create winget manifest", output, e))?;
    serde_yaml::to_writer(&mut temp, data).map_err(Error::Yaml)?;
    temp.persist(output)
        .map_err(|e| io("cannot replace winget manifest", output, e.error))?;
    Ok(())
}

pub(crate) fn write(output: &Path, version: &str, package: &Package) -> Result<(), Error> {
    let m = package.winget.as_ref().ok_or("winget requires metadata")?;
    if m.installers.is_empty() {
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
        return write_yaml_atomic(output, &data);
    }

    let parent = output.parent().ok_or("invalid winget output")?;
    // 1. Version manifest: <id>.yaml
    let version_doc = serde_json::json!({
        "PackageIdentifier": m.identifier,
        "PackageVersion": version,
        "DefaultLocale": m.locale,
        "ManifestType": "version",
        "ManifestVersion": "1.10.0"
    });
    write_yaml_atomic(output, &version_doc)?;

    // 2. Installer manifest: <id>.installer.yaml
    let installers: Vec<serde_json::Value> = m
        .installers
        .iter()
        .map(|entry| {
            let mut obj = serde_json::Map::new();
            obj.insert("Architecture".into(), serde_json::json!(entry.architecture));
            obj.insert(
                "InstallerType".into(),
                serde_json::json!(entry.installer_type),
            );
            obj.insert("InstallerUrl".into(), serde_json::json!(entry.url));
            obj.insert("InstallerSha256".into(), serde_json::json!(entry.sha256));
            if let Some(nested) = &entry.nested_installer_relative_file_path {
                obj.insert("NestedInstallerType".into(), serde_json::json!("portable"));
                let mut nested_item = serde_json::Map::new();
                nested_item.insert("RelativeFilePath".into(), serde_json::json!(nested));
                if let Some(alias) = &entry.portable_command_alias {
                    nested_item.insert("PortableCommandAlias".into(), serde_json::json!(alias));
                }
                obj.insert(
                    "NestedInstallerFiles".into(),
                    serde_json::Value::Array(vec![serde_json::Value::Object(nested_item)]),
                );
            }
            serde_json::Value::Object(obj)
        })
        .collect();
    let installer_doc = serde_json::json!({
        "PackageIdentifier": m.identifier,
        "PackageVersion": version,
        "Installers": installers,
        "ManifestType": "installer",
        "ManifestVersion": "1.10.0"
    });
    write_yaml_atomic(
        &parent.join(format!("{}.installer.yaml", m.identifier)),
        &installer_doc,
    )?;

    // 3. Default locale manifest: <id>.locale.<locale>.yaml
    let mut locale_obj = serde_json::Map::new();
    locale_obj.insert("PackageIdentifier".into(), serde_json::json!(m.identifier));
    locale_obj.insert("PackageVersion".into(), serde_json::json!(version));
    locale_obj.insert("PackageLocale".into(), serde_json::json!(m.locale));
    locale_obj.insert("Publisher".into(), serde_json::json!(m.publisher));
    if let Some(pub_url) = &m.publisher_url {
        locale_obj.insert("PublisherUrl".into(), serde_json::json!(pub_url));
    }
    locale_obj.insert("PackageName".into(), serde_json::json!(m.name));
    if let Some(homepage) = &m.homepage {
        locale_obj.insert("PackageUrl".into(), serde_json::json!(homepage));
    }
    locale_obj.insert("License".into(), serde_json::json!(m.license));
    locale_obj.insert("ShortDescription".into(), serde_json::json!(m.description));
    if !m.tags.is_empty() {
        locale_obj.insert("Tags".into(), serde_json::json!(m.tags));
    }
    locale_obj.insert("ManifestType".into(), serde_json::json!("defaultLocale"));
    locale_obj.insert("ManifestVersion".into(), serde_json::json!("1.10.0"));
    write_yaml_atomic(
        &parent.join(format!("{}.locale.{}.yaml", m.identifier, m.locale)),
        &serde_json::Value::Object(locale_obj),
    )?;
    Ok(())
}
