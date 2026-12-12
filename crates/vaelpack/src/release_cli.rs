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
    let mut publish_vaelget: Option<PathBuf> = None;
    let mut vaelget_init = false;
    let mut vaelget_name = "vaelget".to_owned();
    let mut vaelget_base_url = None;
    let mut vaelget_force = false;
    let mut publish_forge: Option<String> = None;
    let (mut forge_owner, mut forge_repo, mut forge_tag, mut forge_token_env, mut forge_api_base) =
        (None, None, None, None, None);
    let mut forge_draft = false;
    let mut forge_prerelease = false;
    let mut publish_git_repo: Option<PathBuf> = None;
    let mut git_repo_dest = None;
    let mut git_commit_message = None;
    let mut git_push = false;
    let mut git_files = Vec::new();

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
            "--publish-vaelget" => {
                publish_vaelget = Some(PathBuf::from(
                    args.next().ok_or("missing --publish-vaelget path")?,
                ));
            }
            "--vaelget-init" => vaelget_init = true,
            "--vaelget-name" => vaelget_name = args.next().ok_or("missing --vaelget-name value")?,
            "--vaelget-base-url" => {
                vaelget_base_url = Some(args.next().ok_or("missing --vaelget-base-url value")?);
            }
            "--vaelget-force" => vaelget_force = true,
            "--publish-forge" => {
                publish_forge = Some(args.next().ok_or("missing --publish-forge forge")?);
            }
            "--owner" => forge_owner = Some(args.next().ok_or("missing --owner value")?),
            "--repo" => forge_repo = Some(args.next().ok_or("missing --repo value")?),
            "--tag" => forge_tag = Some(args.next().ok_or("missing --tag value")?),
            "--token-env" => {
                forge_token_env = Some(args.next().ok_or("missing --token-env value")?);
            }
            "--api-base" => forge_api_base = Some(args.next().ok_or("missing --api-base value")?),
            "--draft" => forge_draft = true,
            "--prerelease" => forge_prerelease = true,
            "--publish-git-repo" => {
                publish_git_repo = Some(PathBuf::from(
                    args.next().ok_or("missing --publish-git-repo path")?,
                ));
            }
            "--git-repo-dest" => {
                git_repo_dest = Some(args.next().ok_or("missing --git-repo-dest value")?);
            }
            "--file" => git_files.push(PathBuf::from(args.next().ok_or("missing --file path")?)),
            "--commit-message" => {
                git_commit_message = Some(args.next().ok_or("missing --commit-message value")?);
            }
            "--push" => git_push = true,
            other => return Err(format!("unknown release option `{other}`").into()),
        }
    }

    let config_path = config
        .or_else(super::discover_config)
        .ok_or("no config found")?;
    let plan = vaelpack_plan::load_with_options(&config_path, &load_opts)?;
    let extra_outputs = changelog_out.iter().cloned().collect::<Vec<_>>();
    vaelpack_plan::validate_release_output_paths_with_extra(&plan, &extra_outputs)?;
    if let Some(out_dir) = &publish_dir {
        let mut planned_assets = vaelpack_plan::planned_release_assets(&plan)?;
        planned_assets.extend(extra_outputs);
        vaelpack_plan::validate_publish_files(&planned_assets, out_dir)?;
    }

    let mut produced_assets = Vec::new();
    if !dry_run {
        produced_assets = if skip_build {
            vaelpack_plan::package_prebuilt_with_outputs(&plan)?
        } else {
            vaelpack_plan::package_with_outputs(&plan)?
        };
    }

    let mut changelog_path: Option<String> = None;
    let mut changelog_body: Option<String> = None;
    if plan.changelog.as_ref().is_some_and(|cfg| !cfg.disable) || changelog_out.is_some() {
        let cfg = plan.changelog.clone().unwrap_or_default();
        let cwd = std::env::current_dir()?;
        if let Ok(commits) = vaelpack_plan::changelog::read_git_commits(&cwd, None, None)
            && let Ok(rendered) = vaelpack_plan::changelog::format_changelog(&commits, &cfg)
        {
            let target_file = changelog_out
                .clone()
                .unwrap_or_else(|| plan.dist.join("CHANGELOG.md"));
            let already_packaged = produced_assets.contains(&target_file);
            changelog_body = Some(if already_packaged {
                fs::read_to_string(&target_file).map_err(|_| "cannot read changelog output")?
            } else {
                rendered.clone()
            });
            if !dry_run && !already_packaged {
                if let Some(parent) = target_file.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)
                        .map_err(|_| "cannot create changelog output directory")?;
                }
                fs::write(&target_file, rendered).map_err(|_| "cannot write changelog output")?;
            }
            changelog_path = Some(target_file.display().to_string());
        }
    }

    let mut published_dir: Option<String> = None;
    let mut published = serde_json::Map::new();
    if !skip_publish {
        let mut assets: Vec<PathBuf> = if dry_run {
            vaelpack_plan::planned_release_assets(&plan)?
        } else {
            for path in &produced_assets {
                let metadata = fs::symlink_metadata(path)?;
                if !metadata.file_type().is_file() {
                    return Err("release output is not a regular file".into());
                }
            }
            produced_assets.clone()
        };
        if let Some(path) = changelog_path.as_ref().map(PathBuf::from)
            && !assets.contains(&path)
        {
            assets.push(path);
        }
        if !dry_run && let Some(out_dir) = &publish_dir {
            vaelpack_plan::publish_files(&assets, out_dir)?;
            published_dir = Some(out_dir.display().to_string());
        }
        if let Some(registry) = publish_vaelget {
            let files = if git_files.is_empty() {
                assets.clone()
            } else {
                git_files.clone()
            };
            let result = if dry_run {
                serde_json::json!({
                    "registry": registry,
                    "dry_run": true,
                    "files": files.iter().filter_map(|path| path.file_name()).map(|name| name.to_string_lossy()).collect::<Vec<_>>(),
                    "init": vaelget_init,
                    "force": vaelget_force,
                })
            } else {
                let records = vaelpack_plan::vpkg::publish_to_registry(
                    &vaelpack_plan::vpkg::RegistryPublishOptions {
                        root: registry.clone(),
                        init: vaelget_init,
                        name: vaelget_name,
                        base_url: vaelget_base_url,
                        force: vaelget_force,
                    },
                    &files,
                )?;
                serde_json::json!({"registry": registry, "dry_run": false, "records": records})
            };
            published.insert("vaelget".into(), result);
        }
        if let Some(forge_name) = publish_forge {
            let forge = vaelpack_github::forge::ForgeKind::parse(&forge_name)?;
            let request = vaelpack_github::forge::ForgeReleaseRequest {
                forge,
                api_base: forge_api_base,
                owner: forge_owner.ok_or("missing --owner")?,
                repo: forge_repo.ok_or("missing --repo")?,
                tag: forge_tag.unwrap_or_else(|| format!("v{}", plan.project.version)),
                title: None,
                body: changelog_body.clone(),
                draft: forge_draft,
                prerelease: forge_prerelease,
                token_env: forge_token_env.unwrap_or_else(|| {
                    match forge_name.as_str() {
                        "github" => "GITHUB_TOKEN",
                        "gitlab" => "GITLAB_TOKEN",
                        "gitea" => "GITEA_TOKEN",
                        _ => "FORGEJO_TOKEN",
                    }
                    .to_owned()
                }),
                assets: assets.clone(),
            };
            let result = if dry_run {
                vaelpack_github::forge::plan_release(&request)?
            } else {
                vaelpack_github::forge::publish_release(&request)?
            };
            published.insert("forge".into(), serde_json::to_value(result)?);
        }
        if let Some(repo) = publish_git_repo {
            if git_files.is_empty() {
                git_files = assets;
            }
            let mut publish_args = vec![
                "--to".into(),
                "git-repo".into(),
                "--repo-dir".into(),
                repo.display().to_string(),
            ];
            if let Some(dest) = git_repo_dest {
                publish_args.extend(["--dest".into(), dest]);
            }
            for file in &git_files {
                publish_args.extend(["--file".into(), file.display().to_string()]);
            }
            if let Some(message) = git_commit_message {
                publish_args.extend(["--commit-message".into(), message]);
            }
            if dry_run {
                publish_args.push("--dry-run".into());
            }
            if git_push {
                publish_args.push("--push".into());
            }
            let result = publish_git_repo_result(&publish_args)?;
            published.insert("git_repo".into(), result);
        }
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

    let mut dist_files: Vec<String> = if dry_run {
        vaelpack_plan::planned_release_assets(&plan)?
    } else {
        produced_assets
    }
    .into_iter()
    .map(|path| path.display().to_string())
    .collect();
    if let Some(path) = &changelog_path
        && !dist_files.contains(path)
    {
        dist_files.push(path.clone());
    }
    dist_files.sort();

    let summary = serde_json::json!({
        "project": plan.project.name,
        "version": plan.project.version,
        "dist": plan.dist.display().to_string(),
        "dry_run": dry_run,
        "outputs": dist_files,
        "changelog": changelog_path,
        "published_dir": published_dir,
        "published": published,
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
    let output = publish_git_repo_result(args)?;
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn publish_git_repo_result(
    args: &[String],
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let mut repo_dir: Option<PathBuf> = None;
    let mut dest_subdir: Option<String> = None;
    let mut commit_message: Option<String> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dry_run = false;
    let mut push = false;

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
            "--push" => push = true,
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
    let mut pushed = false;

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
        if push {
            let push_result = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["push"])
                .output()?;
            if !push_result.status.success() {
                return Err(format!(
                    "git push failed: {}",
                    String::from_utf8_lossy(&push_result.stderr).trim()
                )
                .into());
            }
            pushed = true;
        }
    }

    Ok(serde_json::json!({
        "repo_dir": repo.display().to_string(),
        "dry_run": dry_run,
        "committed": committed,
        "pushed": pushed,
        "commit_message": message,
        "files": planned
            .iter()
            .map(|(_, _, rel)| rel.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
    }))
}
