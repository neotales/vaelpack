//! CLI argument parsing for offline GitHub plans and multi-forge (`GitLab`, `Gitea`, `Forgejo`) releases.
use std::path::PathBuf;

#[allow(clippy::too_many_lines)]
pub(crate) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (mut owner, mut repo, mut tag, mut token_env, mut api_base) =
        (None, None, None, None, None);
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
        return Err("github publishing is not implemented; offline planning requires --to github, --owner, --repo, --tag, --token-env and at least one --asset".into());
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
        if !dry_run {
            return Err(
                "GitHub publishing is not implemented; use --dry-run for an offline plan".into(),
            );
        }
        let inputs = vaelpack_github::Inputs {
            owner: owner.ok_or("missing owner")?.into(),
            repo: repo.ok_or("missing repo")?.into(),
            tag: tag.ok_or("missing tag")?.into(),
            assets: files,
        };
        let plan = vaelpack_github::plan(&inputs)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&plan).map_err(|_| "cannot serialize GitHub plan")?
        );
        return Ok(());
    }
    let forge = vaelpack_github::forge::ForgeKind::parse(target)?;
    let req = vaelpack_github::forge::ForgeReleaseRequest {
        forge,
        api_base: api_base.map(str::to_owned),
        owner: owner.ok_or("missing owner")?.to_owned(),
        repo: repo.ok_or("missing repo")?.to_owned(),
        tag: tag.ok_or("missing tag")?.to_owned(),
        title: None,
        body: None,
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
