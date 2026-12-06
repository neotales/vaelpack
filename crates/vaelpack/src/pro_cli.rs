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
        let plan = vaelpack_plan::load(&path)?;
        plan.changelog.unwrap_or_default()
    } else if let Some(path) = crate::discover_config() {
        let plan = vaelpack_plan::load(&path)?;
        plan.changelog.unwrap_or_default()
    } else {
        vaelpack_plan::changelog::ChangelogConfig::default()
    };
    let commits = vaelpack_plan::changelog::read_git_commits(
        Path::new("."),
        from_ref.as_deref(),
        to_ref.as_deref(),
    )?;
    let md = vaelpack_plan::changelog::format_changelog(&commits, &cfg)?;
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
    let cfg = vaelpack_plan::sbom::SbomConfig {
        formats,
        author,
        namespace_prefix: None,
        include_cargo_lock: cargo_lock,
    };
    let emitted = vaelpack_plan::sbom::emit_for_release(&name, &version, &out_dir, &files, &cfg)?;
    for path in emitted {
        println!("{}", path.display());
    }
    Ok(())
}

pub(crate) fn run_announce(
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut config_path: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut notify_bin = "vpack-notify".to_owned();
    let mut out_payload: Option<PathBuf> = None;
    let mut release_url: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                config_path = Some(PathBuf::from(args.next().ok_or("missing --config value")?));
            }
            "--dry-run" => dry_run = true,
            "--notify-bin" => notify_bin = args.next().ok_or("missing --notify-bin value")?,
            "--out-payload" => {
                out_payload = Some(PathBuf::from(
                    args.next().ok_or("missing --out-payload value")?,
                ));
            }
            "--release-url" => {
                release_url = Some(args.next().ok_or("missing --release-url value")?);
            }
            other => return Err(format!("unknown announce option `{other}`").into()),
        }
    }
    let cfg_path = config_path
        .or_else(crate::discover_config)
        .ok_or("no config found")?;
    let plan = vaelpack_plan::load(&cfg_path)?;
    let announce = plan
        .announce
        .as_ref()
        .ok_or("no [announce] section configured")?;
    if !announce.enabled {
        return Err("announcements are disabled (set announce.enabled = true)".into());
    }
    let ctx =
        vaelpack_plan::pro::template_context(&plan, None, &vaelpack_plan::LoadOptions::default());
    let title = vaelpack_plan::template::render(
        announce
            .title_template
            .as_deref()
            .unwrap_or("{{ .ProjectName }} {{ .Tag }} released"),
        &ctx,
    )?;
    let message = vaelpack_plan::template::render(
        announce
            .message_template
            .as_deref()
            .unwrap_or("{{ .ProjectName }} {{ .Version }} is now available!"),
        &ctx,
    )?;
    let payload = serde_json::json!({
        "project": plan.project.name,
        "version": plan.project.version,
        "tag": ctx.tag,
        "title": title,
        "message": message,
        "releaseUrl": release_url,
        "channels": announce.channels,
    });
    let payload_text = serde_json::to_string_pretty(&payload)?;
    if let Some(out) = out_payload {
        std::fs::write(&out, &payload_text)?;
        println!("{}", out.display());
        return Ok(());
    }
    let tmp = tempfile::NamedTempFile::new()?;
    std::fs::write(tmp.path(), &payload_text)?;
    let mut cmd = std::process::Command::new(&notify_bin);
    cmd.args(["send", "--payload", &tmp.path().to_string_lossy()]);
    if dry_run {
        cmd.arg("--dry-run");
    }
    let output = cmd.output().map_err(|e| {
        format!(
            "cannot execute `{notify_bin}` (build/install vpack-notify or pass --notify-bin): {e}"
        )
    })?;
    if !output.status.success() {
        return Err(format!(
            "{notify_bin} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    print!("{}", String::from_utf8_lossy(&output.stdout));
    Ok(())
}
