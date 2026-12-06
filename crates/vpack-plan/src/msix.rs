//! Windows MSIX / `AppX` manifest generation and pure-Rust OPC ZIP packaging.

use crate::{Error, Plan};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
};

/// Metadata for generating Windows MSIX or `AppX` packages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MsixMetadata {
    /// Package Identity Name (e.g. `Neotales.MyApp`).
    pub identity_name: String,
    /// Publisher distinguished name (e.g. `CN=Neotales`).
    pub publisher: String,
    /// Publisher display name.
    pub publisher_display_name: String,
    /// Application display name.
    pub display_name: String,
    /// Short application description.
    pub description: String,
    /// Target architecture: `"x64"` (default), `"x86"`, `"arm64"`, or `"neutral"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    /// Entry executable filename inside the package (e.g. `myapp.exe`).
    pub executable: String,
    /// Minimum Windows version (defaults to `"10.0.17763.0"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
    /// Maximum Windows version tested (defaults to `"10.0.22621.0"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_version_tested: Option<String>,
    /// `"archive"` (default, pure-Rust OPC ZIP `.msix`/`.appx`), `"manifest"`, or `"makeappx"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Optional explicit path to `makeappx`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub makeappx_binary: Option<String>,
}

/// Validates MSIX / `AppX` metadata.
///
/// # Errors
/// Returns an error if required fields, architecture, or version components are invalid.
pub fn validate(meta: &MsixMetadata, version: &str) -> Result<(), Error> {
    if meta.identity_name.trim().is_empty()
        || meta.publisher.trim().is_empty()
        || meta.executable.trim().is_empty()
    {
        return Err("msix requires non-empty identity_name, publisher, and executable".into());
    }
    if let Some(arch) = &meta.architecture
        && !matches!(arch.as_str(), "x64" | "x86" | "arm64" | "neutral")
    {
        return Err(format!("unsupported msix architecture {arch}").into());
    }
    if let Some(mode) = &meta.mode
        && !matches!(mode.as_str(), "archive" | "manifest" | "makeappx")
    {
        return Err(format!("unsupported msix mode {mode}").into());
    }
    let _ = four_part_version(version)?;
    Ok(())
}

/// Renders an `AppxManifest.xml` document.
///
/// # Errors
/// Returns an error if metadata or version is invalid.
pub fn render_manifest(plan: &Plan, meta: &MsixMetadata) -> Result<String, Error> {
    validate(meta, &plan.project.version)?;
    let ver = four_part_version(&plan.project.version)?;
    let arch = meta.architecture.as_deref().unwrap_or("x64");
    let min_ver = meta.min_version.as_deref().unwrap_or("10.0.17763.0");
    let max_ver = meta.max_version_tested.as_deref().unwrap_or("10.0.22621.0");
    let app_id: String = plan
        .project
        .name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let app_id = if app_id.is_empty() {
        "App".to_owned()
    } else {
        app_id
    };

    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="utf-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10" xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities">"#
    );
    let _ = writeln!(
        xml,
        r#"  <Identity Name="{}" Publisher="{}" Version="{}" ProcessorArchitecture="{}" />"#,
        xml_escape(&meta.identity_name),
        xml_escape(&meta.publisher),
        xml_escape(&ver),
        xml_escape(arch),
    );
    let _ = writeln!(xml, "  <Properties>");
    let _ = writeln!(
        xml,
        "    <DisplayName>{}</DisplayName>",
        xml_escape(&meta.display_name)
    );
    let _ = writeln!(
        xml,
        "    <PublisherDisplayName>{}</PublisherDisplayName>",
        xml_escape(&meta.publisher_display_name)
    );
    let _ = writeln!(
        xml,
        "    <Description>{}</Description>",
        xml_escape(&meta.description)
    );
    let _ = writeln!(xml, "  </Properties>");
    let _ = writeln!(xml, "  <Dependencies>");
    let _ = writeln!(
        xml,
        r#"    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="{}" MaxVersionTested="{}" />"#,
        xml_escape(min_ver),
        xml_escape(max_ver),
    );
    let _ = writeln!(xml, "  </Dependencies>");
    let _ = writeln!(xml, "  <Applications>");
    let _ = writeln!(
        xml,
        r#"    <Application Id="{app_id}" Executable="{}" EntryPoint="Windows.FullTrustApplication">"#,
        xml_escape(&meta.executable)
    );
    let _ = writeln!(
        xml,
        r#"      <uap:VisualElements DisplayName="{}" Description="{}" BackgroundColor="transparent" />"#,
        xml_escape(&meta.display_name),
        xml_escape(&meta.description),
    );
    let _ = writeln!(xml, "    </Application>");
    let _ = writeln!(xml, "  </Applications>");
    let _ = writeln!(xml, "  <Capabilities>");
    let _ = writeln!(xml, r#"    <rescap:Capability Name="runFullTrust" />"#);
    let _ = writeln!(xml, "  </Capabilities>");
    let _ = writeln!(xml, "</Package>");
    Ok(xml)
}

/// Writes an MSIX / `AppX` OPC archive, raw `AppxManifest.xml`, or invokes `makeappx`.
///
/// # Errors
/// Returns an error if validation, archive creation, or `makeappx` fails.
pub fn write(
    dest: &Path,
    plan: &Plan,
    meta: &MsixMetadata,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    let manifest = render_manifest(plan, meta)?;
    let mode = meta.mode.as_deref().unwrap_or("archive");
    if mode == "manifest" {
        fs::write(dest, manifest)
            .map_err(|e| Error::Invalid(format!("cannot write AppxManifest.xml: {e}")))?;
        return Ok(());
    }
    if mode == "makeappx" {
        let stage = tempfile::tempdir()
            .map_err(|e| Error::Invalid(format!("cannot create makeappx stage dir: {e}")))?;
        fs::write(stage.path().join("AppxManifest.xml"), &manifest)
            .map_err(|e| Error::Invalid(format!("cannot write AppxManifest.xml: {e}")))?;
        for art in artifacts {
            let name = art.file_name().ok_or("invalid msix artifact name")?;
            fs::copy(art, stage.path().join(name))
                .map_err(|e| Error::Invalid(format!("cannot copy msix artifact: {e}")))?;
        }
        let bin = meta.makeappx_binary.as_deref().unwrap_or("makeappx");
        let argv = [
            "pack".to_owned(),
            "/d".to_owned(),
            stage.path().to_string_lossy().into_owned(),
            "/p".to_owned(),
            dest.to_string_lossy().into_owned(),
            "/o".to_owned(),
        ];
        let env: BTreeMap<String, String> = std::env::vars().collect();
        let options = neotales_process::ExecutionOptions {
            working_directory: Path::new("."),
            environment: &env,
            passthrough: &[],
            is_cancelled: &|| false,
            timeout: None,
        };
        let status =
            neotales_process::execute_argv(bin, &argv, &options).map_err(Error::Process)?;
        if !status.success() {
            return Err(format!("makeappx failed with {status}").into());
        }
        return Ok(());
    }

    let file = File::create(dest).map_err(|e| {
        Error::Invalid(format!(
            "cannot create msix archive {}: {e}",
            dest.display()
        ))
    })?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
    zip.start_file("[Content_Types].xml", opts)
        .map_err(|e| Error::Invalid(format!("msix zip error: {e}")))?;
    zip.write_all(CONTENT_TYPES.as_bytes())
        .map_err(|e| Error::Invalid(format!("msix write error: {e}")))?;
    zip.start_file("AppxManifest.xml", opts)
        .map_err(|e| Error::Invalid(format!("msix zip error: {e}")))?;
    zip.write_all(manifest.as_bytes())
        .map_err(|e| Error::Invalid(format!("msix write error: {e}")))?;
    for art in artifacts {
        let name = art
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("invalid msix artifact filename")?;
        let bytes =
            fs::read(art).map_err(|e| Error::Invalid(format!("cannot read msix artifact: {e}")))?;
        zip.start_file(name, opts)
            .map_err(|e| Error::Invalid(format!("msix zip error: {e}")))?;
        zip.write_all(&bytes)
            .map_err(|e| Error::Invalid(format!("msix write error: {e}")))?;
    }
    zip.finish()
        .map_err(|e| Error::Invalid(format!("cannot finish msix archive: {e}")))?;
    Ok(())
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/vnd.ms-appx.manifest+xml" />
  <Default Extension="exe" ContentType="application/x-msdownload" />
  <Default Extension="dll" ContentType="application/x-msdownload" />
</Types>
"#;

fn four_part_version(raw: &str) -> Result<String, Error> {
    let core = raw.split(['-', '+']).next().unwrap_or(raw);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return Err(format!("msix version {raw} must have 1 to 4 numeric components").into());
    }
    let mut nums = Vec::with_capacity(4);
    for p in parts {
        let n: u32 = p
            .parse()
            .map_err(|_| Error::Invalid(format!("msix version component {p} is not numeric")))?;
        if n > 65535 {
            return Err("msix version component exceeds 65535".into());
        }
        nums.push(n);
    }
    while nums.len() < 4 {
        nums.push(0);
    }
    Ok(format!("{}.{}.{}.{}", nums[0], nums[1], nums[2], nums[3]))
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_pure_rust_msix_opc_archive() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("demo.exe");
        fs::write(&bin, b"MZ-app").unwrap();
        let out = dir.path().join("demo.msix");
        let plan: Plan =
            serde_json::from_str(r#"{"schema":1,"project":{"name":"demo","version":"2.1.0"}}"#)
                .unwrap();
        let meta = MsixMetadata {
            identity_name: "Neotales.Demo".into(),
            publisher: "CN=Neotales".into(),
            publisher_display_name: "Neotales".into(),
            display_name: "Demo".into(),
            description: "Demo App".into(),
            architecture: Some("x64".into()),
            executable: "demo.exe".into(),
            min_version: None,
            max_version_tested: None,
            mode: None,
            makeappx_binary: None,
        };
        write(&out, &plan, &meta, &[bin]).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&out).unwrap()).unwrap();
        assert!(archive.by_name("[Content_Types].xml").is_ok());
        assert!(archive.by_name("AppxManifest.xml").is_ok());
        assert!(archive.by_name("demo.exe").is_ok());
    }
}
