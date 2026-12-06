//! Linux Flatpak manifest, `.desktop` entry, `AppStream` `.metainfo.xml`, and optional `flatpak-builder`.

use crate::{Error, Plan};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

/// Metadata for generating a Flatpak manifest bundle (and optionally running `flatpak-builder`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatpakMetadata {
    /// Reverse-DNS Flatpak application ID (e.g. `org.neotales.MyApp`).
    pub app_id: String,
    /// Flatpak runtime (e.g. `org.freedesktop.Platform`).
    pub runtime: String,
    /// Flatpak runtime version (e.g. `24.08`).
    pub runtime_version: String,
    /// Flatpak SDK (e.g. `org.freedesktop.Sdk`).
    pub sdk: String,
    /// Command binary name executed by Flatpak.
    pub command: String,
    /// Short one-line summary.
    pub summary: String,
    /// Optional longer description for `AppStream` metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional SPDX license identifier (defaults to `MIT`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Optional project homepage URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Sandbox `finish-args` permissions (e.g. `--share=network`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finish_args: Vec<String>,
    /// Freedesktop `.desktop` categories (defaults to `["Utility"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    /// `"manifest"` (default) writes YAML manifest + `.desktop` + `.metainfo.xml`; `"build"` runs `flatpak-builder`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Optional explicit path to `flatpak-builder`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak_builder_binary: Option<String>,
}

/// Validates Flatpak metadata.
///
/// # Errors
/// Returns an error if `app_id` is not a valid reverse-DNS identifier or required fields are blank.
pub fn validate(meta: &FlatpakMetadata) -> Result<(), Error> {
    let parts: Vec<&str> = meta.app_id.split('.').collect();
    if parts.len() < 3
        || parts.iter().any(|p| {
            p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        return Err(
            "flatpak app_id must be a reverse-DNS identifier with at least 3 segments".into(),
        );
    }
    if meta.runtime.trim().is_empty()
        || meta.runtime_version.trim().is_empty()
        || meta.sdk.trim().is_empty()
        || meta.command.trim().is_empty()
        || meta.summary.trim().is_empty()
    {
        return Err("flatpak requires runtime, runtime_version, sdk, command, and summary".into());
    }
    if let Some(mode) = &meta.mode
        && !matches!(mode.as_str(), "manifest" | "build")
    {
        return Err(format!("unsupported flatpak mode {mode}; expected manifest or build").into());
    }
    Ok(())
}

/// Writes the Flatpak YAML manifest at `dest` plus sibling `.desktop` and `.metainfo.xml` files.
///
/// # Errors
/// Returns an error if validation, writing, or `flatpak-builder` execution fails.
pub fn write(
    dest: &Path,
    plan: &Plan,
    meta: &FlatpakMetadata,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    validate(meta)?;
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let desktop_name = format!("{}.desktop", meta.app_id);
    let metainfo_name = format!("{}.metainfo.xml", meta.app_id);

    let desktop = render_desktop(plan, meta);
    let metainfo = render_metainfo(plan, meta);
    let manifest = render_manifest(plan, meta, artifacts, &desktop_name, &metainfo_name)?;

    fs::write(parent.join(&desktop_name), desktop)
        .map_err(|e| Error::Invalid(format!("cannot write flatpak desktop entry: {e}")))?;
    fs::write(parent.join(&metainfo_name), metainfo)
        .map_err(|e| Error::Invalid(format!("cannot write flatpak metainfo: {e}")))?;
    fs::write(dest, manifest)
        .map_err(|e| Error::Invalid(format!("cannot write flatpak manifest: {e}")))?;

    if meta.mode.as_deref() == Some("build") {
        let bin = meta
            .flatpak_builder_binary
            .as_deref()
            .unwrap_or("flatpak-builder");
        let build_dir = parent.join(format!("flatpak-build-{}", meta.app_id));
        let argv = [
            "--force-clean".to_owned(),
            build_dir.to_string_lossy().into_owned(),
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
            neotales_process::execute_argv(bin, &argv, &options).map_err(Error::Process)?;
        if !status.success() {
            return Err(format!("flatpak-builder failed with {status}").into());
        }
    }
    Ok(())
}

fn render_manifest(
    plan: &Plan,
    meta: &FlatpakMetadata,
    artifacts: &[PathBuf],
    desktop_name: &str,
    metainfo_name: &str,
) -> Result<String, Error> {
    let mut yml = String::new();
    let _ = writeln!(yml, "app-id: {}", meta.app_id);
    let _ = writeln!(yml, "runtime: {}", meta.runtime);
    let _ = writeln!(yml, "runtime-version: '{}'", meta.runtime_version);
    let _ = writeln!(yml, "sdk: {}", meta.sdk);
    let _ = writeln!(yml, "command: {}", meta.command);
    if !meta.finish_args.is_empty() {
        let _ = writeln!(yml, "finish-args:");
        for arg in &meta.finish_args {
            let _ = writeln!(yml, "  - {arg}");
        }
    }
    let _ = writeln!(yml, "modules:");
    let _ = writeln!(yml, "  - name: {}", plan.project.name);
    let _ = writeln!(yml, "    buildsystem: simple");
    let _ = writeln!(yml, "    build-commands:");
    for art in artifacts {
        let fname = art
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("invalid flatpak artifact filename")?;
        let _ = writeln!(yml, "      - install -Dm755 {fname} /app/bin/{fname}");
    }
    let _ = writeln!(
        yml,
        "      - install -Dm644 {desktop_name} /app/share/applications/{desktop_name}"
    );
    let _ = writeln!(
        yml,
        "      - install -Dm644 {metainfo_name} /app/share/metainfo/{metainfo_name}"
    );
    let _ = writeln!(yml, "    sources:");
    for art in artifacts {
        let _ = writeln!(yml, "      - type: file");
        let _ = writeln!(yml, "        path: {}", art.display());
    }
    let _ = writeln!(yml, "      - type: file");
    let _ = writeln!(yml, "        path: {desktop_name}");
    let _ = writeln!(yml, "      - type: file");
    let _ = writeln!(yml, "        path: {metainfo_name}");
    Ok(yml)
}

fn render_desktop(plan: &Plan, meta: &FlatpakMetadata) -> String {
    let cats = if meta.categories.is_empty() {
        "Utility;".to_owned()
    } else {
        format!("{};", meta.categories.join(";"))
    };
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment={}\nExec={}\nCategories={cats}\nTerminal=true\n",
        plan.project.name, meta.summary, meta.command
    )
}

fn render_metainfo(plan: &Plan, meta: &FlatpakMetadata) -> String {
    let desc = meta.description.as_deref().unwrap_or(&meta.summary);
    let license = meta.license.as_deref().unwrap_or("MIT");
    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(xml, r#"<component type="console-application">"#);
    let _ = writeln!(xml, "  <id>{}</id>", xml_escape(&meta.app_id));
    let _ = writeln!(xml, "  <name>{}</name>", xml_escape(&plan.project.name));
    let _ = writeln!(xml, "  <summary>{}</summary>", xml_escape(&meta.summary));
    let _ = writeln!(xml, "  <metadata_license>CC0-1.0</metadata_license>");
    let _ = writeln!(
        xml,
        "  <project_license>{}</project_license>",
        xml_escape(license)
    );
    let _ = writeln!(
        xml,
        "  <description><p>{}</p></description>",
        xml_escape(desc)
    );
    if let Some(url) = &meta.homepage {
        let _ = writeln!(xml, r#"  <url type="homepage">{}</url>"#, xml_escape(url));
    }
    let _ = writeln!(xml, "  <releases>");
    let _ = writeln!(
        xml,
        r#"    <release version="{}" />"#,
        xml_escape(&plan.project.version)
    );
    let _ = writeln!(xml, "  </releases>");
    let _ = writeln!(xml, "</component>");
    xml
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
    fn emits_flatpak_manifest_desktop_and_metainfo() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("demo");
        fs::write(&bin, b"elf").unwrap();
        let out = dir.path().join("org.neotales.Demo.yml");
        let plan: Plan =
            serde_json::from_str(r#"{"schema":1,"project":{"name":"demo","version":"1.0.0"}}"#)
                .unwrap();
        let meta = FlatpakMetadata {
            app_id: "org.neotales.Demo".into(),
            runtime: "org.freedesktop.Platform".into(),
            runtime_version: "24.08".into(),
            sdk: "org.freedesktop.Sdk".into(),
            command: "demo".into(),
            summary: "Demo CLI".into(),
            description: None,
            license: Some("MIT".into()),
            homepage: Some("https://example.org".into()),
            finish_args: vec!["--share=network".into()],
            categories: vec!["Development".into()],
            mode: None,
            flatpak_builder_binary: None,
        };
        write(&out, &plan, &meta, &[bin]).unwrap();
        let yml = fs::read_to_string(&out).unwrap();
        assert!(yml.contains("app-id: org.neotales.Demo"));
        assert!(yml.contains("install -Dm755 demo /app/bin/demo"));
        assert!(dir.path().join("org.neotales.Demo.desktop").is_file());
        assert!(dir.path().join("org.neotales.Demo.metainfo.xml").is_file());
    }
}
