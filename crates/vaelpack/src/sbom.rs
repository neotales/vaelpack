//! Experimental, offline SPDX file inventory, separate from release packaging.
//!
//! This is WIP, not a claim of SPDX conformance. Only caller-selected filenames
//! in the trusted current directory are accepted. Parents, the current directory,
//! the temporary directory, and procfs must not be changed by an adversary.
//! Concurrent mutation of an input can produce a mixed snapshot; both digests
//! nevertheless describe the same snapshot, not necessarily a released file.
//! Callers must choose a different namespace for every distinct document; UUID
//! syntax validation cannot establish global uniqueness. The caller must supply
//! the actual document creation time, not an arbitrary reproducibility timestamp.
use sha1::{Digest, Sha1};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::Path,
};

const MAX_FILES: usize = 128;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug)]
struct InputError<E> {
    name: String,
    operation: &'static str,
    source: E,
}

impl<E> std::fmt::Display for InputError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cannot {} input {:?}", self.operation, self.name)
    }
}

impl<E: std::error::Error + 'static> std::error::Error for InputError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

pub(crate) fn run(args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let mut name = None;
    let mut namespace = None;
    let mut author = None;
    let mut created = None;
    let mut output = None;
    let mut files = Vec::new();
    let mut cargo_lock = None;
    let mut args = args;
    while let Some(option) = args.next() {
        let value = args
            .next()
            .ok_or("missing experimental SBOM option value")?;
        let slot = match option.as_str() {
            "--name" => &mut name,
            "--namespace" => &mut namespace,
            "--author" => &mut author,
            "--created" => &mut created,
            "--out" => &mut output,
            "--cargo-lock" => &mut cargo_lock,
            "--file" => {
                files.push(value);
                continue;
            }
            _ => return Err("unknown experimental SBOM option".into()),
        };
        if slot.replace(value).is_some() {
            return Err("duplicate experimental SBOM option".into());
        }
    }
    let name = name.ok_or("missing name")?;
    let namespace = namespace.ok_or("missing namespace")?;
    let author = author.ok_or("missing author")?;
    let created = created.ok_or("missing creation timestamp")?;
    let output = output.ok_or("missing output")?;
    if !valid_metadata(&name, &namespace, &author, &created) {
        return Err("invalid experimental SBOM metadata".into());
    }
    if let Some(lock) = cargo_lock {
        if !files.is_empty() {
            return Err("select either a Cargo lockfile or files".into());
        }
        preflight(std::slice::from_ref(&lock), &output)?;
        let document = cargo_document(&lock, &name, &namespace, &author, &created)?;
        write_document(&document, &output)?;
        eprintln!("experimental SBOM WIP: Cargo.lock package inventory only");
        return Ok(());
    }
    files.sort();
    preflight(&files, &output)?;
    let mut entries = Vec::with_capacity(files.len());
    let mut describes = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let mut snapshot = snapshot_input(file)?;
        let sha256 = snapshot.metadata().sha256.clone();
        let mut sha1 = Sha1::new();
        let mut buffer = [0_u8; 8192];
        loop {
            let count = snapshot.read(&mut buffer).map_err(|source| InputError {
                name: file.clone(),
                operation: "read snapshot of",
                source,
            })?;
            if count == 0 {
                break;
            }
            sha1.update(&buffer[..count]);
        }
        let id = format!("SPDXRef-File-{}", index + 1);
        describes.push(serde_json::json!({
            "spdxElementId": "SPDXRef-DOCUMENT",
            "relationshipType": "DESCRIBES",
            "relatedSpdxElement": id
        }));
        let sha1_hex = hex_lower(&sha1.finalize());
        entries.push(serde_json::json!({
            "SPDXID": id,
            "fileName": format!("./{file}"),
            "checksums": [
                {"algorithm": "SHA1", "checksumValue": sha1_hex},
                {"algorithm": "SHA256", "checksumValue": sha256}
            ],
            "licenseConcluded": "NOASSERTION",
            "licenseInfoInFiles": ["NOASSERTION"],
            "copyrightText": "NOASSERTION"
        }));
    }
    let document = serde_json::json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": name,
        "documentNamespace": namespace,
        "creationInfo": {"created": created, "creators": [format!("Person: {author}"), format!("Tool: vpack-{}", env!("CARGO_PKG_VERSION"))]},
        "comment": "Experimental WIP: inventory of explicitly selected files only; dependencies and supply-chain completeness are not assessed.",
        "files": entries,
        "relationships": describes
    });
    write_document(&document, &output)?;
    eprintln!("experimental SBOM WIP: file inventory only; conformance not verified");
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn valid_metadata(name: &str, namespace: &str, author: &str, created: &str) -> bool {
    valid_text(name) && valid_text(author) && valid_uuid_urn(namespace) && valid_date(created)
}

fn cargo_document(
    lock: &str,
    name: &str,
    namespace: &str,
    author: &str,
    created: &str,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let packages = cargo_lock_packages(lock)?;
    let relationships: Vec<_> = packages
        .iter()
        .map(|package| {
            serde_json::json!({
                "spdxElementId": "SPDXRef-DOCUMENT",
                "relationshipType": "DESCRIBES",
                "relatedSpdxElement": package["SPDXID"]
            })
        })
        .collect();
    Ok(serde_json::json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": name,
        "documentNamespace": namespace,
        "creationInfo": {"created": created, "creators": [format!("Person: {author}"), format!("Tool: vpack-{}", env!("CARGO_PKG_VERSION"))]},
        "comment": "Experimental Cargo.lock package inventory only. The lockfile may be stale; entries include all platforms and development and optional dependencies, not necessarily the built or shipped graph. Not a complete SBOM, provenance, or native library inventory.",
        "packages": packages,
        "relationships": relationships
    }))
}

fn write_document(
    document: &serde_json::Value,
    output: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut temp =
        tempfile::NamedTempFile::new_in(".").map_err(|_| "cannot create temporary output")?;
    serde_json::to_writer_pretty(&mut temp, &document).map_err(|_| "cannot write inventory")?;
    temp.write_all(b"\n")
        .map_err(|_| "cannot write inventory")?;
    temp.persist_noclobber(output)
        .map_err(|_| "cannot create output without overwriting")?;
    Ok(())
}

// The lockfile is an inventory, not evidence of a resolved build graph. Snapshot
// once and never expose source identifiers or parser diagnostics in the output.
fn cargo_lock_packages(file: &str) -> Result<Vec<serde_json::Value>, Box<dyn std::error::Error>> {
    const MAX_LOCK_BYTES: u64 = 8 * 1024 * 1024;
    const MAX_PACKAGES: usize = 10_000;
    let mut snapshot = vaelpack_github::snapshot(Path::new(file), MAX_LOCK_BYTES)
        .map_err(|_| "cannot snapshot bounded Cargo lockfile")?;
    let mut bytes = Vec::new();
    snapshot
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read Cargo lockfile snapshot")?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid Cargo lockfile")?;
    let lock: toml::Value = toml::from_str(text).map_err(|_| "invalid Cargo lockfile")?;
    let table = lock.as_table().ok_or("invalid Cargo lockfile")?;
    if table
        .keys()
        .any(|key| !matches!(key.as_str(), "version" | "package" | "metadata"))
    {
        return Err("unsupported Cargo lockfile fields".into());
    }
    if table.get("metadata").is_some_and(|value| !value.is_table()) {
        return Err("invalid Cargo lockfile metadata".into());
    }
    if !matches!(
        table.get("version").and_then(toml::Value::as_integer),
        Some(3 | 4)
    ) {
        return Err("unsupported Cargo lockfile version; expected version 3 or 4".into());
    }
    let packages = table
        .get("package")
        .and_then(toml::Value::as_array)
        .ok_or("invalid Cargo lockfile packages")?;
    if packages.is_empty() || packages.len() > MAX_PACKAGES {
        return Err("invalid Cargo lockfile package count".into());
    }
    let mut identities = Vec::with_capacity(packages.len());
    for package in packages {
        let package = package.as_table().ok_or("invalid Cargo lockfile package")?;
        validate_package_fields(package)?;
        let name = package
            .get("name")
            .and_then(toml::Value::as_str)
            .ok_or("invalid Cargo lockfile package name")?;
        let version = package
            .get("version")
            .and_then(toml::Value::as_str)
            .ok_or("invalid Cargo lockfile package version")?;
        let source = match package.get("source") {
            None => None,
            Some(value) => Some(value.as_str().ok_or("invalid Cargo lockfile source")?),
        };
        if name.is_empty()
            || name.len() > 256
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || version.len() > 256
            || semver::Version::parse(version).is_err()
            || source
                .is_some_and(|s| s.is_empty() || s.len() > 4096 || s.chars().any(char::is_control))
        {
            return Err("invalid Cargo lockfile package identity".into());
        }
        identities.push((name, version, source));
    }
    identities.sort_unstable();
    if identities.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("duplicate Cargo lockfile package identity".into());
    }
    Ok(identities
        .iter()
        .enumerate()
        .map(|(index, (name, version, _))| {
            serde_json::json!({
                "SPDXID": format!("SPDXRef-Package-{}", index + 1),
                "name": name,
                "versionInfo": version,
                "downloadLocation": "NOASSERTION",
                "filesAnalyzed": false,
                "licenseConcluded": "NOASSERTION",
                "licenseDeclared": "NOASSERTION",
                "copyrightText": "NOASSERTION"
            })
        })
        .collect())
}

fn validate_package_fields(
    package: &toml::map::Map<String, toml::Value>,
) -> Result<(), Box<dyn std::error::Error>> {
    if package.keys().any(|key| {
        !matches!(
            key.as_str(),
            "name" | "version" | "source" | "checksum" | "dependencies"
        )
    }) {
        return Err("unsupported Cargo lockfile package fields".into());
    }
    if let Some(checksum) = package.get("checksum") {
        let checksum = checksum.as_str().ok_or("invalid Cargo lockfile checksum")?;
        if checksum.len() != 64 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid Cargo lockfile checksum".into());
        }
    }
    if let Some(dependencies) = package.get("dependencies") {
        let dependencies = dependencies
            .as_array()
            .ok_or("invalid Cargo lockfile dependencies")?;
        if dependencies.len() > 10_000
            || dependencies.iter().any(|value| {
                value.as_str().is_none_or(|s| {
                    s.is_empty() || s.len() > 4096 || s.chars().any(char::is_control)
                })
            })
        {
            return Err("invalid Cargo lockfile dependencies".into());
        }
    }
    Ok(())
}

fn snapshot_input(
    file: &str,
) -> Result<vaelpack_github::SnapshotFile, InputError<vaelpack_github::Error>> {
    vaelpack_github::snapshot(Path::new(file), MAX_BYTES).map_err(|source| InputError {
        name: file.to_owned(),
        operation: "snapshot",
        source,
    })
}

fn preflight(files: &[String], output: &str) -> Result<(), Box<dyn std::error::Error>> {
    if files.is_empty() || files.len() > MAX_FILES || !valid_filename(output) {
        return Err("invalid experimental SBOM file selection".into());
    }
    let mut names = HashSet::new();
    #[cfg(unix)]
    let mut identities = HashSet::new();
    for file in files {
        if !valid_filename(file) || !names.insert(file) || file == output {
            return Err("invalid or duplicate input filename".into());
        }
        let metadata = fs::symlink_metadata(file).map_err(|source| InputError {
            name: file.clone(),
            operation: "inspect",
            source,
        })?;
        if !metadata.file_type().is_file() || metadata.len() > MAX_BYTES {
            return Err("input must be a bounded regular file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if !identities.insert((metadata.dev(), metadata.ino())) {
                return Err("input files alias one another".into());
            }
        }
    }
    match fs::symlink_metadata(output) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err("output already exists or cannot be inspected".into()),
    }
}

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value
            .chars()
            .all(|c| !c.is_control() && !matches!(c, '@' | '/' | '\\' | ':' | '='))
}

fn valid_filename(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value != "."
        && value != ".."
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '))
}

fn valid_uuid_urn(value: &str) -> bool {
    let Some(uuid) = value.strip_prefix("urn:uuid:") else {
        return false;
    };
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn valid_date(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
        || ![0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|&i| b[i].is_ascii_digit())
    {
        return false;
    }
    let number = |start: usize, end: usize| value[start..end].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year > 0
        && day > 0
        && day <= days
        && number(11, 13) < 24
        && number(14, 16) < 60
        && number(17, 19) < 60
}
