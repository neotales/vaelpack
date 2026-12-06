//! Integrated SPDX 2.3 and `CycloneDX` 1.5 SBOM emission for release outputs.

use crate::Error;
use serde::{Deserialize, Serialize};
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
    }
}
