//! `vpack changelog` and `vpack sbom` CLI subcommands.

use std::path::{Path, PathBuf};

pub(crate) fn run_changelog(
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut config_path: Option<PathBuf> = None;
    let mut from_ref: Option<String> = None;
    let mut to_ref: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                config_path = Some(PathBuf::from(args.next().ok_or("missing --config value")?));
            }
            "--from" => from_ref = Some(args.next().ok_or("missing --from value")?),
            "--to" => to_ref = Some(args.next().ok_or("missing --to value")?),
            "--out" => {
                out_path = Some(PathBuf::from(args.next().ok_or("missing --out value")?));
            }
            _ => return Err(format!("unknown changelog option {arg}").into()),
        }
    }
    let cfg = if let Some(path) = config_path {
        let plan = vpack_plan::load(&path)?;
        plan.changelog.unwrap_or_default()
    } else if let Some(path) = crate::discover_config() {
        let plan = vpack_plan::load(&path)?;
        plan.changelog.unwrap_or_default()
    } else {
        vpack_plan::changelog::ChangelogConfig::default()
    };
    let commits = vpack_plan::changelog::read_git_commits(
        Path::new("."),
        from_ref.as_deref(),
        to_ref.as_deref(),
    )?;
    let md = vpack_plan::changelog::format_changelog(&commits, &cfg)?;
    if let Some(out) = out_path {
        std::fs::write(&out, &md)?;
    } else {
        print!("{md}");
    }
    Ok(())
}

pub(crate) fn run_sbom(
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut name = "app".to_owned();
    let mut version = "0.1.0".to_owned();
    let mut author = None;
    let mut formats = Vec::new();
    let mut out_dir = PathBuf::from("dist");
    let mut files = Vec::new();
    let mut cargo_lock = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => name = args.next().ok_or("missing --name value")?,
            "--version" => version = args.next().ok_or("missing --version value")?,
            "--author" => author = Some(args.next().ok_or("missing --author value")?),
            "--format" => formats.push(args.next().ok_or("missing --format value")?),
            "--out-dir" => out_dir = PathBuf::from(args.next().ok_or("missing --out-dir value")?),
            "--cargo-lock" => {
                cargo_lock = Some(PathBuf::from(
                    args.next().ok_or("missing --cargo-lock value")?,
                ));
            }
            "--file" => files.push(PathBuf::from(args.next().ok_or("missing --file value")?)),
            _ => return Err(format!("unknown sbom option {arg}").into()),
        }
    }
    if formats.is_empty() {
        formats.push("spdx".to_owned());
        formats.push("cyclonedx".to_owned());
    }
    std::fs::create_dir_all(&out_dir)?;
    let cfg = vpack_plan::sbom::SbomConfig {
        formats,
        author,
        namespace_prefix: None,
        include_cargo_lock: cargo_lock,
    };
    let emitted = vpack_plan::sbom::emit_for_release(&name, &version, &out_dir, &files, &cfg)?;
    for path in emitted {
        println!("{}", path.display());
    }
    Ok(())
}
