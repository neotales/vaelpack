//! Git changelog generation with `GoReleaser` Pro grouping, filtering, and sorting.

use crate::Error;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{fmt::Write as _, path::Path, process::Command};

/// A single commit entry used when building release notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitEntry {
    /// Short commit hash.
    pub short_hash: String,
    /// Commit subject line.
    pub subject: String,
    /// Commit author name.
    pub author: String,
}

/// A named changelog section matching commits by regex.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangelogGroup {
    /// Section heading (e.g. `"Features"`).
    pub title: String,
    /// Optional regex matching the commit subject; if omitted, acts as catch-all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regexp: Option<String>,
    /// Display priority (lower renders first).
    #[serde(default)]
    pub order: i32,
}

/// GoReleaser-compatible changelog configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangelogConfig {
    /// Disable automatic changelog generation.
    #[serde(default)]
    pub disable: bool,
    /// Commit ordering (`"asc"` or `"desc"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    /// Optional Markdown header prepended to the changelog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Optional Markdown footer appended to the changelog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    /// Regex patterns excluding matching commits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Optional regex patterns restricting changelog to matching commits only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    /// Ordered sections grouping commits by regex (`GoReleaser` Pro).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ChangelogGroup>,
}

/// Reads commits from git history between `from_ref` and `to_ref` (defaults to `HEAD`).
///
/// # Errors
/// Returns an error if `git log` fails.
pub fn read_git_commits(
    repo_dir: &Path,
    from_ref: Option<&str>,
    to_ref: Option<&str>,
) -> Result<Vec<CommitEntry>, Error> {
    let range = match (from_ref, to_ref) {
        (Some(from), Some(to)) if !from.is_empty() => format!("{from}..{to}"),
        (Some(from), None) if !from.is_empty() => format!("{from}..HEAD"),
        (_, Some(to)) => to.to_owned(),
        _ => "HEAD".to_owned(),
    };
    let output = Command::new("git")
        .current_dir(repo_dir)
        .args(["log", "--pretty=format:%h\t%s\t%an", &range])
        .output()
        .map_err(|e| Error::Invalid(format!("cannot run git log: {e}")))?;
    if !output.status.success() {
        return Err(Error::Invalid(format!(
            "git log failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut commits = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.splitn(3, '\t');
        if let (Some(hash), Some(subject), Some(author)) =
            (parts.next(), parts.next(), parts.next())
        {
            commits.push(CommitEntry {
                short_hash: hash.to_owned(),
                subject: subject.to_owned(),
                author: author.to_owned(),
            });
        }
    }
    Ok(commits)
}

/// Formats `commits` into Markdown according to `config`.
///
/// # Errors
/// Returns an error when any configured regex or sort order is invalid.
pub fn format_changelog(
    commits: &[CommitEntry],
    config: &ChangelogConfig,
) -> Result<String, Error> {
    let excludes: Vec<Regex> = config
        .exclude
        .iter()
        .map(|p| Regex::new(p).map_err(|e| Error::Invalid(format!("invalid exclude regex: {e}"))))
        .collect::<Result<_, _>>()?;
    let includes: Vec<Regex> = config
        .include
        .iter()
        .map(|p| Regex::new(p).map_err(|e| Error::Invalid(format!("invalid include regex: {e}"))))
        .collect::<Result<_, _>>()?;

    let mut filtered: Vec<&CommitEntry> = commits
        .iter()
        .filter(|entry| {
            if excludes.iter().any(|re| re.is_match(&entry.subject)) {
                return false;
            }
            if !includes.is_empty() && !includes.iter().any(|re| re.is_match(&entry.subject)) {
                return false;
            }
            true
        })
        .collect();

    match config.sort.as_deref() {
        Some("asc") => filtered.sort_by(|a, b| a.subject.cmp(&b.subject)),
        Some("desc") => filtered.sort_by(|a, b| b.subject.cmp(&a.subject)),
        None | Some("") => {}
        Some(other) => {
            return Err(Error::Invalid(format!(
                "unsupported changelog sort {other}; expected asc or desc"
            )));
        }
    }

    let mut out = String::new();
    if let Some(header) = &config.header
        && !header.is_empty()
    {
        out.push_str(header);
        if !header.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }

    if config.groups.is_empty() {
        out.push_str("## Changelog\n\n");
        for entry in &filtered {
            let _ = writeln!(out, "* {} {}", entry.short_hash, entry.subject);
        }
    } else {
        write_grouped_sections(&mut out, &filtered, &config.groups)?;
    }

    if let Some(footer) = &config.footer
        && !footer.is_empty()
    {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(footer);
        if !footer.ends_with('\n') {
            out.push('\n');
        }
    }
    Ok(out)
}

fn write_grouped_sections(
    out: &mut String,
    filtered: &[&CommitEntry],
    groups: &[ChangelogGroup],
) -> Result<(), Error> {
    let mut compiled: Vec<(i32, usize, &str, Option<Regex>)> = Vec::new();
    for (idx, group) in groups.iter().enumerate() {
        let re = match &group.regexp {
            Some(pat) if !pat.is_empty() => Some(
                Regex::new(pat).map_err(|e| Error::Invalid(format!("invalid group regex: {e}")))?,
            ),
            _ => None,
        };
        compiled.push((group.order, idx, group.title.as_str(), re));
    }
    compiled.sort_by_key(|(order, idx, _, _)| (*order, *idx));

    let mut buckets: Vec<Vec<&CommitEntry>> = vec![Vec::new(); compiled.len()];
    let mut others: Vec<&CommitEntry> = Vec::new();

    for entry in filtered {
        let mut matched = false;
        for (slot, (_, _, _, re)) in compiled.iter().enumerate() {
            let is_match = match re {
                Some(pat) => pat.is_match(&entry.subject),
                None => true,
            };
            if is_match {
                buckets[slot].push(entry);
                matched = true;
                break;
            }
        }
        if !matched {
            others.push(entry);
        }
    }

    for ((_, _, title, _), items) in compiled.iter().zip(buckets.iter()) {
        if items.is_empty() {
            continue;
        }
        let _ = writeln!(out, "### {title}\n");
        for entry in items {
            let _ = writeln!(out, "* {} {}", entry.short_hash, entry.subject);
        }
        out.push('\n');
    }
    if !others.is_empty() {
        out.push_str("### Others\n\n");
        for entry in others {
            let _ = writeln!(out, "* {} {}", entry.short_hash, entry.subject);
        }
        out.push('\n');
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_filters_and_sorts_commits() {
        let commits = vec![
            CommitEntry {
                short_hash: "1111111".into(),
                subject: "feat(cli): add init command".into(),
                author: "Dev".into(),
            },
            CommitEntry {
                short_hash: "2222222".into(),
                subject: "fix(msi): escape product name".into(),
                author: "Dev".into(),
            },
            CommitEntry {
                short_hash: "3333333".into(),
                subject: "chore(deps): bump serde".into(),
                author: "Bot".into(),
            },
            CommitEntry {
                short_hash: "4444444".into(),
                subject: "refactor: simplify planner".into(),
                author: "Dev".into(),
            },
        ];
        let cfg = ChangelogConfig {
            disable: false,
            sort: Some("asc".into()),
            header: Some("# Release v1.0.0".into()),
            footer: Some("Full diff on GitHub.".into()),
            exclude: vec!["^chore\\(deps\\):".into()],
            include: vec![],
            groups: vec![
                ChangelogGroup {
                    title: "Features".into(),
                    regexp: Some("^feat".into()),
                    order: 0,
                },
                ChangelogGroup {
                    title: "Bug Fixes".into(),
                    regexp: Some("^fix".into()),
                    order: 1,
                },
            ],
        };
        let md = format_changelog(&commits, &cfg).unwrap();
        assert!(md.contains("# Release v1.0.0"));
        assert!(md.contains("### Features\n\n* 1111111 feat(cli): add init command"));
        assert!(md.contains("### Bug Fixes\n\n* 2222222 fix(msi): escape product name"));
        assert!(md.contains("### Others\n\n* 4444444 refactor: simplify planner"));
        assert!(!md.contains("bump serde"));
        assert!(md.contains("Full diff on GitHub."));
    }
}
