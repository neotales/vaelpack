//! Vaelget `.vpkg` package builder, inspector, and static registry publisher.
//!
//! Powered directly by the `vaelget` workspace crates (`vaelget-core`,
//! `vaelget-manifest`, `vaelget-vpkg`, and `vaelget-registry`) enabled via
//! the `vendor/vaelget` git submodule.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Error, Package, Plan};

/// Vaelget `.vpkg` package metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VpkgMetadata {
    /// Package identifier override (defaults to lowercased `project.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Human-readable display name override (defaults to `project.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Package kind: `"package"` (default), `"meta"`, or `"external"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Output mode: `"archive"` (default `.vpkg` `.tar.zst`) or `"manifest"` (standalone `.toml`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_mode: Option<String>,
    /// Optional path to a hand-authored `vpkg.toml` / `.yaml` / `.json` manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<PathBuf>,
    /// Optional source directory containing `vpkg.toml`, `files/`, and `scripts/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_dir: Option<PathBuf>,
    /// Short description override (defaults to `project.description`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Homepage URL override (defaults to `project.homepage`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// SPDX license override (defaults to `project.license`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Authors list (defaults to `[project.maintainer]` when non-empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// Search tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional constrained `vaeljs-lite` install script file on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_script: Option<PathBuf>,
    /// Optional constrained `vaeljs-lite` uninstall script file on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uninstall_script: Option<PathBuf>,
    /// Optional directory of script modules to embed under `scripts/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scripts_dir: Option<PathBuf>,
    /// Optional directory of extra payload files to embed under `files/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_dir: Option<PathBuf>,
    /// Optional Zstandard compression level (defaults to `3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression_level: Option<i32>,
    /// Explicit Vaelget `[demands]` capability declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demands: Option<serde_json::Value>,
    /// Conditional Vaelget `[[dependencies]]` list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<serde_json::Value>,
    /// Metapackage `[[targets]]` list (`kind = "meta"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<serde_json::Value>,
    /// External software `[[sources]]` list (`kind = "external"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<serde_json::Value>,
    /// Declarative Vaelget `[install]` block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<serde_json::Value>,
}

/// Summary returned after publishing one `.vpkg` or manifest into a Vaelget static registry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistryPublishRecord {
    /// Package identifier.
    pub id: String,
    /// Package version.
    pub version: String,
    /// Package kind (`package`, `meta`, or `external`).
    pub kind: String,
    /// Relative artifact path inside the registry.
    pub artifact: String,
    /// SHA-256 hex digest recorded in the registry index.
    pub sha256: String,
}

/// Options for publishing artifacts into a local Vaelget static registry.
#[derive(Debug, Clone)]
pub struct RegistryPublishOptions {
    /// Local static registry root directory.
    pub root: PathBuf,
    /// Initialize `registry.toml` if the registry directory is new.
    pub init: bool,
    /// Registry display name used when initializing.
    pub name: String,
    /// Optional public HTTPS base URL recorded in `registry.toml`.
    pub base_url: Option<String>,
    /// Overwrite an already-published version when true.
    pub force: bool,
}

/// Computes the canonical output filename for a `vpkg` / `ngp` package.
///
/// # Errors
/// Returns an error if the derived identifier or output mode is invalid.
pub fn output_filename(plan: &Plan, package: &Package) -> Result<String, Error> {
    let meta = package.vpkg.as_ref();
    let id = resolve_package_id_str(plan, package, meta)?;
    let ext = match meta.and_then(|m| m.output_mode.as_deref()) {
        None | Some("archive") => "vpkg",
        Some("manifest") => "toml",
        Some(other) => {
            return Err(Error::Invalid(format!(
                "vpkg.output_mode must be `archive` or `manifest`, got `{other}`"
            )));
        }
    };
    if let Some(target) = &package.target {
        let arch = plan.display_arch(&target.arch);
        Ok(format!(
            "{id}-{}-{}-{arch}.{ext}",
            plan.project.version, target.os
        ))
    } else {
        Ok(format!("{id}-{}.{ext}", plan.project.version))
    }
}

fn resolve_package_id_str(
    plan: &Plan,
    package: &Package,
    meta: Option<&VpkgMetadata>,
) -> Result<String, Error> {
    let raw = meta
        .and_then(|m| m.id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || {
                let base = plan.project.name.to_ascii_lowercase();
                if let Some(target) = &package.target {
                    let arch = plan.display_arch(&target.arch);
                    format!("{base}-{}-{arch}", target.os)
                } else {
                    base
                }
            },
            ToOwned::to_owned,
        );
    if raw.is_empty()
        || raw.contains('/')
        || raw.contains('\\')
        || raw == "."
        || raw == ".."
        || raw.contains("..")
    {
        return Err(Error::Invalid(format!("invalid vpkg package id `{raw}`")));
    }
    Ok(raw)
}

#[cfg(feature = "vaelget")]
mod imp {
    use std::fs;
    use std::path::Path;

    use vaelget_core::PackageId;
    use vaelget_manifest::{
        BinEntry, BinSpec, DependencySpec, ExternalSource, InstallSpec, ManifestDemands,
        ManifestFormat, MetaTarget, PackageKind, PackageMetadata, VaelManifest,
    };
    use vaelget_registry::{init_registry, publish_manifest, publish_vpkg};
    use vaelget_vpkg::{VpkgBuilder, VpkgInspection, inspect, pack};

    use super::{
        RegistryPublishOptions, RegistryPublishRecord, VpkgMetadata, resolve_package_id_str,
    };
    use crate::{Error, Package, Plan};

    fn map_err(err: impl std::fmt::Display) -> Error {
        Error::Invalid(format!("vaelget: {err}"))
    }

    fn parse_kind(raw: Option<&str>) -> Result<PackageKind, Error> {
        match raw.unwrap_or("package") {
            "package" => Ok(PackageKind::Package),
            "meta" => Ok(PackageKind::Meta),
            "external" => Ok(PackageKind::External),
            other => Err(Error::Invalid(format!(
                "vpkg.kind must be `package`, `meta`, or `external`, got `{other}`"
            ))),
        }
    }

    fn parse_optional_json<T>(field: &str, value: Option<&serde_json::Value>) -> Result<T, Error>
    where
        T: Default + serde::de::DeserializeOwned,
    {
        match value {
            Some(v) => serde_json::from_value(v.clone())
                .map_err(|e| Error::Invalid(format!("invalid vpkg.{field}: {e}"))),
            None => Ok(T::default()),
        }
    }

    fn project_metadata(
        plan: &Plan,
        package: &Package,
        meta: &VpkgMetadata,
    ) -> Result<PackageMetadata, Error> {
        let id_str = resolve_package_id_str(plan, package, Some(meta))?;
        let id = PackageId::new(id_str).map_err(map_err)?;
        let kind = parse_kind(meta.kind.as_deref())?;
        let display_name = meta
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&plan.project.name)
            .to_owned();
        let description = meta.description.clone().or_else(|| {
            plan.project
                .description
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
        });
        let homepage = meta.homepage.clone().or_else(|| {
            plan.project
                .homepage
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
        });
        let license = meta.license.clone().or_else(|| {
            plan.project
                .license
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
        });
        let authors = if meta.authors.is_empty() {
            plan.project
                .maintainer
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map_or_default(|m| vec![m.to_owned()])
        } else {
            meta.authors.clone()
        };
        Ok(PackageMetadata {
            id,
            name: display_name,
            version: plan.project.version.clone(),
            kind,
            description,
            homepage,
            license,
            authors,
            tags: meta.tags.clone(),
        })
    }

    fn build_manifest(
        plan: &Plan,
        package: &Package,
        meta: &VpkgMetadata,
        artifact_paths: &[std::path::PathBuf],
    ) -> Result<VaelManifest, Error> {
        if let Some(manifest_path) = &meta.manifest {
            let raw = fs::read_to_string(manifest_path)
                .map_err(|e| crate::io("cannot read vpkg manifest", manifest_path, e))?;
            let fmt = ManifestFormat::from_path(manifest_path).map_err(map_err)?;
            return VaelManifest::parse(&raw, fmt).map_err(map_err);
        }

        let pkg_meta = project_metadata(plan, package, meta)?;
        let kind = pkg_meta.kind;
        let demands: ManifestDemands = parse_optional_json("demands", meta.demands.as_ref())?;
        let dependencies: Vec<DependencySpec> =
            parse_optional_json("dependencies", meta.dependencies.as_ref())?;
        let targets: Vec<MetaTarget> = parse_optional_json("targets", meta.targets.as_ref())?;
        let sources: Vec<ExternalSource> = parse_optional_json("sources", meta.sources.as_ref())?;
        let mut install: InstallSpec = parse_optional_json("install", meta.install.as_ref())?;

        if let Some(script_path) = &meta.install_script
            && install.script.is_none()
        {
            let file_name = script_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("invalid vpkg.install_script filename")?;
            install.script = Some(format!("scripts/{file_name}"));
        }
        if let Some(script_path) = &meta.uninstall_script
            && install.uninstall_script.is_none()
        {
            let file_name = script_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("invalid vpkg.uninstall_script filename")?;
            install.uninstall_script = Some(format!("scripts/{file_name}"));
        }

        if kind == PackageKind::Package
            && install.bins.is_empty()
            && install.script.is_none()
            && !artifact_paths.is_empty()
        {
            for path in artifact_paths {
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("invalid artifact filename")?;
                install.bins.push(BinEntry::Spec(BinSpec {
                    src: format!("bin/{file_name}"),
                    name: None,
                    os: None,
                    arch: None,
                }));
            }
        }

        let manifest = VaelManifest {
            schema_version: 1,
            package: pkg_meta,
            demands,
            dependencies,
            targets,
            sources,
            install,
        };

        // Round-trip through VaelManifest::parse to enforce every vaelget-manifest invariant.
        let toml_text = manifest.to_toml_string().map_err(map_err)?;
        VaelManifest::parse(&toml_text, ManifestFormat::Toml).map_err(map_err)
    }

    /// Validates a `vpkg` / `ngp` package specification before building or packaging.
    ///
    /// # Errors
    /// Returns an error if the Vaelget metadata, kind, output mode, or embedded manifest fields are invalid.
    pub fn validate(plan: &Plan, package: &Package) -> Result<(), Error> {
        let default_meta = VpkgMetadata::default();
        let meta = package.vpkg.as_ref().unwrap_or(&default_meta);

        if meta.source_dir.is_some() && meta.manifest.is_some() {
            return Err("vpkg.source_dir and vpkg.manifest cannot both be set".into());
        }
        let kind = parse_kind(meta.kind.as_deref())?;
        let output_mode = meta.output_mode.as_deref().unwrap_or("archive");
        if !matches!(output_mode, "archive" | "manifest") {
            return Err(Error::Invalid(format!(
                "vpkg.output_mode must be `archive` or `manifest`, got `{output_mode}`"
            )));
        }
        if output_mode == "manifest" && kind == PackageKind::Package && meta.manifest.is_none() {
            return Err(
                "vpkg.output_mode = \"manifest\" requires kind = \"meta\" or \"external\"".into(),
            );
        }
        if kind == PackageKind::Package
            && meta.source_dir.is_none()
            && meta.files_dir.is_none()
            && package.artifacts.is_empty()
        {
            return Err(
                "vpkg kind = \"package\" requires at least one artifact, files_dir, or source_dir"
                    .into(),
            );
        }

        if meta.source_dir.is_none() && meta.manifest.is_none() {
            let id_str = resolve_package_id_str(plan, package, Some(meta))?;
            PackageId::new(id_str).map_err(map_err)?;
            let _: ManifestDemands = parse_optional_json("demands", meta.demands.as_ref())?;
            let _: Vec<DependencySpec> =
                parse_optional_json("dependencies", meta.dependencies.as_ref())?;
            let _: Vec<MetaTarget> = parse_optional_json("targets", meta.targets.as_ref())?;
            let _: Vec<ExternalSource> = parse_optional_json("sources", meta.sources.as_ref())?;
            let _: InstallSpec = parse_optional_json("install", meta.install.as_ref())?;
        }
        Ok(())
    }

    /// Writes a deterministic `.vpkg` archive (or standalone Vaelget manifest) to `dest`.
    ///
    /// # Errors
    /// Returns an error if reading inputs, validating the manifest, writing the archive,
    /// or verifying the emitted `.vpkg` fails.
    pub fn write(
        dest: &Path,
        plan: &Plan,
        package: &Package,
        artifact_paths: &[std::path::PathBuf],
    ) -> Result<(), Error> {
        let default_meta = VpkgMetadata::default();
        let meta = package.vpkg.as_ref().unwrap_or(&default_meta);

        if let Some(source_dir) = &meta.source_dir {
            pack(source_dir, dest).map_err(map_err)?;
            inspect(dest).map_err(map_err)?;
            return Ok(());
        }

        let manifest = build_manifest(plan, package, meta, artifact_paths)?;
        let output_mode = meta.output_mode.as_deref().unwrap_or("archive");

        if output_mode == "manifest" {
            if manifest.package.kind == PackageKind::Package {
                return Err(
                    "vpkg.output_mode = \"manifest\" requires kind = \"meta\" or \"external\""
                        .into(),
                );
            }
            let toml_text = manifest.to_toml_string().map_err(map_err)?;
            if let Some(parent) = dest.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)
                    .map_err(|e| crate::io("cannot create vpkg output directory", parent, e))?;
            }
            fs::write(dest, toml_text)
                .map_err(|e| crate::io("cannot write vpkg manifest", dest, e))?;
            return Ok(());
        }

        let mut builder = VpkgBuilder::new(manifest.clone()).map_err(map_err)?;
        if let Some(level) = meta.compression_level {
            builder.compression_level(level);
        }

        if manifest.package.kind == PackageKind::Package {
            for artifact_path in artifact_paths {
                let file_name = artifact_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("invalid artifact filename")?;
                let bytes = fs::read(artifact_path)
                    .map_err(|e| crate::io("cannot read artifact", artifact_path, e))?;
                builder.add_bin(file_name, bytes).map_err(map_err)?;
            }
            for extra in &package.files {
                let rel_target = extra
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
                    .ok_or("invalid extra file path for vpkg")?;
                let bytes = fs::read(&extra.src)
                    .map_err(|e| crate::io("cannot read extra file", &extra.src, e))?;
                let executable = extra.mode.is_some_and(|m| (m & 0o111) != 0);
                builder
                    .add_file(&rel_target, bytes, executable)
                    .map_err(map_err)?;
            }
            if let Some(files_dir) = &meta.files_dir {
                builder.add_dir(files_dir).map_err(map_err)?;
            }
        }

        if manifest.package.kind != PackageKind::Meta {
            if let Some(scripts_dir) = &meta.scripts_dir {
                builder.add_scripts_dir(scripts_dir).map_err(map_err)?;
            }
            if let Some(script_path) = &meta.install_script {
                let file_name = script_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("invalid vpkg.install_script filename")?;
                let bytes = fs::read(script_path)
                    .map_err(|e| crate::io("cannot read vpkg install_script", script_path, e))?;
                builder.add_script(file_name, bytes).map_err(map_err)?;
            }
            if let Some(script_path) = &meta.uninstall_script {
                let file_name = script_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("invalid vpkg.uninstall_script filename")?;
                let bytes = fs::read(script_path)
                    .map_err(|e| crate::io("cannot read vpkg uninstall_script", script_path, e))?;
                builder.add_script(file_name, bytes).map_err(map_err)?;
            }
        }

        builder.write_file(dest).map_err(map_err)?;
        // Verify checksums and manifest round-trip using vaelget-vpkg itself.
        inspect(dest).map_err(map_err)?;
        Ok(())
    }

    /// Inspects and verifies a `.vpkg` archive file using `vaelget-vpkg`.
    ///
    /// # Errors
    /// Returns an error if the archive cannot be read, fails checksum verification, or has an invalid manifest.
    pub fn inspect_vpkg(path: &Path) -> Result<VpkgInspection, Error> {
        inspect(path).map_err(map_err)
    }

    /// Publishes `.vpkg` archives and standalone Vaelget manifests into a local static registry.
    ///
    /// # Errors
    /// Returns an error if the registry cannot be initialized or any artifact fails validation or publishing.
    pub fn publish_to_registry(
        options: &RegistryPublishOptions,
        files: &[std::path::PathBuf],
    ) -> Result<Vec<RegistryPublishRecord>, Error> {
        let reg_toml = options.root.join("registry.toml");
        if !reg_toml.is_file() {
            if options.init {
                init_registry(&options.root, &options.name, options.base_url.as_deref())
                    .map_err(map_err)?;
            } else {
                return Err(Error::Invalid(format!(
                    "vaelget registry at {} is not initialized (pass --init to create registry.toml)",
                    options.root.display()
                )));
            }
        }

        let mut records = Vec::new();
        for path in files {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            match ext.as_deref() {
                Some("vpkg") => {
                    let info = inspect(path).map_err(map_err)?;
                    let id = info.manifest.package.id.to_string();
                    let entry = if info.manifest.package.kind == PackageKind::Package {
                        publish_vpkg(&options.root, path, options.force).map_err(map_err)?
                    } else {
                        let tmp = tempfile::tempdir().map_err(|e| {
                            crate::io("cannot create temp dir for vpkg manifest", &options.root, e)
                        })?;
                        let manifest_file = tmp.path().join("vpkg.toml");
                        let manifest_toml = info.manifest.to_toml_string().map_err(map_err)?;
                        fs::write(&manifest_file, manifest_toml).map_err(|e| {
                            crate::io("cannot write temp vpkg manifest", &manifest_file, e)
                        })?;
                        publish_manifest(&options.root, &manifest_file, options.force)
                            .map_err(map_err)?
                    };
                    records.push(RegistryPublishRecord {
                        id,
                        version: entry.version,
                        kind: entry.kind.as_str().to_owned(),
                        artifact: entry.artifact,
                        sha256: entry.sha256,
                    });
                }
                Some("toml") => {
                    let raw = fs::read_to_string(path)
                        .map_err(|e| crate::io("cannot read manifest", path, e))?;
                    if let Ok(manifest) = VaelManifest::parse(&raw, ManifestFormat::Toml)
                        && manifest.package.kind != PackageKind::Package
                    {
                        let id = manifest.package.id.to_string();
                        let entry = publish_manifest(&options.root, path, options.force)
                            .map_err(map_err)?;
                        records.push(RegistryPublishRecord {
                            id,
                            version: entry.version,
                            kind: entry.kind.as_str().to_owned(),
                            artifact: entry.artifact,
                            sha256: entry.sha256,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(records)
    }
}

#[cfg(not(feature = "vaelget"))]
mod imp {
    use std::path::Path;

    use super::{RegistryPublishOptions, RegistryPublishRecord};
    use crate::{Error, Package, Plan};

    /// Validates a `vpkg` / `ngp` package specification.
    ///
    /// # Errors
    /// Always returns an error when compiled without the `vaelget` feature.
    pub fn validate(_plan: &Plan, _package: &Package) -> Result<(), Error> {
        Err("vpkg format requires building vaelpack with the `vaelget` feature enabled".into())
    }

    /// Writes a `.vpkg` archive.
    ///
    /// # Errors
    /// Always returns an error when compiled without the `vaelget` feature.
    pub fn write(
        _dest: &Path,
        _plan: &Plan,
        _package: &Package,
        _artifact_paths: &[std::path::PathBuf],
    ) -> Result<(), Error> {
        Err("vpkg format requires building vaelpack with the `vaelget` feature enabled".into())
    }

    /// Publishes `.vpkg` artifacts into a Vaelget static registry.
    ///
    /// # Errors
    /// Always returns an error when compiled without the `vaelget` feature.
    pub fn publish_to_registry(
        _options: &RegistryPublishOptions,
        _files: &[std::path::PathBuf],
    ) -> Result<Vec<RegistryPublishRecord>, Error> {
        Err(
            "vaelget registry publishing requires building vaelpack with the `vaelget` feature enabled"
                .into(),
        )
    }
}

pub use imp::{publish_to_registry, validate, write};

#[cfg(feature = "vaelget")]
pub use imp::inspect_vpkg;

#[cfg(all(test, feature = "vaelget"))]
mod tests {
    use super::*;

    #[test]
    fn builds_inspects_and_publishes_vpkg_and_meta_packages() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("demo");
        std::fs::write(&bin, b"#!/bin/sh\necho demo\n").unwrap();

        let plan: Plan = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "project": {
                "name": "demo-app",
                "version": "1.2.3",
                "description": "Demo Vaelget package",
                "homepage": "https://example.org/demo",
                "license": "MIT",
                "maintainer": "Neotales <ops@neotales.dev>"
            },
            "dist": dir.path().join("dist"),
            "artifact": [{
                "id": "demo",
                "path": bin
            }],
            "package": [{
                "format": "vpkg",
                "artifacts": ["demo"],
                "vpkg": {
                    "tags": ["cli"]
                }
            }]
        }))
        .unwrap();

        let out = dir.path().join("dist").join("demo-app-1.2.3.vpkg");
        validate(&plan, &plan.packages[0]).unwrap();
        write(&out, &plan, &plan.packages[0], &[bin]).unwrap();

        let inspected = inspect_vpkg(&out).unwrap();
        assert_eq!(inspected.manifest.package.id.as_str(), "demo-app");
        assert_eq!(inspected.manifest.package.version, "1.2.3");
        assert!(inspected.entries.contains(&"bin/demo".to_owned()));
        assert!(inspected.entries.contains(&"CHECKSUMS.sha256".to_owned()));
        assert!(inspected.entries.contains(&"vpkg.toml".to_owned()));

        let reg_dir = dir.path().join("registry");
        let records = publish_to_registry(
            &RegistryPublishOptions {
                root: reg_dir.clone(),
                init: true,
                name: "test-reg".into(),
                base_url: Some("https://pkg.example.org".into()),
                force: false,
            },
            std::slice::from_ref(&out),
        )
        .unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, "demo-app");
        assert!(reg_dir.join("registry.toml").is_file());
        assert!(reg_dir.join(&records[0].artifact).is_file());
    }
}
