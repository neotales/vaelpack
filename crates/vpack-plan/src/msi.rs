//! Windows MSI / `WiX` v4 installer manifest authoring and optional `wix build` invocation.

use crate::{Error, Plan};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

/// Metadata for generating a `WiX` v4 `.wxs` definition or `.msi` installer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MsiMetadata {
    /// Human-readable product name shown in Windows Add/Remove Programs.
    pub product_name: String,
    /// Manufacturer / publisher name.
    pub manufacturer: String,
    /// Stable GUID identifying this product family across upgrades.
    pub upgrade_code: String,
    /// Target architecture (`"x64"`, `"x86"`, or `"arm64"`, defaults to `"x64"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    /// Install folder name under Program Files (defaults to `project.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
    /// Add installation folder to the system `PATH` environment variable.
    #[serde(default)]
    pub add_to_path: bool,
    /// Optional RTF license file path for `WiX` UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_rtf: Option<PathBuf>,
    /// Execution mode: `"wxs"` (default, emits `WiX` v4 XML source) or `"wix"` (invokes `wix build`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Optional explicit path to the `wix` CLI executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wix_binary: Option<String>,
}

/// Validates MSI / `WiX` metadata.
///
/// # Errors
/// Returns an error if required fields, GUID syntax, architecture, or mode are invalid.
pub fn validate(meta: &MsiMetadata, version: &str) -> Result<(), Error> {
    if meta.product_name.trim().is_empty() || meta.manufacturer.trim().is_empty() {
        return Err("msi requires non-empty product_name and manufacturer".into());
    }
    if !is_guid(&meta.upgrade_code) {
        return Err("msi upgrade_code must be a valid UUID/GUID".into());
    }
    if let Some(arch) = &meta.architecture
        && !matches!(arch.as_str(), "x64" | "x86" | "arm64")
    {
        return Err(
            format!("unsupported msi architecture {arch}; expected x64, x86, or arm64").into(),
        );
    }
    if let Some(mode) = &meta.mode
        && !matches!(mode.as_str(), "wxs" | "wix")
    {
        return Err(format!("unsupported msi mode {mode}; expected wxs or wix").into());
    }
    let _ = msi_numeric_version(version)?;
    Ok(())
}

/// Renders a `WiX` v4 `.wxs` document for `plan`, `meta`, and `artifacts`.
///
/// # Errors
/// Returns an error if metadata or artifact paths are invalid.
pub fn render_wxs(plan: &Plan, meta: &MsiMetadata, artifacts: &[PathBuf]) -> Result<String, Error> {
    validate(meta, &plan.project.version)?;
    let version = msi_numeric_version(&plan.project.version)?;
    let arch = meta.architecture.as_deref().unwrap_or("x64");
    let prog_files = if arch == "x86" {
        "ProgramFilesFolder"
    } else {
        "ProgramFiles6432Folder"
    };
    let install_dir = meta.install_dir.as_deref().unwrap_or(&plan.project.name);

    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(xml, r#"<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">"#);
    let _ = writeln!(
        xml,
        r#"  <Package Name="{}" Manufacturer="{}" Version="{}" UpgradeCode="{}">"#,
        xml_escape(&meta.product_name),
        xml_escape(&meta.manufacturer),
        xml_escape(&version),
        xml_escape(&meta.upgrade_code),
    );
    let _ = writeln!(
        xml,
        r#"    <MajorUpgrade DowngradeErrorMessage="A newer version of {} is already installed." />"#,
        xml_escape(&meta.product_name)
    );
    let _ = writeln!(xml, r#"    <MediaTemplate EmbedCab="yes" />"#);
    let _ = writeln!(xml, r#"    <StandardDirectory Id="{prog_files}">"#);
    let _ = writeln!(
        xml,
        r#"      <Directory Id="INSTALLFOLDER" Name="{}">"#,
        xml_escape(install_dir)
    );
    for (idx, path) in artifacts.iter().enumerate() {
        let filename = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("msi artifact has invalid filename")?;
        let comp_id = format!("CompFile{}", idx + 1);
        let file_id = format!("File{}", idx + 1);
        let _ = writeln!(xml, r#"        <Component Id="{comp_id}" Guid="*">"#);
        let _ = writeln!(
            xml,
            r#"          <File Id="{file_id}" Source="{}" Name="{}" KeyPath="yes" />"#,
            xml_escape(&path.to_string_lossy()),
            xml_escape(filename),
        );
        let _ = writeln!(xml, "        </Component>");
    }
    if meta.add_to_path {
        let _ = writeln!(xml, r#"        <Component Id="CompPathEnv" Guid="*">"#);
        let _ = writeln!(
            xml,
            r#"          <Environment Id="PathEnv" Name="PATH" Value="[INSTALLFOLDER]" Permanent="no" Part="last" Action="set" System="yes" />"#
        );
        let _ = writeln!(xml, "        </Component>");
    }
    let _ = writeln!(xml, "      </Directory>");
    let _ = writeln!(xml, "    </StandardDirectory>");
    let _ = writeln!(
        xml,
        r#"    <Feature Id="MainFeature" Title="Main" Level="1">"#
    );
    for idx in 0..artifacts.len() {
        let _ = writeln!(xml, r#"      <ComponentRef Id="CompFile{}" />"#, idx + 1);
    }
    if meta.add_to_path {
        let _ = writeln!(xml, r#"      <ComponentRef Id="CompPathEnv" />"#);
    }
    let _ = writeln!(xml, "    </Feature>");
    let _ = writeln!(xml, "  </Package>");
    let _ = writeln!(xml, "</Wix>");
    Ok(xml)
}

/// Writes either a `WiX` v4 `.wxs` file or invokes `wix build` to emit a `.msi` installer.
///
/// # Errors
/// Returns an error if validation, file writing, or `wix build` fails.
pub fn write(
    dest: &Path,
    plan: &Plan,
    meta: &MsiMetadata,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    let wxs = render_wxs(plan, meta, artifacts)?;
    let mode = meta.mode.as_deref().unwrap_or("wxs");
    if mode == "wxs" {
        fs::write(dest, wxs).map_err(|e| {
            Error::Invalid(format!("cannot write wxs file {}: {e}", dest.display()))
        })?;
        return Ok(());
    }
    let temp = tempfile::tempdir()
        .map_err(|e| Error::Invalid(format!("cannot create wix temp dir: {e}")))?;
    let wxs_path = temp.path().join("product.wxs");
    fs::write(&wxs_path, wxs).map_err(|e| Error::Invalid(format!("cannot write temp wxs: {e}")))?;
    let wix_bin = meta.wix_binary.as_deref().unwrap_or("wix");
    let arch = meta.architecture.as_deref().unwrap_or("x64");
    let argv = [
        "build".to_owned(),
        wxs_path.to_string_lossy().into_owned(),
        "-arch".to_owned(),
        arch.to_owned(),
        "-o".to_owned(),
        dest.to_string_lossy().into_owned(),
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
        neotales_process::execute_argv(wix_bin, &argv, &options).map_err(Error::Process)?;
    if !status.success() {
        return Err(format!("wix build failed with {status}").into());
    }
    Ok(())
}

/// Converts a `SemVer` string like `"1.2.3-beta.1"` into a 3-part Windows Installer numeric version `"1.2.3"`.
fn msi_numeric_version(raw: &str) -> Result<String, Error> {
    let core = raw.split(['-', '+']).next().unwrap_or(raw);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return Err(format!("msi version {raw} must have 1 to 4 numeric components").into());
    }
    let mut nums = Vec::with_capacity(3);
    for part in parts.iter().take(3) {
        let n: u32 = part
            .parse()
            .map_err(|_| Error::Invalid(format!("msi version component {part} is not numeric")))?;
        if n > 65535 {
            return Err("msi version component exceeds 65535".into());
        }
        nums.push(n);
    }
    while nums.len() < 3 {
        nums.push(0);
    }
    Ok(format!("{}.{}.{}", nums[0], nums[1], nums[2]))
}

fn is_guid(value: &str) -> bool {
    let trimmed = value
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(value);
    trimmed.len() == 36
        && trimmed.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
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
    fn renders_valid_wix_v4_manifest_with_path_env() {
        let meta = MsiMetadata {
            product_name: "Vael Demo".into(),
            manufacturer: "Neotales".into(),
            upgrade_code: "12345678-1234-1234-1234-1234567890ab".into(),
            architecture: Some("x64".into()),
            install_dir: None,
            add_to_path: true,
            license_rtf: None,
            mode: Some("wxs".into()),
            wix_binary: None,
        };
        let plan: Plan = serde_json::from_str(
            r#"{"schema":1,"project":{"name":"vaeldemo","version":"1.2.3-rc.1"}}"#,
        )
        .unwrap();
        let wxs = render_wxs(&plan, &meta, &[PathBuf::from("bin/vaeldemo.exe")]).unwrap();
        assert!(wxs.contains(r#"Version="1.2.3""#));
        assert!(wxs.contains("ProgramFiles6432Folder"));
        assert!(wxs.contains(r#"Name="vaeldemo.exe""#));
        assert!(wxs.contains(r#"Name="PATH""#));
    }
}
