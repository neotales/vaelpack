//! CLI argument parsing for offline GitHub plans.
use std::path::PathBuf;

pub(crate) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (mut owner, mut repo, mut tag, mut token_env) = (None, None, None, None);
    let mut to = None;
    let mut dry_run = false;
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
        let slot = match arg.as_str() {
            "--to" => &mut to,
            "--owner" => &mut owner,
            "--repo" => &mut repo,
            "--tag" => &mut tag,
            "--token-env" => &mut token_env,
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
    if to != Some("github")
        || [owner, repo, tag, token_env]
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
    if !dry_run {
        return Err(
            "GitHub publishing is not implemented; use --dry-run for an offline plan".into(),
        );
    }
    let inputs = vpack_github::Inputs {
        owner: owner.ok_or("missing owner")?.into(),
        repo: repo.ok_or("missing repo")?.into(),
        tag: tag.ok_or("missing tag")?.into(),
        assets: files,
    };
    let plan = vpack_github::plan(&inputs)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&plan).map_err(|_| "cannot serialize GitHub plan")?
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
