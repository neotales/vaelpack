//! Docker & OCI image packaging: pure-Rust OCI Image Layout v1.1 tarball, `Dockerfile`, and `docker buildx`.

use crate::{Error, Plan, Target};
use flate2::{Compression, GzBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
};

/// Metadata for generating an OCI Image Layout tarball, `Dockerfile`, or invoking `docker buildx`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockerMetadata {
    /// Image repository name (e.g. `ghcr.io/neotales/myapp`).
    pub image: String,
    /// Image tags (defaults to `[project.version, "latest"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Base image for `Dockerfile` mode (defaults to `"scratch"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_image: Option<String>,
    /// Container `ENTRYPOINT` argv.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrypoint: Vec<String>,
    /// Container default `CMD` argv.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cmd: Vec<String>,
    /// Container `WORKDIR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// Container environment variables (`KEY=VAL`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// OCI image labels.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Exposed container ports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expose: Vec<u16>,
    /// Target image OS (`"linux"` default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Target image CPU architecture (`"amd64"` default; `"x86_64"`/`"aarch64"` normalized).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// Target image CPU variant (e.g. `"v7"` for 32-bit ARM); inferred for `arm32`/`armv7` arches when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// `"oci"` (default, pure-Rust OCI Image Layout v1.1 tarball), `"dockerfile"`, or `"buildx"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Optional explicit path to the `docker` CLI executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker_binary: Option<String>,
}

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn reject_control(field: &str, value: &str) -> Result<(), Error> {
    if has_control(value) {
        return Err(format!("docker {field} must not contain control characters").into());
    }
    Ok(())
}

/// Validates Docker / OCI metadata.
///
/// # Errors
/// Returns an error if `image` is empty, contains control characters, or `mode` is unsupported.
pub fn validate(meta: &DockerMetadata) -> Result<(), Error> {
    if meta.image.trim().is_empty() || meta.image.chars().any(char::is_whitespace) {
        return Err("docker requires a non-empty image reference without whitespace".into());
    }
    reject_control("image", &meta.image)?;
    for tag in &meta.tags {
        reject_control("tags", tag)?;
    }
    if let Some(value) = &meta.base_image {
        reject_control("base_image", value)?;
    }
    if let Some(value) = &meta.workdir {
        reject_control("workdir", value)?;
    }
    if let Some(value) = &meta.os {
        reject_control("os", value)?;
    }
    if let Some(value) = &meta.arch {
        reject_control("arch", value)?;
    }
    if let Some(value) = &meta.variant {
        reject_control("variant", value)?;
    }
    for value in &meta.entrypoint {
        reject_control("entrypoint", value)?;
    }
    for value in &meta.cmd {
        reject_control("cmd", value)?;
    }
    for (key, value) in &meta.env {
        reject_control("env key", key)?;
        reject_control("env value", value)?;
    }
    for (key, value) in &meta.labels {
        reject_control("label key", key)?;
        reject_control("label value", value)?;
    }
    if let Some(mode) = &meta.mode
        && !matches!(mode.as_str(), "oci" | "dockerfile" | "buildx")
    {
        return Err(
            format!("unsupported docker mode {mode}; expected oci, dockerfile, or buildx").into(),
        );
    }
    Ok(())
}

/// Writes an OCI Image Layout tarball, `Dockerfile`, or runs `docker buildx`.
///
/// # Errors
/// Returns an error when validation, archive construction, or `docker buildx` fails.
pub fn write(
    dest: &Path,
    plan: &Plan,
    meta: &DockerMetadata,
    artifacts: &[PathBuf],
    target: Option<&Target>,
) -> Result<(), Error> {
    validate(meta)?;
    let mode = meta.mode.as_deref().unwrap_or("oci");
    match mode {
        "dockerfile" => {
            let df = render_dockerfile(plan, meta, artifacts)?;
            fs::write(dest, df)
                .map_err(|e| Error::Invalid(format!("cannot write Dockerfile: {e}")))?;
            Ok(())
        }
        "buildx" => run_buildx(dest, plan, meta, artifacts, target),
        "oci" => write_oci_layout_tar(dest, plan, meta, artifacts, target),
        _ => unreachable!(),
    }
}

/// Validates a docker artifact basename.
///
/// # Errors
/// Returns an error if the name is empty, `.`/`..`, or contains characters
/// outside ASCII `[A-Za-z0-9._-]`.
pub fn validate_artifact_filename(name: &str) -> Result<(), Error> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    {
        return Err(format!("invalid docker artifact filename: {name:?}").into());
    }
    Ok(())
}

fn artifact_filename(art: &Path) -> Result<&str, Error> {
    let fname = art
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("invalid docker artifact filename")?;
    validate_artifact_filename(fname)?;
    Ok(fname)
}

/// Renders a clean `Dockerfile` copying all artifacts into `/usr/local/bin/`.
///
/// # Errors
/// Returns an error if metadata is invalid or any artifact has an invalid filename.
pub fn render_dockerfile(
    plan: &Plan,
    meta: &DockerMetadata,
    artifacts: &[PathBuf],
) -> Result<String, Error> {
    validate(meta)?;
    let base = meta.base_image.as_deref().unwrap_or("scratch");
    let mut df = String::new();
    let _ = writeln!(
        df,
        "# Generated by vpack for {} {}",
        plan.project.name, plan.project.version
    );
    let _ = writeln!(df, "FROM {base}");
    if let Some(wd) = &meta.workdir {
        let _ = writeln!(df, "WORKDIR {wd}");
    }
    for (k, v) in &meta.labels {
        let _ = writeln!(df, "LABEL \"{k}\"=\"{}\"", v.replace('"', "\\\""));
    }
    for (k, v) in &meta.env {
        let _ = writeln!(df, "ENV {k}=\"{}\"", v.replace('"', "\\\""));
    }
    let mut primary_bin = None;
    for art in artifacts {
        let fname = artifact_filename(art)?;
        if primary_bin.is_none() {
            primary_bin = Some(format!("/usr/local/bin/{fname}"));
        }
        let src = serde_json::to_string(fname).map_err(Error::Json)?;
        let dst = serde_json::to_string(&format!("/usr/local/bin/{fname}")).map_err(Error::Json)?;
        let _ = writeln!(df, "COPY [{src}, {dst}]");
    }
    for port in &meta.expose {
        let _ = writeln!(df, "EXPOSE {port}");
    }
    if !meta.entrypoint.is_empty() {
        let json = serde_json::to_string(&meta.entrypoint).map_err(Error::Json)?;
        let _ = writeln!(df, "ENTRYPOINT {json}");
    } else if let Some(bin) = primary_bin {
        let json = serde_json::to_string(&[bin]).map_err(Error::Json)?;
        let _ = writeln!(df, "ENTRYPOINT {json}");
    }
    if !meta.cmd.is_empty() {
        let json = serde_json::to_string(&meta.cmd).map_err(Error::Json)?;
        let _ = writeln!(df, "CMD {json}");
    }
    Ok(df)
}

fn validate_platform_part(field: &str, value: &str) -> Result<(), Error> {
    if value.is_empty()
        || !value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_' || b == b'-'
        })
    {
        return Err(format!("invalid docker platform {field}: {value:?}").into());
    }
    Ok(())
}

fn validated_platform(
    meta: &DockerMetadata,
    target: Option<&Target>,
) -> Result<(String, String, Option<String>), Error> {
    let (os, arch, variant) = resolve_platform(meta, target);
    validate_platform_part("os", &os)?;
    validate_platform_part("arch", &arch)?;
    if let Some(variant) = &variant {
        validate_platform_part("variant", variant)?;
    }
    Ok((os, arch, variant))
}

fn platform_string(meta: &DockerMetadata, target: Option<&Target>) -> Result<String, Error> {
    let (os, arch, variant) = validated_platform(meta, target)?;
    Ok(match &variant {
        Some(variant) => format!("{os}/{arch}/{variant}"),
        None => format!("{os}/{arch}"),
    })
}

fn run_buildx(
    dest: &Path,
    plan: &Plan,
    meta: &DockerMetadata,
    artifacts: &[PathBuf],
    target: Option<&Target>,
) -> Result<(), Error> {
    validate(meta)?;
    let platform = platform_string(meta, target)?;
    for art in artifacts {
        validate_artifact_filename(
            art.file_name()
                .and_then(|v| v.to_str())
                .ok_or("invalid docker artifact filename")?,
        )?;
    }
    let stage = tempfile::tempdir()
        .map_err(|e| Error::Invalid(format!("cannot create docker build context: {e}")))?;
    let df = render_dockerfile(plan, meta, artifacts)?;
    fs::write(stage.path().join("Dockerfile"), &df)
        .map_err(|e| Error::Invalid(format!("cannot write staged Dockerfile: {e}")))?;
    for art in artifacts {
        let fname = art.file_name().ok_or("invalid docker artifact filename")?;
        fs::copy(art, stage.path().join(fname))
            .map_err(|e| Error::Invalid(format!("cannot stage docker artifact: {e}")))?;
    }
    let tags = effective_tags(plan, meta);
    let mut argv = vec![
        "buildx".to_owned(),
        "build".to_owned(),
        "--platform".to_owned(),
        platform,
    ];
    for tag in &tags {
        argv.push("-t".to_owned());
        argv.push(format!("{}:{tag}", meta.image));
    }
    argv.push("--output".to_owned());
    argv.push(format!("type=oci,dest={}", dest.display()));
    argv.push(stage.path().to_string_lossy().into_owned());

    let bin = meta.docker_binary.as_deref().unwrap_or("docker");
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let options = crate::exec::ExecutionOptions {
        working_directory: Path::new("."),
        environment: &env,
    };
    let status = crate::exec::execute_argv(bin, &argv, &options).map_err(Error::Process)?;
    if !status.success() {
        return Err(format!("docker buildx failed with {status}").into());
    }
    Ok(())
}

/// Maps a raw architecture to the OCI Image Spec architecture and optional variant.
fn normalize_oci_platform(raw: &str) -> (String, Option<&'static str>) {
    let lowered = raw.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "amd64" | "x86_64" | "x64" => ("amd64".into(), None),
        "arm64" | "aarch64" => ("arm64".into(), None),
        "amd32" | "386" | "x86" | "i386" | "i686" | "ia32" => ("386".into(), None),
        "arm32" | "armv7" | "armv7l" | "armv7hl" | "armhf" | "arm" => ("arm".into(), Some("v7")),
        "riscv64" => ("riscv64".into(), None),
        "ppc64le" | "ppc64el" | "powerpc64le" => ("ppc64le".into(), None),
        "s390x" => ("s390x".into(), None),
        _ => (raw.trim().to_owned(), None),
    }
}

fn resolve_platform(
    meta: &DockerMetadata,
    target: Option<&Target>,
) -> (String, String, Option<String>) {
    let os = meta
        .os
        .clone()
        .or_else(|| target.map(|t| t.os.clone()))
        .unwrap_or_else(|| "linux".to_owned());
    let raw_arch = meta
        .arch
        .as_deref()
        .or_else(|| target.map(|t| t.arch.as_str()))
        .unwrap_or("amd64");
    let (arch, inferred_variant) = normalize_oci_platform(raw_arch);
    let variant = meta
        .variant
        .clone()
        .or_else(|| inferred_variant.map(std::borrow::ToOwned::to_owned));
    (os, arch, variant)
}

fn source_date_epoch() -> Option<u64> {
    std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
}

/// Formats epoch seconds as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
fn rfc3339_utc(epoch_secs: u64) -> String {
    let days = i64::try_from(epoch_secs / 86_400).unwrap_or(i64::MAX);
    let secs_of_day = epoch_secs % 86_400;
    // Civil-from-days algorithm (Howard Hinnant), days since 1970-01-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    let (hour, minute, second) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Builds a spec-compliant OCI Image Layout v1.1 tar archive with zero external daemon.
#[allow(clippy::too_many_lines)]
fn write_oci_layout_tar(
    dest: &Path,
    plan: &Plan,
    meta: &DockerMetadata,
    artifacts: &[PathBuf],
    target: Option<&Target>,
) -> Result<(), Error> {
    write_oci_layout_tar_with_epoch(dest, plan, meta, artifacts, target, source_date_epoch())
}

#[allow(clippy::too_many_lines)]
fn write_oci_layout_tar_with_epoch(
    dest: &Path,
    plan: &Plan,
    meta: &DockerMetadata,
    artifacts: &[PathBuf],
    target: Option<&Target>,
    epoch: Option<u64>,
) -> Result<(), Error> {
    let mtime = epoch.unwrap_or(0);
    // 1. Build uncompressed layer tar containing usr/local/bin/<artifact>.
    let mut raw_layer = Vec::new();
    let mut primary_bin = None;
    {
        let mut layer_tar = tar::Builder::new(&mut raw_layer);
        for art in artifacts {
            let fname = artifact_filename(art)?;
            if primary_bin.is_none() {
                primary_bin = Some(format!("/usr/local/bin/{fname}"));
            }
            let bytes = fs::read(art)
                .map_err(|e| Error::Invalid(format!("cannot read oci artifact: {e}")))?;
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            header.set_mtime(mtime);
            header.set_uid(0);
            header.set_gid(0);
            username_header(&mut header);
            header.set_cksum();
            layer_tar
                .append_data(
                    &mut header,
                    format!("usr/local/bin/{fname}"),
                    bytes.as_slice(),
                )
                .map_err(|e| Error::Invalid(format!("cannot add oci layer entry: {e}")))?;
        }
        layer_tar
            .finish()
            .map_err(|e| Error::Invalid(format!("cannot finish oci layer tar: {e}")))?;
    }
    let diff_id = sha256_hex(&raw_layer);

    // 2. Gzip compress layer tar.
    let mut gz_layer = Vec::new();
    {
        let mut encoder = GzBuilder::new()
            .mtime(u32::try_from(mtime).unwrap_or(u32::MAX))
            .write(&mut gz_layer, Compression::default());
        encoder
            .write_all(&raw_layer)
            .map_err(|e| Error::Invalid(format!("cannot gzip oci layer: {e}")))?;
        encoder
            .finish()
            .map_err(|e| Error::Invalid(format!("cannot finalize oci layer gzip: {e}")))?;
    }
    let layer_digest = sha256_hex(&gz_layer);

    // 3. Build OCI Image Config JSON.
    let (os, arch, variant) = validated_platform(meta, target)?;
    let entrypoint: Vec<String> = if !meta.entrypoint.is_empty() {
        meta.entrypoint.clone()
    } else if let Some(bin) = primary_bin {
        vec![bin]
    } else {
        vec![]
    };
    let env_list: Vec<String> = meta.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mut exposed_ports = serde_json::Map::new();
    for port in &meta.expose {
        exposed_ports.insert(format!("{port}/tcp"), serde_json::json!({}));
    }
    let mut labels = meta.labels.clone();
    labels
        .entry("org.opencontainers.image.title".into())
        .or_insert_with(|| plan.project.name.clone());
    labels
        .entry("org.opencontainers.image.version".into())
        .or_insert_with(|| plan.project.version.clone());

    let mut cfg_obj = serde_json::json!({
        "architecture": arch,
        "os": os,
        "config": {
            "Entrypoint": entrypoint,
            "Cmd": meta.cmd,
            "Env": env_list,
            "Labels": labels,
        },
        "rootfs": {
            "type": "layers",
            "diff_ids": [format!("sha256:{diff_id}")]
        },
        "history": [{
            "created_by": format!("vpack {}", env!("CARGO_PKG_VERSION")),
            "empty_layer": false
        }]
    });
    if let Some(variant) = &variant {
        cfg_obj["variant"] = serde_json::Value::String(variant.clone());
    }
    if let Some(created_epoch) = epoch {
        cfg_obj["created"] = serde_json::Value::String(rfc3339_utc(created_epoch));
    }
    if let Some(wd) = &meta.workdir {
        cfg_obj["config"]["WorkingDir"] = serde_json::Value::String(wd.clone());
    }
    if !exposed_ports.is_empty() {
        cfg_obj["config"]["ExposedPorts"] = serde_json::Value::Object(exposed_ports);
    }
    let config_bytes = serde_json::to_vec(&cfg_obj).map_err(Error::Json)?;
    let config_digest = sha256_hex(&config_bytes);

    // 4. Build OCI Image Manifest JSON.
    let manifest_obj = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": format!("sha256:{config_digest}"),
            "size": config_bytes.len()
        },
        "layers": [{
            "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
            "digest": format!("sha256:{layer_digest}"),
            "size": gz_layer.len()
        }]
    });
    let manifest_bytes = serde_json::to_vec(&manifest_obj).map_err(Error::Json)?;
    let manifest_digest = sha256_hex(&manifest_bytes);

    // 5. Build OCI index.json with ref.name annotations for all tags.
    let tags = effective_tags(plan, meta);
    let manifests: Vec<serde_json::Value> = tags
        .iter()
        .map(|tag| {
            let mut platform = serde_json::json!({ "architecture": arch, "os": os });
            if let Some(variant) = &variant {
                platform["variant"] = serde_json::Value::String(variant.clone());
            }
            serde_json::json!({
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "digest": format!("sha256:{manifest_digest}"),
                "size": manifest_bytes.len(),
                "platform": platform,
                "annotations": {
                    "org.opencontainers.image.ref.name": format!("{}:{tag}", meta.image)
                }
            })
        })
        .collect();
    let index_obj = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.index.v1+json",
        "manifests": manifests
    });
    let index_bytes = serde_json::to_vec_pretty(&index_obj).map_err(Error::Json)?;
    let layout_bytes = br#"{"imageLayoutVersion":"1.0.0"}"#;

    // 6. Write complete OCI Image Layout tarball to `dest`.
    let out_file = File::create(dest).map_err(|e| {
        Error::Invalid(format!("cannot create oci archive {}: {e}", dest.display()))
    })?;
    let mut oci_tar = tar::Builder::new(out_file);
    append_tar_bytes(&mut oci_tar, "oci-layout", layout_bytes, mtime)?;
    append_tar_bytes(&mut oci_tar, "index.json", &index_bytes, mtime)?;
    append_tar_dir(&mut oci_tar, "blobs/", mtime)?;
    append_tar_dir(&mut oci_tar, "blobs/sha256/", mtime)?;
    append_tar_bytes(
        &mut oci_tar,
        &format!("blobs/sha256/{config_digest}"),
        &config_bytes,
        mtime,
    )?;
    append_tar_bytes(
        &mut oci_tar,
        &format!("blobs/sha256/{manifest_digest}"),
        &manifest_bytes,
        mtime,
    )?;
    append_tar_bytes(
        &mut oci_tar,
        &format!("blobs/sha256/{layer_digest}"),
        &gz_layer,
        mtime,
    )?;
    oci_tar
        .finish()
        .map_err(|e| Error::Invalid(format!("cannot finalize oci archive: {e}")))?;
    Ok(())
}

fn append_tar_bytes(
    builder: &mut tar::Builder<File>,
    path: &str,
    data: &[u8],
    mtime: u64,
) -> Result<(), Error> {
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(mtime);
    header.set_uid(0);
    header.set_gid(0);
    header.set_cksum();
    builder
        .append_data(&mut header, path, data)
        .map_err(|e| Error::Invalid(format!("cannot write oci entry {path}: {e}")))?;
    Ok(())
}

fn effective_tags(plan: &Plan, meta: &DockerMetadata) -> Vec<String> {
    if meta.tags.is_empty() {
        vec![plan.project.version.clone(), "latest".into()]
    } else {
        meta.tags.clone()
    }
}

fn append_tar_dir(builder: &mut tar::Builder<File>, path: &str, mtime: u64) -> Result<(), Error> {
    let mut header = tar::Header::new_gnu();
    header.set_size(0);
    header.set_mode(0o755);
    header.set_mtime(mtime);
    header.set_uid(0);
    header.set_gid(0);
    username_header(&mut header);
    header.set_entry_type(tar::EntryType::Directory);
    header.set_cksum();
    builder
        .append_data(&mut header, path, std::io::empty())
        .map_err(|e| Error::Invalid(format!("cannot write oci entry {path}: {e}")))?;
    Ok(())
}

fn username_header(header: &mut tar::Header) {
    let _ = header.set_username("root");
    let _ = header.set_groupname("root");
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_oci_image_layout_tarball_without_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("demo");
        fs::write(&bin, b"\x7fELF-demo").unwrap();
        let out = dir.path().join("demo-1.0.0.oci.tar");
        let plan: Plan =
            serde_json::from_str(r#"{"schema":1,"project":{"name":"demo","version":"1.0.0"}}"#)
                .unwrap();
        let meta = DockerMetadata {
            image: "ghcr.io/neotales/demo".into(),
            tags: vec!["1.0.0".into(), "latest".into()],
            base_image: None,
            entrypoint: vec!["/usr/local/bin/demo".into()],
            cmd: vec![],
            workdir: Some("/app".into()),
            env: BTreeMap::from([("APP_ENV".into(), "prod".into())]),
            labels: BTreeMap::new(),
            expose: vec![8080],
            os: Some("linux".into()),
            arch: Some("x86_64".into()),
            variant: None,
            mode: Some("oci".into()),
            docker_binary: None,
        };
        write(&out, &plan, &meta, &[bin], None).unwrap();
        let mut archive = tar::Archive::new(File::open(&out).unwrap());
        let entries: Vec<String> = archive
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(entries.contains(&"oci-layout".to_owned()));
        assert!(entries.contains(&"index.json".to_owned()));
        assert_eq!(
            entries
                .iter()
                .filter(|e| e.starts_with("blobs/sha256/") && !e.ends_with('/'))
                .count(),
            3
        );
    }

    #[test]
    fn maps_oci_arch_and_variant() {
        for (raw, arch, variant) in [
            ("amd64", "amd64", None),
            ("x86_64", "amd64", None),
            ("x64", "amd64", None),
            ("arm64", "arm64", None),
            ("aarch64", "arm64", None),
            ("amd32", "386", None),
            ("386", "386", None),
            ("x86", "386", None),
            ("i386", "386", None),
            ("i686", "386", None),
            ("ia32", "386", None),
            ("arm32", "arm", Some("v7")),
            ("armv7", "arm", Some("v7")),
            ("armv7l", "arm", Some("v7")),
            ("armv7hl", "arm", Some("v7")),
            ("armhf", "arm", Some("v7")),
            ("arm", "arm", Some("v7")),
        ] {
            assert_eq!(
                normalize_oci_platform(raw),
                (arch.to_owned(), variant),
                "raw={raw}"
            );
        }
    }

    #[test]
    fn rejects_control_chars_in_dockerfile_fields() {
        let base = DockerMetadata {
            image: "example/app".into(),
            tags: vec![],
            base_image: Some("scratch".into()),
            entrypoint: vec![],
            cmd: vec![],
            workdir: None,
            env: BTreeMap::new(),
            labels: BTreeMap::new(),
            expose: vec![],
            os: None,
            arch: None,
            variant: None,
            mode: None,
            docker_binary: None,
        };
        assert!(validate(&base).is_ok());
        for mutate in [
            Box::new(|m: &mut DockerMetadata| m.base_image = Some("scratch\nRUN evil".into()))
                as Box<dyn Fn(&mut DockerMetadata)>,
            Box::new(|m: &mut DockerMetadata| m.workdir = Some("/app\r\nRUN evil".into())),
            Box::new(|m: &mut DockerMetadata| {
                m.env.insert("K".into(), "v\nRUN evil".into());
            }),
            Box::new(|m: &mut DockerMetadata| {
                m.labels.insert("k\n".into(), "v".into());
            }),
            Box::new(|m: &mut DockerMetadata| m.entrypoint = vec!["a\0b".into()]),
            Box::new(|m: &mut DockerMetadata| m.tags = vec!["t\n".into()]),
        ] {
            let mut meta = base.clone();
            mutate(&mut meta);
            assert!(validate(&meta).is_err(), "expected rejection: {meta:?}");
        }
    }

    fn test_meta() -> DockerMetadata {
        DockerMetadata {
            image: "example/app".into(),
            tags: vec![],
            base_image: Some("scratch".into()),
            entrypoint: vec![],
            cmd: vec![],
            workdir: None,
            env: BTreeMap::new(),
            labels: BTreeMap::new(),
            expose: vec![],
            os: None,
            arch: None,
            variant: None,
            mode: None,
            docker_binary: None,
        }
    }

    fn test_plan() -> Plan {
        serde_json::from_str(r#"{"schema":1,"project":{"name":"demo","version":"1.0.0"}}"#).unwrap()
    }

    #[test]
    fn render_dockerfile_rejects_adversarial_filenames_and_invalid_metadata() {
        let plan = test_plan();
        for name in [
            "evil\nRUN id",
            "a b",
            "\"quoted\"",
            "[bracket]",
            "..",
            ".",
            "",
            "a/b",
            "a\\b",
            "a\rb",
            "a\tb",
        ] {
            assert!(
                validate_artifact_filename(name).is_err(),
                "filename {name:?} must be rejected"
            );
        }
        for name in ["demo", "my-app_1.2", "a.b-c_d"] {
            assert!(validate_artifact_filename(name).is_ok(), "{name:?}");
        }
        for bad in ["evil\nRUN id", "a b", "\"q\"", "[x]", ".."] {
            assert!(
                render_dockerfile(&plan, &test_meta(), &[PathBuf::from(bad)]).is_err(),
                "render must reject {bad:?}"
            );
        }
        let mut meta = test_meta();
        meta.base_image = Some("scratch\nRUN evil".into());
        assert!(render_dockerfile(&plan, &meta, &[PathBuf::from("demo")]).is_err());
        let df = render_dockerfile(&plan, &test_meta(), &[PathBuf::from("demo")]).unwrap();
        assert!(
            df.contains("COPY [\"demo\", \"/usr/local/bin/demo\"]"),
            "{df}"
        );
    }

    #[test]
    fn platform_strings_for_all_targets() {
        for (arch, expected) in [
            ("amd64", "linux/amd64"),
            ("arm64", "linux/arm64"),
            ("arm32", "linux/arm/v7"),
            ("amd32", "linux/386"),
        ] {
            let mut meta = test_meta();
            meta.arch = Some(arch.into());
            assert_eq!(platform_string(&meta, None).unwrap(), expected);
            let target = Target {
                os: "linux".into(),
                arch: arch.into(),
                abi: None,
            };
            let meta2 = test_meta();
            assert_eq!(platform_string(&meta2, Some(&target)).unwrap(), expected);
        }
        let mut meta = test_meta();
        meta.os = Some("linux;rm".into());
        assert!(platform_string(&meta, None).is_err());
        meta.os = Some("linux".into());
        meta.arch = Some("amd64/../evil".into());
        assert!(platform_string(&meta, None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn buildx_argv_includes_platform_via_mock_docker() {
        use std::os::unix::fs::PermissionsExt as _;
        for (arch, expected) in [
            ("amd64", "linux/amd64"),
            ("arm64", "linux/arm64"),
            ("arm32", "linux/arm/v7"),
            ("amd32", "linux/386"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("demo");
            fs::write(&bin, b"demo").unwrap();
            let record = dir.path().join("argv.txt");
            let mock = dir.path().join("fake-docker");
            fs::write(
                &mock,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
                    record.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&mock, fs::Permissions::from_mode(0o755)).unwrap();
            let mut meta = test_meta();
            meta.mode = Some("buildx".into());
            meta.arch = Some(arch.into());
            meta.docker_binary = Some(mock.to_string_lossy().into_owned());
            let target = Target {
                os: "linux".into(),
                arch: arch.into(),
                abi: None,
            };
            run_buildx(
                &dir.path().join("out.oci.tar"),
                &test_plan(),
                &meta,
                &[bin],
                Some(&target),
            )
            .unwrap();
            let argv = fs::read_to_string(&record).unwrap();
            assert!(
                argv.contains(&format!("--platform\n{expected}\n")),
                "arch={arch} argv:\n{argv}"
            );
        }
    }

    #[test]
    fn oci_outer_tar_is_reproducible_with_fixed_ids() {
        let make = |epoch: u64| {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("demo");
            fs::write(&bin, b"\x7fELF-demo").unwrap();
            let out = dir.path().join("out.oci.tar");
            write_oci_layout_tar_with_epoch(
                &out,
                &test_plan(),
                &test_meta(),
                &[bin],
                None,
                Some(epoch),
            )
            .unwrap();
            let bytes = fs::read(&out).unwrap();
            let mut archive = tar::Archive::new(std::io::Cursor::new(&bytes));
            for entry in archive.entries().unwrap() {
                let entry = entry.unwrap();
                assert_eq!(entry.header().uid().unwrap(), 0);
                assert_eq!(entry.header().gid().unwrap(), 0);
            }
            bytes
        };
        let a = make(1_700_000_000);
        let b = make(1_700_000_000);
        assert_eq!(a, b, "OCI tar must be byte-for-byte reproducible");
    }

    #[test]
    fn formats_rfc3339_from_epoch() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc(1_700_000_000), "2023-11-14T22:13:20Z");
    }
}
