//! CLI subcommands for Vaelget `.vpkg` inspection and static registry publishing.

use std::path::PathBuf;

use vaelpack_plan::vpkg::{RegistryPublishOptions, publish_to_registry};

/// Runs `vpack vpkg <subcommand>`.
pub fn run_vpkg(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let sub = args
        .next()
        .ok_or("expected vpkg subcommand (`inspect FILE`)")?;
    match sub.as_str() {
        "inspect" => run_inspect(args),
        other => Err(format!("unknown vpkg subcommand `{other}` (expected `inspect`)").into()),
    }
}

#[cfg(feature = "vaelget")]
fn run_inspect(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let path = args.next().ok_or("missing `.vpkg` file path")?;
    if args.next().is_some() {
        return Err("vpkg inspect takes exactly one `.vpkg` path".into());
    }
    let info = vaelpack_plan::vpkg::inspect_vpkg(std::path::Path::new(&path))?;
    let summary = serde_json::json!({
        "manifest": info.manifest,
        "archive_sha256": info.archive_sha256,
        "checksums": info.checksums,
        "entries": info.entries,
        "manifest_only": info.is_manifest_only(),
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

#[cfg(not(feature = "vaelget"))]
fn run_inspect(_args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    Err("vpkg inspect requires building vaelpack with the `vaelget` feature enabled".into())
}

/// Runs `vpack publish --to vaelget ...`.
pub fn run_publish_vaelget(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut registry: Option<PathBuf> = None;
    let mut init = false;
    let mut name = String::from("vaelget");
    let mut base_url: Option<String> = None;
    let mut force = false;
    let mut config: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut load_opts = vaelpack_plan::LoadOptions::default();

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--to" => {
                let target = iter.next().ok_or("missing --to value")?;
                if target != "vaelget" {
                    return Err(format!("unexpected --to value `{target}`").into());
                }
            }
            "--registry" | "--out" => {
                registry = Some(PathBuf::from(
                    iter.next().ok_or("missing --registry directory path")?,
                ));
            }
            "--init" => init = true,
            "--name" => {
                name.clone_from(iter.next().ok_or("missing --name value")?);
            }
            "--base-url" => {
                base_url = Some(iter.next().ok_or("missing --base-url value")?.clone());
            }
            "--force" => force = true,
            "--file" => {
                files.push(PathBuf::from(iter.next().ok_or("missing --file path")?));
            }
            "--config" => {
                config = Some(PathBuf::from(iter.next().ok_or("missing --config path")?));
            }
            "--snapshot" => load_opts.snapshot = true,
            "--nightly" => load_opts.nightly = true,
            "--target" => {
                load_opts
                    .targets
                    .push(iter.next().ok_or("missing --target value")?.clone());
            }
            "--env-file" => {
                load_opts
                    .env_files
                    .push(PathBuf::from(iter.next().ok_or("missing --env-file path")?));
            }
            other => return Err(format!("unknown publish --to vaelget option `{other}`").into()),
        }
    }

    let root = registry.ok_or("publish --to vaelget requires --registry PATH (or --out PATH)")?;
    if files.is_empty() {
        let config_path = config
            .or_else(super::discover_config)
            .ok_or("no config found and no --file specified")?;
        let plan = vaelpack_plan::load_with_options(&config_path, &load_opts)?;
        if !plan.dist.is_dir() {
            vaelpack_plan::package(&plan)?;
        }
        for entry in std::fs::read_dir(&plan.dist)? {
            let path = entry?.path();
            if path.is_file() {
                files.push(path);
            }
        }
        files.sort();
    }

    let records = publish_to_registry(
        &RegistryPublishOptions {
            root,
            init,
            name,
            base_url,
            force,
        },
        &files,
    )?;
    if records.is_empty() {
        return Err("no `.vpkg` archives or Vaelget manifests found to publish".into());
    }
    println!("{}", serde_json::to_string_pretty(&records)?);
    Ok(())
}
