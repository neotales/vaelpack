//! Integrated SPDX 2.3 and `CycloneDX` 1.5 SBOM emission for release outputs.

use crate::Error;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Pipeline SBOM configuration (`[sbom]` in TOML/YAML or `sbom` in `vpack.ts`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SbomConfig {
    /// SBOM formats to emit: `"spdx"` (SPDX 2.3 JSON) and/or `"cyclonedx"` (`CycloneDX` 1.5 JSON).
    #[serde(default)]
    pub formats: Vec<String>,
    /// Document creator/author (defaults to `"Vaelpack"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Optional SPDX document namespace prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_prefix: Option<String>,
    /// Optional `Cargo.lock` path to include dependency components.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_cargo_lock: Option<PathBuf>,
}

/// Validates an [`SbomConfig`].
///
/// # Errors
/// Returns an error if an unsupported SBOM format is specified.
pub fn validate(config: &SbomConfig) -> Result<(), Error> {
    if config.formats.is_empty() {
        return Err("sbom requires at least one format (spdx or cyclonedx)".into());
    }
    for fmt in &config.formats {
        if !matches!(fmt.as_str(), "spdx" | "cyclonedx") {
            return Err(
                format!("unsupported sbom format {fmt}; expected spdx or cyclonedx").into(),
            );
        }
    }
    Ok(())
}

/// Emits configured SBOM files into `dist` for `outputs` and returns the generated SBOM paths.
///
/// # Errors
/// Returns an error when hashing or writing SBOM documents fails.
pub fn emit_for_release(
    project_name: &str,
    version: &str,
    dist: &Path,
    outputs: &[PathBuf],
    config: &SbomConfig,
) -> Result<Vec<PathBuf>, Error> {
    validate(config)?;
    let author = config.author.as_deref().unwrap_or("Vaelpack");
    let mut file_records = Vec::with_capacity(outputs.len());
    for path in outputs {
        let bytes = fs::read(path).map_err(|e| {
            Error::Invalid(format!(
                "cannot read output for sbom {}: {e}",
                path.display()
            ))
        })?;
        let sha256 = hex_lower(&Sha256::digest(&bytes));
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("invalid output filename for sbom")?
            .to_owned();
        file_records.push((name, sha256, bytes.len()));
    }

    let cargo_deps = match &config.include_cargo_lock {
        Some(lock_path) => parse_cargo_lock_components(lock_path)?,
        None => Vec::new(),
    };

    let mut written = Vec::new();
    for fmt in &config.formats {
        match fmt.as_str() {
            "spdx" => {
                let doc = build_spdx(
                    project_name,
                    version,
                    author,
                    config,
                    &file_records,
                    &cargo_deps,
                );
                let out_path = dist.join(format!("{project_name}-{version}.spdx.json"));
                let text = serde_json::to_string_pretty(&doc).map_err(Error::Json)?;
                fs::write(&out_path, format!("{text}\n"))
                    .map_err(|e| Error::Invalid(format!("cannot write SPDX SBOM: {e}")))?;
                written.push(out_path);
            }
            "cyclonedx" => {
                let doc =
                    build_cyclonedx(project_name, version, author, &file_records, &cargo_deps);
                let out_path = dist.join(format!("{project_name}-{version}.cdx.json"));
                let text = serde_json::to_string_pretty(&doc).map_err(Error::Json)?;
                fs::write(&out_path, format!("{text}\n"))
                    .map_err(|e| Error::Invalid(format!("cannot write CycloneDX SBOM: {e}")))?;
                written.push(out_path);
            }
            other => {
                return Err(format!("unsupported sbom format {other}").into());
            }
        }
    }
    Ok(written)
}

fn build_spdx(
    project_name: &str,
    version: &str,
    author: &str,
    config: &SbomConfig,
    files: &[(String, String, usize)],
    deps: &[(String, String)],
) -> serde_json::Value {
    let ns_prefix = config
        .namespace_prefix
        .as_deref()
        .unwrap_or("https://spdx.org/spdxdocs");
    let namespace = format!("{ns_prefix}/{project_name}-{version}");

    let mut spdx_files = Vec::with_capacity(files.len());
    let mut relationships = Vec::with_capacity(files.len() + deps.len());
    for (idx, (name, sha256, _size)) in files.iter().enumerate() {
        let spdx_id = format!("SPDXRef-File-{}", idx + 1);
        spdx_files.push(serde_json::json!({
            "SPDXID": spdx_id,
            "fileName": format!("./{name}"),
            "checksums": [{ "algorithm": "SHA256", "checksumValue": sha256 }],
            "licenseConcluded": "NOASSERTION",
            "licenseInfoInFiles": ["NOASSERTION"],
            "copyrightText": "NOASSERTION"
        }));
        relationships.push(serde_json::json!({
            "spdxElementId": "SPDXRef-DOCUMENT",
            "relationshipType": "DESCRIBES",
            "relatedSpdxElement": spdx_id
        }));
    }

    let mut packages = Vec::with_capacity(deps.len());
    for (idx, (name, ver)) in deps.iter().enumerate() {
        let pkg_id = format!("SPDXRef-Package-{}", idx + 1);
        packages.push(serde_json::json!({
            "SPDXID": pkg_id,
            "name": name,
            "versionInfo": ver,
            "downloadLocation": "NOASSERTION",
            "filesAnalyzed": false,
            "licenseConcluded": "NOASSERTION",
            "licenseDeclared": "NOASSERTION",
            "copyrightText": "NOASSERTION"
        }));
        relationships.push(serde_json::json!({
            "spdxElementId": "SPDXRef-DOCUMENT",
            "relationshipType": "DESCRIBES",
            "relatedSpdxElement": pkg_id
        }));
    }

    let mut doc = serde_json::json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": format!("{project_name}-{version}"),
        "documentNamespace": namespace,
        "creationInfo": {
            "creators": [
                format!("Organization: {author}"),
                format!("Tool: vpack-{}", env!("CARGO_PKG_VERSION")),
            ]
        },
        "files": spdx_files,
        "relationships": relationships
    });
    if !packages.is_empty() {
        doc["packages"] = serde_json::Value::Array(packages);
    }
    doc
}

/// RFC 4122 DNS namespace UUID bytes.
const DNS_NAMESPACE: [u8; 16] = [
    0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
];

fn uuid_v5(
    project_name: &str,
    version: &str,
    files: &[(String, String, usize)],
    deps: &[(String, String)],
) -> String {
    let mut sorted_files: Vec<_> = files.iter().collect();
    sorted_files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut sorted_deps: Vec<_> = deps.iter().collect();
    sorted_deps.sort();
    sorted_deps.dedup();
    let mut name = format!("{project_name}\n{version}");
    for (file_name, digest, _size) in &sorted_files {
        let _ = std::fmt::Write::write_fmt(&mut name, format_args!("\n{file_name}:{digest}"));
    }
    for (dep_name, dep_version) in &sorted_deps {
        let _ = std::fmt::Write::write_fmt(&mut name, format_args!("\n{dep_name}@{dep_version}"));
    }
    let mut hasher = Sha1::new();
    hasher.update(DNS_NAMESPACE);
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn build_cyclonedx(
    project_name: &str,
    version: &str,
    author: &str,
    files: &[(String, String, usize)],
    deps: &[(String, String)],
) -> serde_json::Value {
    let mut components = Vec::with_capacity(files.len() + deps.len());
    for (name, sha256, _size) in files {
        components.push(serde_json::json!({
            "type": "file",
            "name": name,
            "version": version,
            "hashes": [{ "alg": "SHA-256", "content": sha256 }]
        }));
    }
    for (name, ver) in deps {
        components.push(serde_json::json!({
            "type": "library",
            "name": name,
            "version": ver,
            "purl": format!("pkg:cargo/{name}@{ver}")
        }));
    }
    serde_json::json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": format!("urn:uuid:{}", uuid_v5(project_name, version, files, deps)),
        "version": 1,
        "metadata": {
            "tools": [{
                "vendor": "Neotales",
                "name": "vpack",
                "version": env!("CARGO_PKG_VERSION")
            }],
            "authors": [{ "name": author }],
            "component": {
                "type": "application",
                "name": project_name,
                "version": version
            }
        },
        "components": components
    })
}

fn parse_cargo_lock_components(path: &Path) -> Result<Vec<(String, String)>, Error> {
    let text = fs::read_to_string(path)
        .map_err(|e| Error::Invalid(format!("cannot read Cargo.lock {}: {e}", path.display())))?;
    let parsed: toml::Value = toml::from_str(&text).map_err(Error::Toml)?;
    let mut deps = Vec::new();
    if let Some(packages) = parsed.get("package").and_then(toml::Value::as_array) {
        for pkg in packages {
            if let (Some(name), Some(ver)) = (
                pkg.get("name").and_then(toml::Value::as_str),
                pkg.get("version").and_then(toml::Value::as_str),
            ) {
                deps.push((name.to_owned(), ver.to_owned()));
            }
        }
    }
    deps.sort();
    deps.dedup();
    Ok(deps)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_both_spdx_and_cyclonedx_sboms() {
        let dir = tempfile::tempdir().unwrap();
        let dist = dir.path().join("dist");
        fs::create_dir_all(&dist).unwrap();
        let archive = dist.join("demo-1.0.0.tar.gz");
        fs::write(&archive, b"fake-archive").unwrap();

        let cfg = SbomConfig {
            formats: vec!["spdx".into(), "cyclonedx".into()],
            author: Some("Neotales".into()),
            namespace_prefix: None,
            include_cargo_lock: None,
        };
        let emitted = emit_for_release("demo", "1.0.0", &dist, &[archive], &cfg).unwrap();
        assert_eq!(emitted.len(), 2);

        let spdx: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&emitted[0]).unwrap()).unwrap();
        assert_eq!(spdx["spdxVersion"], "SPDX-2.3");
        assert_eq!(spdx["files"][0]["fileName"], "./demo-1.0.0.tar.gz");

        let cdx: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&emitted[1]).unwrap()).unwrap();
        assert_eq!(cdx["bomFormat"], "CycloneDX");
        assert_eq!(cdx["specVersion"], "1.5");
        assert_eq!(cdx["components"][0]["name"], "demo-1.0.0.tar.gz");
        let serial = cdx["serialNumber"].as_str().unwrap();
        assert!(serial.starts_with("urn:uuid:"), "{serial}");
        assert_eq!(serial.len(), "urn:uuid:".len() + 36);
        let uuid = &serial["urn:uuid:".len()..];
        assert_eq!(uuid.chars().nth(14), Some('5'));
        assert!("89ab".contains(uuid.chars().nth(19).unwrap()));
    }

    #[test]
    fn cyclonedx_serial_number_is_deterministic_uuidv5() {
        let files = vec![("a.tar.gz".to_owned(), "abc".to_owned(), 3usize)];
        let deps = vec![("serde".to_owned(), "1.0.0".to_owned())];
        let first = uuid_v5("demo", "1.0.0", &files, &deps);
        let second = uuid_v5("demo", "1.0.0", &files, &deps);
        assert_eq!(first, second);
        assert_eq!(first, "4f186253-2a0b-5a2a-a240-6eff91f565d4");
        assert_eq!(first.len(), 36);
        assert_eq!(first.chars().nth(14), Some('5'));
        assert!("89ab".contains(first.chars().nth(19).unwrap()));
        let a = build_cyclonedx("demo", "1.0.0", "Vaelpack", &files, &deps);
        let b = build_cyclonedx("demo", "1.0.0", "Vaelpack", &files, &deps);
        assert_eq!(a["serialNumber"], b["serialNumber"]);
        assert!(a["serialNumber"].as_str().unwrap().starts_with("urn:uuid:"));
    }
}
