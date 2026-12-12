//! macOS Installer (`.pkg`) packaging: cross-platform `Distribution.xml` + `PackageInfo`
//! staging bundle and native `pkgbuild` / `productbuild` invocation.

use std::{
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
};

use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use tar::{Builder, Header};

use crate::{Error, Package, Plan, io};

fn run_tool(program: &str, args: &[String]) -> Result<(), Error> {
    let status = neotales_exec::Command::new(program)
        .args(args)
        .status()
        .map_err(Error::Process)?;
    if !status.success() {
        return Err(Error::Invalid(format!(
            "{program} exited with status {status}"
        )));
    }
    Ok(())
}

/// Metadata for generating a macOS `.pkg` installer bundle or invoking `pkgbuild`/`productbuild`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosPkgMetadata {
    /// Reverse-DNS package identifier (e.g. `dev.neotales.myapp`).
    pub identifier: String,
    /// Target installation prefix on macOS (defaults to `"/usr/local/bin"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_location: Option<String>,
    /// Installer UI title (defaults to `project.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional minimum macOS version (e.g. `"12.0"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_os_version: Option<String>,
    /// Allowed host architectures (`"arm64"`, `"x86_64"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_architectures: Vec<String>,
    /// Optional `preinstall` script file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preinstall: Option<PathBuf>,
    /// Optional `postinstall` script file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postinstall: Option<PathBuf>,
    /// Optional Apple Developer ID Installer signing identity (used in `pkgbuild` mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_identity: Option<String>,
    /// `"bundle"` (default, pure-Rust `.pkg.tar.gz` with `Distribution.xml` + `PackageInfo` + payload)
    /// or `"pkgbuild"` (invokes macOS `pkgbuild` + `productbuild` to emit a native `.pkg`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Optional `pkgbuild` executable override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pkgbuild_binary: Option<String>,
    /// Optional `productbuild` executable override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub productbuild_binary: Option<String>,
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn valid_identifier(id: &str) -> bool {
    let parts: Vec<_> = id.split('.').collect();
    parts.len() >= 2
        && id.len() <= 128
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

fn valid_install_location(loc: &str) -> bool {
    loc.starts_with('/')
        && !loc.contains("..")
        && !loc.contains('\\')
        && !loc.chars().any(char::is_control)
}

/// Computes the canonical output filename for a `macos-pkg` package.
///
/// # Errors
/// Returns an error if metadata or `mode` is invalid.
pub fn output_filename(plan: &Plan, package: &Package) -> Result<String, Error> {
    let meta = package
        .macos_pkg
        .as_ref()
        .ok_or("macos-pkg requires metadata")?;
    let mode = meta.mode.as_deref().unwrap_or("bundle");
    let ext = match mode {
        "bundle" => "pkg.tar.gz",
        "pkgbuild" => "pkg",
        other => {
            return Err(Error::Invalid(format!(
                "macos_pkg.mode must be `bundle` or `pkgbuild`, got `{other}`"
            )));
        }
    };
    if let Some(target) = &package.target {
        let arch = plan.display_arch(&target.arch);
        Ok(format!(
            "{}-{}-{}-{arch}.{ext}",
            plan.project.name, plan.project.version, target.os
        ))
    } else {
        Ok(format!(
            "{}-{}.{ext}",
            plan.project.name, plan.project.version
        ))
    }
}

/// Validates a `macos-pkg` package specification.
///
/// # Errors
/// Returns an error if metadata, identifier, install location, architectures, or artifacts are invalid.
pub fn validate(package: &Package) -> Result<(), Error> {
    let meta = package
        .macos_pkg
        .as_ref()
        .ok_or("macos-pkg requires metadata")?;
    if package.artifacts.is_empty() {
        return Err("macos-pkg requires at least one artifact".into());
    }
    if !valid_identifier(&meta.identifier) {
        return Err(
            "macos_pkg.identifier must be a reverse-DNS identifier (e.g. dev.neotales.myapp)"
                .into(),
        );
    }
    let loc = meta.install_location.as_deref().unwrap_or("/usr/local/bin");
    if !valid_install_location(loc) {
        return Err("macos_pkg.install_location must be an absolute path without `..`".into());
    }
    for arch in &meta.host_architectures {
        if !matches!(arch.as_str(), "arm64" | "x86_64") {
            return Err(Error::Invalid(format!(
                "macos_pkg.host_architectures contains unsupported arch `{arch}`"
            )));
        }
    }
    let mode = meta.mode.as_deref().unwrap_or("bundle");
    if !matches!(mode, "bundle" | "pkgbuild") {
        return Err(Error::Invalid(format!(
            "macos_pkg.mode must be `bundle` or `pkgbuild`, got `{mode}`"
        )));
    }
    Ok(())
}

/// Renders macOS flat-package `PackageInfo` XML.
#[must_use]
pub fn render_package_info(
    plan: &Plan,
    meta: &MacosPkgMetadata,
    file_count: usize,
    install_kbytes: u64,
    has_preinstall: bool,
    has_postinstall: bool,
) -> String {
    let loc = meta.install_location.as_deref().unwrap_or("/usr/local/bin");
    let mut scripts_xml = String::new();
    if has_preinstall || has_postinstall {
        scripts_xml.push_str("  <scripts>\n");
        if has_preinstall {
            scripts_xml.push_str("    <preinstall file=\"./preinstall\"/>\n");
        }
        if has_postinstall {
            scripts_xml.push_str("    <postinstall file=\"./postinstall\"/>\n");
        }
        scripts_xml.push_str("  </scripts>\n");
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<pkg-info format-version="2" identifier="{id}" version="{ver}" install-location="{loc}" auth="root">
  <payload numberOfFiles="{file_count}" installKBytes="{install_kbytes}"/>
{scripts_xml}</pkg-info>
"#,
        id = xml_escape(&meta.identifier),
        ver = xml_escape(&plan.project.version),
        loc = xml_escape(loc),
    )
}

/// Renders macOS product installer `Distribution.xml`.
#[must_use]
pub fn render_distribution_xml(
    plan: &Plan,
    meta: &MacosPkgMetadata,
    component_pkg_name: &str,
    install_kbytes: u64,
) -> String {
    let title = meta.title.as_deref().unwrap_or(&plan.project.name);
    let arch_attr = if meta.host_architectures.is_empty() {
        String::new()
    } else {
        format!(
            " hostArchitectures=\"{}\"",
            xml_escape(&meta.host_architectures.join(","))
        )
    };
    let os_check = meta.min_os_version.as_deref().map_or_default(|min_ver| {
        format!(
            "  <volume-check>\n    <allowed-os-versions>\n      <os-version min=\"{}\"/>\n    </allowed-os-versions>\n  </volume-check>\n",
            xml_escape(min_ver)
        )
    });
    let id = xml_escape(&meta.identifier);
    let ver = xml_escape(&plan.project.version);
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
  <title>{title}</title>
  <options customize="never" require-scripts="false"{arch_attr}/>
{os_check}  <choices-outline>
    <line choice="default">
      <line choice="{id}"/>
    </line>
  </choices-outline>
  <choice id="default"/>
  <choice id="{id}" visible="false">
    <pkg-ref id="{id}"/>
  </choice>
  <pkg-ref id="{id}" version="{ver}" installKBytes="{install_kbytes}">{component}</pkg-ref>
</installer-gui-script>
"#,
        title = xml_escape(title),
        component = xml_escape(component_pkg_name),
    )
}

fn append_tar_bytes(
    tar: &mut Builder<GzEncoder<File>>,
    rel_path: &str,
    bytes: &[u8],
    mode: u32,
) -> Result<(), Error> {
    let mut header = Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    tar.append_data(&mut header, rel_path, bytes)
        .map_err(|e| io("cannot write macos-pkg tar entry", Path::new(rel_path), e))
}

/// Writes a macOS `.pkg` staging bundle or invokes `pkgbuild` + `productbuild`.
///
/// # Errors
/// Returns an error if validation, staging, tar writing, or tool execution fails.
#[allow(clippy::too_many_lines)]
pub fn write(
    dest: &Path,
    plan: &Plan,
    package: &Package,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    validate(package)?;
    let meta = package
        .macos_pkg
        .as_ref()
        .ok_or("macos-pkg requires metadata")?;
    let loc = meta.install_location.as_deref().unwrap_or("/usr/local/bin");
    let loc_rel = loc.trim_start_matches('/');
    let component_name = format!(
        "{}-{}-component.pkg",
        plan.project.name, plan.project.version
    );

    let mut total_bytes: u64 = 0;
    let mut payload_entries: Vec<(String, Vec<u8>, u32)> = Vec::new();
    for artifact in artifacts {
        let name = artifact
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid artifact filename")?;
        let bytes = fs::read(artifact).map_err(|e| io("cannot read artifact", artifact, e))?;
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        let rel = if loc_rel.is_empty() {
            name.to_owned()
        } else {
            format!("{loc_rel}/{name}")
        };
        payload_entries.push((rel, bytes, 0o755));
    }
    for extra in &package.files {
        let rel_dst = extra
            .dst
            .as_deref()
            .map(ToOwned::to_owned)
            .or_else(|| {
                extra
                    .src
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(ToOwned::to_owned)
            })
            .ok_or("invalid extra file path")?;
        let bytes =
            fs::read(&extra.src).map_err(|e| io("cannot read extra file", &extra.src, e))?;
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        let mode = extra.mode.unwrap_or(0o644);
        payload_entries.push((rel_dst.trim_start_matches('/').to_owned(), bytes, mode));
    }

    let preinstall = match &meta.preinstall {
        Some(p) => Some(fs::read(p).map_err(|e| io("cannot read preinstall script", p, e))?),
        None => None,
    };
    let postinstall = match &meta.postinstall {
        Some(p) => Some(fs::read(p).map_err(|e| io("cannot read postinstall script", p, e))?),
        None => None,
    };

    let install_kbytes = total_bytes.div_ceil(1024).max(1);
    let pkg_info = render_package_info(
        plan,
        meta,
        payload_entries.len(),
        install_kbytes,
        preinstall.is_some(),
        postinstall.is_some(),
    );
    let dist_xml = render_distribution_xml(plan, meta, &component_name, install_kbytes);

    if meta.mode.as_deref() == Some("pkgbuild") {
        let stage =
            tempfile::tempdir().map_err(|e| io("cannot create pkgbuild staging", dest, e))?;
        let root_dir = stage.path().join("root");
        fs::create_dir_all(&root_dir)
            .map_err(|e| io("cannot create pkgbuild root dir", &root_dir, e))?;
        for (rel, bytes, mode) in &payload_entries {
            #[cfg(not(unix))]
            let _ = mode;
            let file_path = root_dir.join(rel);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| io("cannot create payload parent", parent, e))?;
            }
            fs::write(&file_path, bytes)
                .map_err(|e| io("cannot write payload file", &file_path, e))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file_path, fs::Permissions::from_mode(*mode))
                    .map_err(|e| io("cannot set payload permissions", &file_path, e))?;
            }
        }
        let scripts_dir = stage.path().join("scripts");
        let has_scripts = preinstall.is_some() || postinstall.is_some();
        if has_scripts {
            fs::create_dir_all(&scripts_dir)
                .map_err(|e| io("cannot create scripts dir", &scripts_dir, e))?;
            for (name, content) in [("preinstall", &preinstall), ("postinstall", &postinstall)] {
                if let Some(bytes) = content {
                    let path = scripts_dir.join(name);
                    fs::write(&path, bytes).map_err(|e| io("cannot write script", &path, e))?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                            .map_err(|e| io("cannot set script mode", &path, e))?;
                    }
                }
            }
        }

        let pkg_dir = stage.path().join("pkgs");
        fs::create_dir_all(&pkg_dir).map_err(|e| io("cannot create pkgs dir", &pkg_dir, e))?;
        let component_path = pkg_dir.join(&component_name);
        let dist_path = stage.path().join("Distribution.xml");
        fs::write(&dist_path, &dist_xml)
            .map_err(|e| io("cannot write Distribution.xml", &dist_path, e))?;

        let pkgbuild_bin = meta.pkgbuild_binary.as_deref().unwrap_or("pkgbuild");
        let mut pkgbuild_args = vec![
            "--root".to_owned(),
            root_dir.to_string_lossy().into_owned(),
            "--identifier".to_owned(),
            meta.identifier.clone(),
            "--version".to_owned(),
            plan.project.version.clone(),
            "--install-location".to_owned(),
            "/".to_owned(),
        ];
        if has_scripts {
            pkgbuild_args.push("--scripts".to_owned());
            pkgbuild_args.push(scripts_dir.to_string_lossy().into_owned());
        }
        pkgbuild_args.push(component_path.to_string_lossy().into_owned());
        run_tool(pkgbuild_bin, &pkgbuild_args)?;

        let productbuild_bin = meta
            .productbuild_binary
            .as_deref()
            .unwrap_or("productbuild");
        let mut prod_args = vec![
            "--distribution".to_owned(),
            dist_path.to_string_lossy().into_owned(),
            "--package-path".to_owned(),
            pkg_dir.to_string_lossy().into_owned(),
        ];
        if let Some(identity) = &meta.sign_identity {
            prod_args.push("--sign".to_owned());
            prod_args.push(identity.clone());
        }
        prod_args.push(dest.to_string_lossy().into_owned());
        run_tool(productbuild_bin, &prod_args)?;
        return Ok(());
    }

    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| io("cannot create macos-pkg dir", parent, e))?;
    }
    let file = File::create(dest).map_err(|e| io("cannot create macos-pkg bundle", dest, e))?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut tar = Builder::new(encoder);

    append_tar_bytes(&mut tar, "Distribution.xml", dist_xml.as_bytes(), 0o644)?;
    append_tar_bytes(&mut tar, "PackageInfo", pkg_info.as_bytes(), 0o644)?;
    for (rel, bytes, mode) in &payload_entries {
        append_tar_bytes(&mut tar, &format!("payload/{rel}"), bytes, *mode)?;
    }
    if let Some(bytes) = &preinstall {
        append_tar_bytes(&mut tar, "scripts/preinstall", bytes, 0o755)?;
    }
    if let Some(bytes) = &postinstall {
        append_tar_bytes(&mut tar, "scripts/postinstall", bytes, 0o755)?;
    }
    let mut gz = tar
        .into_inner()
        .map_err(|e| io("cannot finalize macos-pkg tar", dest, e))?;
    gz.flush()
        .map_err(|e| io("cannot flush macos-pkg bundle", dest, e))?;
    gz.finish()
        .map_err(|e| io("cannot finish macos-pkg gzip", dest, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_cross_platform_macos_pkg_bundle_with_distribution_and_package_info() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("demo");
        fs::write(&bin, b"#!/bin/sh\necho hi\n").unwrap();
        let post = dir.path().join("post.sh");
        fs::write(&post, b"#!/bin/sh\nexit 0\n").unwrap();

        let plan: Plan = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "project": { "name": "demo", "version": "1.5.0" },
            "dist": dir.path().join("dist"),
            "artifact": [{ "id": "bin", "path": bin }],
            "package": [{
                "format": "macos-pkg",
                "artifacts": ["bin"],
                "macos_pkg": {
                    "identifier": "dev.neotales.demo",
                    "install_location": "/usr/local/bin",
                    "min_os_version": "13.0",
                    "host_architectures": ["arm64", "x86_64"],
                    "postinstall": post
                }
            }]
        }))
        .unwrap();

        let out = dir.path().join("dist/demo-1.5.0.pkg.tar.gz");
        write(&out, &plan, &plan.packages[0], &[bin]).unwrap();
        assert!(out.is_file());

        let file = File::open(&out).unwrap();
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        let mut names = Vec::new();
        let mut dist_content = String::new();
        for entry in archive.entries().unwrap() {
            let mut e = entry.unwrap();
            let path = e.path().unwrap().to_string_lossy().into_owned();
            if path == "Distribution.xml" {
                std::io::Read::read_to_string(&mut e, &mut dist_content).unwrap();
            }
            names.push(path);
        }
        assert!(names.contains(&"Distribution.xml".to_owned()));
        assert!(names.contains(&"PackageInfo".to_owned()));
        assert!(names.contains(&"payload/usr/local/bin/demo".to_owned()));
        assert!(names.contains(&"scripts/postinstall".to_owned()));
        assert!(dist_content.contains("hostArchitectures=\"arm64,x86_64\""));
        assert!(dist_content.contains("<os-version min=\"13.0\"/>"));
    }
}
