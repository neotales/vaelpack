//! `FreeBSD` Ports skeleton generator (`Makefile`, `distinfo`, `pkg-descr`, `pkg-plist`).

use crate::{Error, Plan};
use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::{fmt::Write as _, fs::File, path::Path};

/// Metadata for generating a `FreeBSD` Port skeleton (`Makefile`, `distinfo`, `pkg-descr`, `pkg-plist`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortsMetadata {
    /// Primary `FreeBSD` Ports category (e.g. `devel`, `sysutils`, `misc`).
    pub category: String,
    /// Maintainer email address (e.g. `ports@example.org`).
    pub maintainer: String,
    /// One-line port `COMMENT` (<= 70 chars, no leading capital/trailing period recommended).
    pub comment: String,
    /// Multi-line `pkg-descr` description.
    pub description: String,
    /// `MASTER_SITES` HTTPS URL prefix where the distfile is hosted.
    pub master_sites: String,
    /// Optional explicit distfile name (defaults to `<name>-<version>.tar.gz`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distfile: Option<String>,
    /// Optional 64-hex SHA-256 of the distfile for `distinfo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Optional byte size of the distfile for `distinfo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Optional SPDX/Ports license identifier (e.g. `MIT`, `APACHE20`, `BSD2CLAUSE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Optional homepage (`WWW` in Makefile).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Executables installed into `${PREFIX}/bin` (defaults to `[project.name]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bin: Vec<String>,
}

/// Validates `FreeBSD` Ports metadata.
///
/// # Errors
/// Returns an error if required fields, category, URL, or SHA-256 are invalid.
pub fn validate(meta: &PortsMetadata) -> Result<(), Error> {
    if meta.category.is_empty()
        || !meta
            .category
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("invalid FreeBSD ports category".into());
    }
    if meta.maintainer.trim().is_empty()
        || meta.comment.trim().is_empty()
        || meta.description.trim().is_empty()
    {
        return Err("ports requires non-empty maintainer, comment, and description".into());
    }
    if !meta.master_sites.starts_with("https://") {
        return Err("ports master_sites must start with https://".into());
    }
    if let Some(sha) = &meta.sha256
        && (sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("ports sha256 must be 64 hexadecimal characters".into());
    }
    Ok(())
}

/// Writes a `FreeBSD` Port skeleton archive (`<name>-<version>-port.tar.gz`) containing
/// `<name>/Makefile`, `<name>/distinfo`, `<name>/pkg-descr`, and `<name>/pkg-plist`.
///
/// # Errors
/// Returns an error if validation or tar.gz writing fails.
pub fn write(dest: &Path, plan: &Plan, meta: &PortsMetadata) -> Result<(), Error> {
    validate(meta)?;
    let name = &plan.project.name;
    let version = &plan.project.version;
    let distfile = meta
        .distfile
        .clone()
        .unwrap_or_else(|| format!("{name}-{version}.tar.gz"));
    let bins: Vec<String> = if meta.bin.is_empty() {
        vec![name.clone()]
    } else {
        meta.bin.clone()
    };

    let makefile = render_makefile(plan, meta, &bins);
    let distinfo = render_distinfo(&distfile, meta);
    let pkg_descr = format!("{}\n", meta.description.trim());
    let mut pkg_plist = String::new();
    for b in &bins {
        let _ = writeln!(pkg_plist, "bin/{b}");
    }

    let file = File::create(dest).map_err(|e| {
        Error::Invalid(format!(
            "cannot create ports archive {}: {e}",
            dest.display()
        ))
    })?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut tar = tar::Builder::new(encoder);

    append_text(&mut tar, &format!("{name}/Makefile"), &makefile)?;
    append_text(&mut tar, &format!("{name}/distinfo"), &distinfo)?;
    append_text(&mut tar, &format!("{name}/pkg-descr"), &pkg_descr)?;
    append_text(&mut tar, &format!("{name}/pkg-plist"), &pkg_plist)?;

    let encoder = tar
        .into_inner()
        .map_err(|e| Error::Invalid(format!("cannot finish ports tar: {e}")))?;
    encoder
        .finish()
        .map_err(|e| Error::Invalid(format!("cannot finish ports gzip: {e}")))?;
    Ok(())
}

fn render_makefile(plan: &Plan, meta: &PortsMetadata, bins: &[String]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "PORTNAME=\t{}", plan.project.name);
    let _ = writeln!(out, "DISTVERSION=\t{}", plan.project.version);
    let _ = writeln!(out, "CATEGORIES=\t{}", meta.category);
    let _ = writeln!(out, "MASTER_SITES=\t{}", meta.master_sites);
    let _ = writeln!(out);
    let _ = writeln!(out, "MAINTAINER=\t{}", meta.maintainer);
    let _ = writeln!(out, "COMMENT=\t{}", meta.comment);
    if let Some(www) = meta
        .homepage
        .as_deref()
        .or(plan.project.homepage.as_deref())
    {
        let _ = writeln!(out, "WWW=\t\t{www}");
    }
    let _ = writeln!(out);
    if let Some(lic) = meta.license.as_deref().or(plan.project.license.as_deref()) {
        let _ = writeln!(out, "LICENSE=\t{lic}");
        let _ = writeln!(out);
    }
    let _ = writeln!(out, "NO_BUILD=\tyes");
    let _ = writeln!(out, "NO_WRKSUBDIR=\tyes");
    let _ = writeln!(out);
    let _ = writeln!(out, "do-install:");
    for b in bins {
        let _ = writeln!(
            out,
            "\t${{INSTALL_PROGRAM}} ${{WRKSRC}}/{b} ${{STAGEDIR}}${{PREFIX}}/bin/{b}"
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, ".include <bsd.port.mk>");
    out
}

fn render_distinfo(distfile: &str, meta: &PortsMetadata) -> String {
    let sha = meta
        .sha256
        .as_deref()
        .unwrap_or("0000000000000000000000000000000000000000000000000000000000000000");
    let size = meta.size.unwrap_or(0);
    format!("TIMESTAMP = 1700000000\nSHA256 ({distfile}) = {sha}\nSIZE ({distfile}) = {size}\n")
}

fn append_text<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    path: &str,
    content: &str,
) -> Result<(), Error> {
    let bytes = content.as_bytes();
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_cksum();
    builder
        .append_data(&mut header, path, bytes)
        .map_err(|e| Error::Invalid(format!("cannot add port file {path}: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;

    #[test]
    fn generates_freebsd_port_skeleton_archive() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("demo-1.0.0-port.tar.gz");
        let plan: Plan =
            serde_json::from_str(r#"{"schema":1,"project":{"name":"demo","version":"1.0.0"}}"#)
                .unwrap();
        let meta = PortsMetadata {
            category: "devel".into(),
            maintainer: "ports@example.org".into(),
            comment: "Demo CLI tool".into(),
            description: "A cross-platform demo CLI packaged with Vaelpack.".into(),
            master_sites: "https://example.org/releases/".into(),
            distfile: None,
            sha256: Some("a".repeat(64)),
            size: Some(4096),
            license: Some("MIT".into()),
            homepage: Some("https://example.org".into()),
            bin: vec!["demo".into()],
        };
        write(&out, &plan, &meta).unwrap();
        let mut tar = tar::Archive::new(GzDecoder::new(File::open(&out).unwrap()));
        let files: Vec<String> = tar
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(files.contains(&"demo/Makefile".to_owned()));
        assert!(files.contains(&"demo/distinfo".to_owned()));
        assert!(files.contains(&"demo/pkg-descr".to_owned()));
        assert!(files.contains(&"demo/pkg-plist".to_owned()));
    }
}
