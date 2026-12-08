use crate::{Error, Plan, ScoopMetadata, io};
use std::{io::Write, path::Path};

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !value.ends_with('.')
        && !reserved_device(value)
}

pub(crate) fn reserved_device(value: &str) -> bool {
    let stem = value.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        && !value.ends_with('.')
}

// A DNS-looking name is not evidence that it resolves to a public address.
pub(crate) fn public_url(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && host.rsplit('.').next().is_some_and(|label| {
            label.bytes().all(|b| b.is_ascii_alphabetic())
                && !["localhost", "local", "internal"]
                    .iter()
                    .any(|suffix| label.eq_ignore_ascii_case(suffix))
        })
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._~-".contains(&b))
        && value.len() <= 2048
}

fn line(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && value.bytes().all(|b| (32..=126).contains(&b))
}

pub(crate) fn validate_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if package.format != "scoop" {
            if package.scoop.is_some() {
                return Err("scoop metadata requires scoop format".into());
            }
            continue;
        }
        let metadata = package.scoop.as_ref().ok_or("scoop requires metadata")?;
        if !package.artifacts.is_empty()
            || package.target.is_some()
            || package.deb.is_some()
            || package.rpm.is_some()
            || package.pacman.is_some()
            || package.npm.is_some()
            || package.winget.is_some()
        {
            return Err(
                "scoop manifests require no artifacts, target, or other package metadata".into(),
            );
        }
        if !identifier(&plan.project.name) {
            return Err("scoop project.name must be a safe non-device filename".into());
        }
        if !version(&plan.project.version) {
            return Err("scoop project.version contains unsupported characters or length".into());
        }
        if !identifier(&metadata.bin) || !metadata.bin.to_ascii_lowercase().ends_with(".exe") {
            return Err("scoop bin must be a safe non-device .exe filename".into());
        }
        if metadata.architectures.is_empty() {
            validate_scoop_arch(&metadata.architecture, &metadata.url, &metadata.sha256)?;
        } else {
            for (arch, spec) in &metadata.architectures {
                validate_scoop_arch(arch, &spec.url, &spec.sha256)?;
                if let Some(bin) = &spec.bin
                    && (!identifier(bin) || !bin.to_ascii_lowercase().ends_with(".exe"))
                {
                    return Err("scoop bin must be a safe non-device .exe filename".into());
                }
            }
        }
        if !public_url(&metadata.homepage) {
            return Err("scoop homepage must use HTTPS with a DNS-style public-name suffix, labels of at most 63 bytes, and an unescaped path; local-only names, IP literals, ports, credentials, queries, and fragments are unsupported".into());
        }
        if let Some(checkver_url) = &metadata.checkver_url
            && !public_url(checkver_url)
        {
            return Err("scoop checkver_url must be a public HTTPS URL".into());
        }
        if !line(&metadata.description) {
            return Err(
                "scoop description must be a nonempty printable single line of at most 512 bytes"
                    .into(),
            );
        }
        if !line(&metadata.license) {
            return Err(
                "scoop license must be a nonempty printable single line of at most 512 bytes"
                    .into(),
            );
        }
    }
    Ok(())
}

fn validate_scoop_arch(arch: &str, url: &str, sha256: &str) -> Result<(), Error> {
    if !matches!(arch, "32bit" | "64bit" | "arm64") {
        return Err("scoop architecture must be 32bit, 64bit, or arm64".into());
    }
    if !public_url(url) {
        return Err("scoop url must use HTTPS with a DNS-style public-name suffix, labels of at most 63 bytes, and an unescaped path; local-only names, IP literals, ports, credentials, queries, and fragments are unsupported".into());
    }
    if !Path::new(url)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Err("scoop url must name a ZIP archive".into());
    }
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("scoop sha256 must contain 64 hexadecimal digits".into());
    }
    Ok(())
}

pub(crate) fn write(output: &Path, version: &str, metadata: &ScoopMetadata) -> Result<(), Error> {
    let mut arch_map = serde_json::Map::new();
    if metadata.architectures.is_empty() {
        arch_map.insert(
            metadata.architecture.clone(),
            serde_json::json!({
                "url": metadata.url,
                "hash": metadata.sha256,
                "bin": metadata.bin
            }),
        );
    } else {
        for (arch, spec) in &metadata.architectures {
            let bin = spec.bin.as_deref().unwrap_or(&metadata.bin);
            arch_map.insert(
                arch.clone(),
                serde_json::json!({
                    "url": spec.url,
                    "hash": spec.sha256,
                    "bin": bin
                }),
            );
        }
    }
    let mut root = serde_json::Map::new();
    root.insert("version".into(), serde_json::json!(version));
    root.insert(
        "description".into(),
        serde_json::json!(metadata.description),
    );
    root.insert("homepage".into(), serde_json::json!(metadata.homepage));
    root.insert("license".into(), serde_json::json!(metadata.license));
    root.insert("architecture".into(), serde_json::Value::Object(arch_map));
    if let Some(checkver_url) = &metadata.checkver_url {
        root.insert(
            "checkver".into(),
            serde_json::json!({
                "url": checkver_url,
                "regex": "v?([\\d.]+)"
            }),
        );
    }
    if let Some(autoupdate_url) = &metadata.autoupdate_url {
        root.insert(
            "autoupdate".into(),
            serde_json::json!({
                "url": autoupdate_url
            }),
        );
    }
    let data = serde_json::Value::Object(root);
    let mut temp = tempfile::NamedTempFile::new_in(output.parent().ok_or("invalid scoop output")?)
        .map_err(|e| io("cannot create scoop manifest", output, e))?;
    serde_json::to_writer_pretty(&mut temp, &data).map_err(Error::Json)?;
    writeln!(temp).map_err(|e| io("cannot write scoop manifest", output, e))?;
    temp.persist(output)
        .map_err(|e| io("cannot replace scoop manifest", output, e.error))?;
    Ok(())
}
