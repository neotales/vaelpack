//! Chocolatey package generator: `.nuspec`, `tools/chocolateyinstall.ps1`,
//! `tools/VERIFICATION.txt`, and pure-Rust OPC ZIP `.nupkg` emission.

use crate::{Error, Plan};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write as _,
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
};

/// Metadata for generating a Chocolatey `.nupkg` (or source layout).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChocoMetadata {
    /// Chocolatey package ID (defaults to `project.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Display title (defaults to package ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Package authors.
    pub authors: String,
    /// Package description.
    pub description: String,
    /// Optional short summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Optional project URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_url: Option<String>,
    /// Optional license URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_url: Option<String>,
    /// Space-separated or array tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional remote installer URL (when packaging a download script rather than embedded binaries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional SHA-256/SHA-512 checksum for `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Optional 64-bit remote installer URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url64: Option<String>,
    /// Optional 64-bit checksum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256_64: Option<String>,
    /// Checksum algorithm (`"sha256"` default or `"sha512"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_type: Option<String>,
    /// `"nupkg"` (default, pure-Rust `.nupkg` ZIP) or `"source"` (directory of `.nuspec` + `tools/`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_mode: Option<String>,
}

/// Validates Chocolatey metadata.
///
/// # Errors
/// Returns an error if required fields, URLs, or output mode are invalid.
pub fn validate(plan: &Plan, meta: &ChocoMetadata, artifacts: &[PathBuf]) -> Result<(), Error> {
    let id = meta.id.as_deref().unwrap_or(&plan.project.name);
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("invalid chocolatey package id".into());
    }
    if meta.authors.trim().is_empty() || meta.description.trim().is_empty() {
        return Err("choco requires non-empty authors and description".into());
    }
    if artifacts.is_empty() && meta.url.is_none() && meta.url64.is_none() {
        return Err("choco requires either embedded artifacts or a remote url/url64".into());
    }
    if let Some(mode) = &meta.output_mode
        && !matches!(mode.as_str(), "nupkg" | "source")
    {
        return Err(
            format!("unsupported choco output_mode {mode}; expected nupkg or source").into(),
        );
    }
    if let Some(ct) = &meta.checksum_type
        && !matches!(ct.as_str(), "sha256" | "sha512")
    {
        return Err(format!("unsupported choco checksum_type {ct}").into());
    }
    Ok(())
}

/// Writes a Chocolatey `.nupkg` archive (or source folder) at `dest`.
///
/// # Errors
/// Returns an error if validation or archive/file writing fails.
pub fn write(
    dest: &Path,
    plan: &Plan,
    meta: &ChocoMetadata,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    validate(plan, meta, artifacts)?;
    let id = meta.id.as_deref().unwrap_or(&plan.project.name);
    let nuspec = render_nuspec(plan, meta, id);
    let install_ps1 = render_install_ps1(id, meta, artifacts);
    let verification = render_verification(id, &plan.project.version, meta, artifacts);

    let mode = meta.output_mode.as_deref().unwrap_or("nupkg");
    if mode == "source" {
        fs::create_dir_all(dest.join("tools"))
            .map_err(|e| Error::Invalid(format!("cannot create choco source dir: {e}")))?;
        fs::write(dest.join(format!("{id}.nuspec")), &nuspec)
            .map_err(|e| Error::Invalid(format!("cannot write nuspec: {e}")))?;
        fs::write(dest.join("tools/chocolateyinstall.ps1"), &install_ps1)
            .map_err(|e| Error::Invalid(format!("cannot write chocolateyinstall.ps1: {e}")))?;
        fs::write(dest.join("tools/VERIFICATION.txt"), &verification)
            .map_err(|e| Error::Invalid(format!("cannot write VERIFICATION.txt: {e}")))?;
        for art in artifacts {
            let name = art
                .file_name()
                .ok_or("invalid artifact filename for choco")?;
            fs::copy(art, dest.join("tools").join(name))
                .map_err(|e| Error::Invalid(format!("cannot copy choco artifact: {e}")))?;
        }
        return Ok(());
    }

    let file = File::create(dest).map_err(|e| {
        Error::Invalid(format!("cannot create choco nupkg {}: {e}", dest.display()))
    })?;
    let mut zip = zip::ZipWriter::new(file);
    let text_opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
    let bin_opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);

    write_zip_entry(
        &mut zip,
        "[Content_Types].xml",
        content_types_xml().as_bytes(),
        text_opts,
    )?;
    write_zip_entry(&mut zip, "_rels/.rels", rels_xml(id).as_bytes(), text_opts)?;
    write_zip_entry(
        &mut zip,
        &format!("{id}.nuspec"),
        nuspec.as_bytes(),
        text_opts,
    )?;
    write_zip_entry(
        &mut zip,
        "tools/chocolateyinstall.ps1",
        install_ps1.as_bytes(),
        text_opts,
    )?;
    write_zip_entry(
        &mut zip,
        "tools/VERIFICATION.txt",
        verification.as_bytes(),
        text_opts,
    )?;

    for art in artifacts {
        let name = art
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("invalid artifact filename for choco")?;
        let bytes = fs::read(art)
            .map_err(|e| Error::Invalid(format!("cannot read artifact {}: {e}", art.display())))?;
        write_zip_entry(&mut zip, &format!("tools/{name}"), &bytes, bin_opts)?;
    }
    zip.finish()
        .map_err(|e| Error::Invalid(format!("cannot finalize choco nupkg: {e}")))?;
    Ok(())
}

fn write_zip_entry(
    zip: &mut zip::ZipWriter<File>,
    path: &str,
    data: &[u8],
    opts: zip::write::SimpleFileOptions,
) -> Result<(), Error> {
    zip.start_file(path, opts)
        .map_err(|e| Error::Invalid(format!("cannot start zip entry {path}: {e}")))?;
    zip.write_all(data)
        .map_err(|e| Error::Invalid(format!("cannot write zip entry {path}: {e}")))?;
    Ok(())
}

fn render_nuspec(plan: &Plan, meta: &ChocoMetadata, id: &str) -> String {
    let title = meta.title.as_deref().unwrap_or(id);
    let summary = meta.summary.as_deref().unwrap_or(&meta.description);
    let tags = meta.tags.join(" ");
    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="utf-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<package xmlns="http://schemas.microsoft.com/packaging/2015/06/nuspec.xsd">"#
    );
    let _ = writeln!(xml, "  <metadata>");
    let _ = writeln!(xml, "    <id>{}</id>", xml_escape(id));
    let _ = writeln!(
        xml,
        "    <version>{}</version>",
        xml_escape(&plan.project.version)
    );
    let _ = writeln!(xml, "    <title>{}</title>", xml_escape(title));
    let _ = writeln!(xml, "    <authors>{}</authors>", xml_escape(&meta.authors));
    if let Some(url) = &meta.project_url {
        let _ = writeln!(xml, "    <projectUrl>{}</projectUrl>", xml_escape(url));
    }
    if let Some(url) = &meta.license_url {
        let _ = writeln!(xml, "    <licenseUrl>{}</licenseUrl>", xml_escape(url));
    }
    if !tags.is_empty() {
        let _ = writeln!(xml, "    <tags>{}</tags>", xml_escape(&tags));
    }
    let _ = writeln!(xml, "    <summary>{}</summary>", xml_escape(summary));
    let _ = writeln!(
        xml,
        "    <description>{}</description>",
        xml_escape(&meta.description)
    );
    let _ = writeln!(xml, "  </metadata>");
    let _ = writeln!(xml, "  <files>");
    let _ = writeln!(xml, r#"    <file src="tools\**" target="tools" />"#);
    let _ = writeln!(xml, "  </files>");
    let _ = writeln!(xml, "</package>");
    xml
}

fn render_install_ps1(id: &str, meta: &ChocoMetadata, artifacts: &[PathBuf]) -> String {
    let mut ps = String::new();
    let _ = writeln!(ps, "$ErrorActionPreference = 'Stop'");
    let _ = writeln!(
        ps,
        "$toolsDir = \"$(Split-Path -Parent $MyInvocation.MyCommand.Definition)\""
    );
    if meta.url.is_some() || meta.url64.is_some() {
        let checksum_type = meta.checksum_type.as_deref().unwrap_or("sha256");
        let _ = writeln!(ps, "$packageArgs = @{{");
        let _ = writeln!(ps, "  packageName    = '{}'", ps_escape(id));
        let _ = writeln!(ps, "  unzipLocation  = $toolsDir");
        if let Some(u) = &meta.url {
            let _ = writeln!(ps, "  url            = '{}'", ps_escape(u));
        }
        if let Some(c) = &meta.sha256 {
            let _ = writeln!(ps, "  checksum       = '{}'", ps_escape(c));
            let _ = writeln!(ps, "  checksumType   = '{checksum_type}'");
        }
        if let Some(u64) = &meta.url64 {
            let _ = writeln!(ps, "  url64bit       = '{}'", ps_escape(u64));
        }
        if let Some(c64) = &meta.sha256_64 {
            let _ = writeln!(ps, "  checksum64     = '{}'", ps_escape(c64));
            let _ = writeln!(ps, "  checksumType64 = '{checksum_type}'");
        }
        let _ = writeln!(ps, "}}");
        let _ = writeln!(ps, "Install-ChocolateyZipPackage @packageArgs");
    } else {
        let _ = writeln!(
            ps,
            "# Embedded binaries are shimmed automatically from $toolsDir by Chocolatey."
        );
        for art in artifacts {
            if let Some(name) = art.file_name().and_then(|v| v.to_str()) {
                let _ = writeln!(
                    ps,
                    "Write-Verbose \"Installed $toolsDir\\{}\"",
                    ps_escape(name)
                );
            }
        }
    }
    ps
}

fn render_verification(
    id: &str,
    version: &str,
    meta: &ChocoMetadata,
    artifacts: &[PathBuf],
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "VERIFICATION");
    let _ = writeln!(out, "Package: {id} {version}");
    if let Some(url) = &meta.project_url {
        let _ = writeln!(out, "Project URL: {url}");
    }
    for art in artifacts {
        if let Some(name) = art.file_name().and_then(|v| v.to_str()) {
            let _ = writeln!(out, "Embedded binary: tools/{name}");
        }
    }
    out
}

fn content_types_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml" />
  <Default Extension="nuspec" ContentType="application/octet" />
  <Default Extension="ps1" ContentType="application/octet" />
  <Default Extension="txt" ContentType="application/octet" />
  <Default Extension="exe" ContentType="application/octet" />
</Types>
"#
}

fn rels_xml(id: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Type="http://schemas.microsoft.com/packaging/2010/07/manifest" Target="/{}.nuspec" Id="R1" />
</Relationships>
"#,
        xml_escape(id)
    )
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn ps_escape(input: &str) -> String {
    input.replace('\'', "''")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_pure_rust_chocolatey_nupkg() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("demo.exe");
        fs::write(&bin, b"MZ-fake-exe").unwrap();
        let out = dir.path().join("demo.1.0.0.nupkg");
        let plan: Plan =
            serde_json::from_str(r#"{"schema":1,"project":{"name":"demo","version":"1.0.0"}}"#)
                .unwrap();
        let meta = ChocoMetadata {
            id: None,
            title: Some("Demo CLI".into()),
            authors: "Neotales".into(),
            description: "Demo tool".into(),
            summary: None,
            project_url: Some("https://example.org".into()),
            license_url: None,
            tags: vec!["cli".into(), "demo".into()],
            url: None,
            sha256: None,
            url64: None,
            sha256_64: None,
            checksum_type: None,
            output_mode: None,
        };
        write(&out, &plan, &meta, &[bin]).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&out).unwrap()).unwrap();
        assert!(archive.by_name("[Content_Types].xml").is_ok());
        assert!(archive.by_name("demo.nuspec").is_ok());
        assert!(archive.by_name("tools/chocolateyinstall.ps1").is_ok());
        assert!(archive.by_name("tools/demo.exe").is_ok());
    }
}
