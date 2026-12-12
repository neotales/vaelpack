//! CLI argument parsing for GitHub plans and multi-forge releases.
use std::path::PathBuf;

#[allow(clippy::too_many_lines)]
pub(crate) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (mut owner, mut repo, mut tag, mut token_env, mut api_base, mut title, mut notes_file) =
        (None, None, None, None, None, None, None);
    let mut to = None;
    let mut dry_run = false;
    let mut draft = false;
    let mut prerelease = false;
    let mut files = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--dry-run" {
            if dry_run {
                return Err("duplicate option".into());
            }
            dry_run = true;
            continue;
        }
        if arg == "--draft" {
            draft = true;
            continue;
        }
        if arg == "--prerelease" {
            prerelease = true;
            continue;
        }
        let slot = match arg.as_str() {
            "--to" => &mut to,
            "--owner" => &mut owner,
            "--repo" => &mut repo,
            "--tag" => &mut tag,
            "--token-env" => &mut token_env,
            "--api-base" => &mut api_base,
            "--title" => &mut title,
            "--notes-file" => &mut notes_file,
            "--asset" => {
                files.push(PathBuf::from(value(&mut iter)?));
                continue;
            }
            _ => return Err("unknown GitHub publish option".into()),
        };
        if slot.replace(value(&mut iter)?).is_some() {
            return Err("duplicate option".into());
        }
    }
    let target = to.ok_or("missing --to")?;
    if [owner, repo, tag, token_env]
        .iter()
        .any(|v| v.is_none_or(str::is_empty))
        || files.is_empty()
    {
        return Err(
            "publishing requires --owner, --repo, --tag, --token-env and at least one --asset"
                .into(),
        );
    }
    let env_name = token_env.ok_or("missing token environment variable name")?;
    let mut chars = env_name.chars();
    if !chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err("invalid token environment variable name".into());
    }
    if target == "github" {
        let inputs = vaelpack_github::Inputs {
            owner: owner.ok_or("missing owner")?.into(),
            repo: repo.ok_or("missing repo")?.into(),
            tag: tag.ok_or("missing tag")?.into(),
            assets: files.clone(),
        };
        if dry_run {
            let base = api_base.unwrap_or("https://api.github.com");
            if !base.starts_with("https://")
                || base[8..].is_empty()
                || base[8..].starts_with('/')
                || base[8..].contains('@')
            {
                return Err("API base URL must use HTTPS".into());
            }
            let plan = vaelpack_github::plan(&inputs)?;
            let body = notes_file.map(std::fs::read_to_string).transpose()?;
            let endpoint = format!(
                "{}/repos/{}/{}/releases",
                base.trim_end_matches('/'),
                inputs.owner,
                inputs.repo
            );
            let settings = serde_json::json!({
                "endpoint": endpoint,
                "title": title.unwrap_or(inputs.tag.as_str()),
                "notes": body,
                "draft": draft,
                "prerelease": prerelease,
            });
            let mut plan =
                serde_json::to_value(plan).map_err(|_| "cannot serialize GitHub plan")?;
            plan.as_object_mut()
                .ok_or("invalid GitHub plan")?
                .insert("request".into(), settings);
            println!(
                "{}",
                serde_json::to_string_pretty(&plan).map_err(|_| "cannot serialize GitHub plan")?
            );
        } else {
            // Resolve credentials before opening, statting, or hashing any asset.
            if std::env::var(env_name)
                .ok()
                .is_none_or(|v| v.trim().is_empty())
            {
                return Err("required API token is not set".into());
            }
            let body = notes_file.map(std::fs::read_to_string).transpose()?;
            let result = vaelpack_github::forge::publish_release(
                &vaelpack_github::forge::ForgeReleaseRequest {
                    forge: vaelpack_github::forge::ForgeKind::GitHub,
                    api_base: api_base.map(str::to_owned),
                    owner: inputs.owner,
                    repo: inputs.repo,
                    tag: inputs.tag,
                    title: title.map(str::to_owned),
                    body,
                    draft,
                    prerelease,
                    token_env: env_name.to_owned(),
                    assets: files,
                },
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result)
                    .map_err(|_| "cannot serialize GitHub result")?
            );
        }
        return Ok(());
    }
    let forge = vaelpack_github::forge::ForgeKind::parse(target)?;
    let req = vaelpack_github::forge::ForgeReleaseRequest {
        forge,
        api_base: api_base.map(str::to_owned),
        owner: owner.ok_or("missing owner")?.to_owned(),
        repo: repo.ok_or("missing repo")?.to_owned(),
        tag: tag.ok_or("missing tag")?.to_owned(),
        title: title.map(str::to_owned),
        body: notes_file.map(std::fs::read_to_string).transpose()?,
        draft,
        prerelease,
        token_env: env_name.to_owned(),
        assets: files,
    };
    let result = if dry_run {
        vaelpack_github::forge::plan_release(&req)?
    } else {
        vaelpack_github::forge::publish_release(&req)?
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|_| "cannot serialize forge result")?
    );
    Ok(())
}

fn value<'a>(iter: &mut impl Iterator<Item = &'a String>) -> Result<&'a str, &'static str> {
    let value = iter.next().ok_or("missing option value")?;
    if value.is_empty() || value.starts_with('-') {
        return Err("invalid option value");
    }
    Ok(value)
}
