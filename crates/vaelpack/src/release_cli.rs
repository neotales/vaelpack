//! Unified `vpack release` orchestrator and `vpack publish --to git-repo`
//! (Homebrew Tap, Scoop Bucket, `WinGet` manifests, AUR) publisher.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

/// Runs `vpack release ...`: build -> package -> changelog -> optional publish -> announce.
#[allow(clippy::too_many_lines)]
pub fn run_release(
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut config: Option<PathBuf> = None;
    let mut load_opts = vaelpack_plan::LoadOptions::default();
    let mut skip_build = false;
    let mut skip_publish = false;
    let mut skip_announce = false;
    let mut dry_run = false;
    let mut publish_dir: Option<PathBuf> = None;
    let mut changelog_out: Option<PathBuf> = None;
    let mut notify_bin: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                config = Some(PathBuf::from(args.next().ok_or("missing --config path")?));
            }
            "--snapshot" => load_opts.snapshot = true,
            "--nightly" => load_opts.nightly = true,
            "--target" => load_opts
                .targets
                .push(args.next().ok_or("missing --target value")?),
            "--env-file" => load_opts
                .env_files
                .push(PathBuf::from(args.next().ok_or("missing --env-file path")?)),
            "--skip-build" => skip_build = true,
            "--skip-publish" => skip_publish = true,
            "--skip-announce" => skip_announce = true,
            "--dry-run" => dry_run = true,
            "--publish-dir" => {
                publish_dir = Some(PathBuf::from(
                    args.next().ok_or("missing --publish-dir path")?,
                ));
            }
            "--changelog-out" => {
                changelog_out = Some(PathBuf::from(
                    args.next().ok_or("missing --changelog-out path")?,
                ));
            }
            "--notify-bin" => {
                notify_bin = Some(PathBuf::from(
                    args.next().ok_or("missing --notify-bin path")?,
                ));
            }
            other => return Err(format!("unknown release option `{other}`").into()),
        }
    }

    let config_path = config
        .or_else(super::discover_config)
        .ok_or("no config found")?;
    let plan = vaelpack_plan::load_with_options(&config_path, &load_opts)?;

    if !dry_run {
        if !skip_build {
            vaelpack_plan::build(&plan)?;
        }
        vaelpack_plan::package(&plan)?;
    }

    let mut changelog_path: Option<String> = None;
    if plan.changelog.is_some() || changelog_out.is_some() {
        let cfg = plan.changelog.clone().unwrap_or_default();
        let cwd = std::env::current_dir()?;
        if let Ok(commits) = vaelpack_plan::changelog::read_git_commits(&cwd, None, None)
            && let Ok(rendered) = vaelpack_plan::changelog::format_changelog(&commits, &cfg)
        {
            let target_file = changelog_out.unwrap_or_else(|| plan.dist.join("CHANGELOG.md"));
            if !dry_run {
                if let Some(parent) = target_file.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&target_file, rendered)?;
            }
            changelog_path = Some(target_file.display().to_string());
        }
    }

    let mut published_dir: Option<String> = None;
    if !skip_publish
        && !dry_run
        && let Some(out_dir) = &publish_dir
    {
        vaelpack_plan::publish_dir(&plan, out_dir)?;
        published_dir = Some(out_dir.display().to_string());
    }

    let mut announced = false;
    if !skip_announce && plan.announce.as_ref().is_some_and(|a| a.enabled) {
        let mut announce_args = vec!["--config".to_owned(), config_path.display().to_string()];
        if dry_run {
            announce_args.push("--dry-run".to_owned());
        }
        if let Some(bin) = &notify_bin {
            announce_args.push("--notify-bin".to_owned());
            announce_args.push(bin.display().to_string());
        }
        super::pro_cli::run_announce(announce_args.into_iter())?;
        announced = true;
    }

    let mut dist_files = Vec::new();
    if plan.dist.is_dir() {
        for entry in fs::read_dir(&plan.dist)? {
            let path = entry?.path();
            if path.is_file() {
                dist_files.push(path.display().to_string());
            }
        }
        dist_files.sort();
    }

    let summary = serde_json::json!({
        "project": plan.project.name,
        "version": plan.project.version,
        "dist": plan.dist.display().to_string(),
        "dry_run": dry_run,
        "outputs": dist_files,
        "changelog": changelog_path,
        "published_dir": published_dir,
        "announced": announced,
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

fn validate_safe_rel_subdir(raw: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let p = Path::new(raw);
    if p.is_absolute() {
        return Err("git-repo --dest must be a relative path inside --repo-dir".into());
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => clean.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("git-repo --dest cannot escape --repo-dir".into());
            }
        }
    }
    Ok(clean)
}

/// Runs `vpack publish --to git-repo ...` to update Homebrew taps, Scoop buckets,
/// `WinGet` manifest repos, or AUR repositories cleanly with optional `--dry-run`.
#[allow(clippy::too_many_lines)]
pub fn run_publish_git_repo(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut repo_dir: Option<PathBuf> = None;
    let mut dest_subdir: Option<String> = None;
    let mut commit_message: Option<String> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dry_run = false;

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--to" => {
                let target = iter.next().ok_or("missing --to value")?;
                if target != "git-repo" {
                    return Err(format!("unexpected --to value `{target}`").into());
                }
            }
            "--repo-dir" | "--out" => {
                repo_dir = Some(PathBuf::from(iter.next().ok_or("missing --repo-dir path")?));
            }
            "--dest" => {
                dest_subdir = Some(iter.next().ok_or("missing --dest relative path")?.clone());
            }
            "--file" => {
                files.push(PathBuf::from(iter.next().ok_or("missing --file path")?));
            }
            "--commit-message" => {
                commit_message = Some(iter.next().ok_or("missing --commit-message value")?.clone());
            }
            "--dry-run" => dry_run = true,
            other => return Err(format!("unknown publish --to git-repo option `{other}`").into()),
        }
    }

    let repo = repo_dir.ok_or("publish --to git-repo requires --repo-dir PATH")?;
    if !repo.is_dir() {
        return Err(format!(
            "git repository directory does not exist: {}",
            repo.display()
        )
        .into());
    }
    if files.is_empty() {
        return Err("publish --to git-repo requires at least one --file PATH".into());
    }
    let rel_dest = match dest_subdir.as_deref() {
        Some(sub) if !sub.is_empty() => validate_safe_rel_subdir(sub)?,
        _ => PathBuf::new(),
    };

    let target_dir = repo.join(&rel_dest);
    let mut planned = Vec::new();
    for src in &files {
        if !src.is_file() {
            return Err(format!("source file does not exist: {}", src.display()).into());
        }
        let file_name = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid source filename")?;
        let dst = target_dir.join(file_name);
        let rel_in_repo = rel_dest.join(file_name);
        planned.push((src.clone(), dst, rel_in_repo));
    }

    let message =
        commit_message.unwrap_or_else(|| "chore(release): update package manifests".into());
    let mut committed = false;

    if !dry_run {
        fs::create_dir_all(&target_dir)?;
        let mut rel_args = Vec::new();
        for (src, dst, rel) in &planned {
            fs::copy(src, dst)?;
            rel_args.push(rel.to_string_lossy().into_owned());
        }
        let add = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .arg("add")
            .arg("--")
            .args(&rel_args)
            .output()?;
        if !add.status.success() {
            return Err(format!(
                "git add failed: {}",
                String::from_utf8_lossy(&add.stderr).trim()
            )
            .into());
        }
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["diff", "--cached", "--quiet"])
            .status()?;
        if !status.success() {
            let commit = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["commit", "-m", &message])
                .output()?;
            if !commit.status.success() {
                return Err(format!(
                    "git commit failed: {}",
                    String::from_utf8_lossy(&commit.stderr).trim()
                )
                .into());
            }
            committed = true;
        }
    }

    let output = serde_json::json!({
        "repo_dir": repo.display().to_string(),
        "dry_run": dry_run,
        "committed": committed,
        "commit_message": message,
        "files": planned
            .iter()
            .map(|(_, _, rel)| rel.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
    });
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
