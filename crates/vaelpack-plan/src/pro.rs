//! `GoReleaser` & `GoReleaser` Pro pipeline features: hooks, signing hooks, includes, monorepo,
//! snapshot/nightly versioning, partial target filtering, extra archive files, and announcement specs.

use crate::{
    Error, LoadOptions, Plan, Target, js_config,
    template::{self, TemplateContext},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Extra file bundled into an archive (`tar.*` or `zip`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtraFile {
    /// Source file path on disk.
    pub src: PathBuf,
    /// Optional destination relative path inside the archive (defaults to source filename).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dst: Option<String>,
    /// Optional Unix file mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
}

/// Controls wrapping archive contents inside a top-level directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WrapInDirectory {
    /// `true` wraps in `<project>-<version>` (or `<project>-<version>-<os>-<arch>` for matrix).
    Bool(bool),
    /// Explicit directory name (supports Go templates).
    Dir(String),
}

/// Per-OS archive format override (e.g., use `zip` on `windows` while using `tar.gz` elsewhere).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatOverride {
    /// Target OS name (`windows`, `linux`, `macos`, `freebsd`).
    pub os: String,
    /// Replacement format for matching targets.
    pub format: String,
}

/// Snapshot version configuration (`--snapshot`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotConfig {
    /// Go template for snapshot version (default: `{{ .Version }}-SNAPSHOT-{{ .ShortCommit }}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_template: Option<String>,
}

/// Nightly release configuration (`--nightly`, `GoReleaser` Pro).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NightlyConfig {
    /// Go template for nightly version (default: `{{ .Version }}-nightly.{{ .ShortCommit }}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_template: Option<String>,
    /// Optional tag template for nightly releases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_template: Option<String>,
}

/// Monorepo configuration (`GoReleaser` Pro).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonorepoConfig {
    /// Subdirectory within the monorepo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Tag prefix for this package (e.g. `cli/`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_prefix: Option<String>,
}

/// Command hooks executed via literal argv (no shell evaluation) before/after build/package.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksConfig {
    /// Commands executed before building artifacts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<String>,
    /// Commands executed after packaging completes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
}

/// Release artifact signing configuration (`gpg`, `cosign`, or custom literal-argv `command`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignConfig {
    /// Signing mode: `"gpg"`, `"command"`, or `"cosign"`.
    pub mode: String,
    /// Executable path or name (defaults to `gpg` or `cosign` when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
    /// Literal arguments; `{artifact}` and `{signature}` are replaced per file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Which outputs to sign: `"all"`, `"checksum"`, or `"package"` (default `"checksum"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<String>,
    /// Detached signature extension (default `".sig"` for command/cosign, `".asc"` for gpg).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_ext: Option<String>,
}

/// Announcement destination consumed by `vpack announce` / `vpack-notify`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnounceChannel {
    /// Provider name (`slack`, `discord`, `teams`, `mattermost`, `mastodon`, `bluesky`, `telegram`, `webhook`).
    pub provider: String,
    /// Name of the environment variable holding the webhook URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url_env: Option<String>,
    /// Name of the environment variable holding an auth token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// Optional explicit API endpoint (e.g. Mastodon instance or Bluesky PDS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Optional channel or handle identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// Optional chat ID (Telegram).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
}

/// Release announcement specification forwarded to the standalone `vpack-notify` CLI.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnounceConfig {
    /// Whether announcements are enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Optional Go template for the announcement title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_template: Option<String>,
    /// Optional Go template for the announcement message body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_template: Option<String>,
    /// Target notification channels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<AnnounceChannel>,
}

/// Builds a [`TemplateContext`] from a [`Plan`] and optional concrete [`Target`].
#[must_use]
pub fn template_context(
    plan: &Plan,
    target: Option<&Target>,
    opts: &LoadOptions,
) -> TemplateContext {
    let git = js_config::detect_git_context(Path::new("."));
    let short_commit = if git.short_commit.is_empty() {
        "dev".to_owned()
    } else {
        git.short_commit
    };
    let env: BTreeMap<String, String> = std::env::vars().collect();
    TemplateContext {
        project_name: plan.project.name.clone(),
        version: plan.project.version.clone(),
        tag: if git.tag.is_empty() {
            format!("v{}", plan.project.version)
        } else {
            git.tag
        },
        previous_tag: git.previous_tag,
        commit: git.commit,
        short_commit,
        branch: git.branch,
        os: target.map_or_else(String::new, |t| t.os.clone()),
        arch: target.map_or_else(String::new, |t| plan.display_arch(&t.arch)),
        abi: target.and_then(|t| t.abi.clone()).unwrap_or_default(),
        binary: plan.project.name.clone(),
        dist: plan.dist.display().to_string(),
        is_snapshot: opts.snapshot,
        is_nightly: opts.nightly,
        env,
    }
}

/// Applies `--snapshot` or `--nightly` version template rewriting when requested.
///
/// # Errors
/// Returns an error if the configured template fails to render.
pub fn apply_release_mode(plan: &mut Plan, opts: &LoadOptions) -> Result<(), Error> {
    if opts.snapshot && opts.nightly {
        return Err("cannot combine --snapshot and --nightly".into());
    }
    if opts.snapshot {
        if plan.snapshot.is_none() && plan.source_script.is_some() {
            return Ok(());
        }
        let tmpl = plan
            .snapshot
            .as_ref()
            .and_then(|s| s.version_template.as_deref())
            .unwrap_or("{{ .Version }}-SNAPSHOT-{{ .ShortCommit }}");
        let ctx = template_context(plan, None, opts);
        plan.project.version = template::render(tmpl, &ctx)?;
    } else if opts.nightly {
        if plan.nightly.is_none() && plan.source_script.is_some() {
            return Ok(());
        }
        let tmpl = plan
            .nightly
            .as_ref()
            .and_then(|n| n.version_template.as_deref())
            .unwrap_or("{{ .Version }}-nightly.{{ .ShortCommit }}");
        let ctx = template_context(plan, None, opts);
        plan.project.version = template::render(tmpl, &ctx)?;
    }
    Ok(())
}

/// Filters `plan.targets` according to `--target <os-arch>` partial-build selectors.
///
/// # Errors
/// Returns an error if no targets remain after filtering.
pub fn filter_targets(plan: &mut Plan, filters: &[String]) -> Result<(), Error> {
    if filters.is_empty() {
        return Ok(());
    }
    let preset = plan.arch_preset;
    let overrides = &plan.arch_overrides;
    plan.targets.retain(|t| {
        let canonical = format!("{}-{}", t.os, crate::arch::normalize_arch(&t.arch));
        let displayed = format!(
            "{}-{}",
            t.os,
            crate::arch::resolve_display_arch(&t.arch, preset, overrides)
        );
        filters.iter().any(|f| {
            let norm = crate::arch::normalize_target_key(f);
            norm == canonical || f == &displayed || f == &t.os
        })
    });
    if plan.targets.is_empty() {
        return Err("no configured targets matched --target filter".into());
    }
    Ok(())
}

/// Merges `includes` sub-configurations (TS/JS/TOML/YAML) into `plan` (`GoReleaser` Pro).
///
/// # Errors
/// Returns an error if an included file cannot be loaded or parsed.
pub fn merge_includes(base_dir: &Path, plan: &mut Plan, opts: &LoadOptions) -> Result<(), Error> {
    if plan.includes.is_empty() {
        return Ok(());
    }
    let includes = std::mem::take(&mut plan.includes);
    for rel in includes {
        let full = if rel.is_absolute() {
            rel
        } else {
            base_dir.join(rel)
        };
        let included_val = if js_config::is_script_config(&full) {
            js_config::eval_config(&full, opts)?.0
        } else {
            let input = fs::read_to_string(&full).map_err(|e| {
                Error::Invalid(format!("cannot read include {}: {e}", full.display()))
            })?;
            match full.extension().and_then(|v| v.to_str()) {
                Some("toml") => {
                    let v: toml::Value = toml::from_str(&input).map_err(Error::Toml)?;
                    serde_json::to_value(v).map_err(Error::Json)?
                }
                Some("yaml" | "yml") => serde_yaml::from_str(&input).map_err(Error::Yaml)?,
                _ => {
                    return Err(format!("unsupported include format: {}", full.display()).into());
                }
            }
        };
        let mut inc: Plan = serde_json::from_value(included_val).map_err(Error::Json)?;
        plan.artifacts.append(&mut inc.artifacts);
        plan.packages.append(&mut inc.packages);
        plan.universal_binaries.append(&mut inc.universal_binaries);
        if let Some(inc_hooks) = inc.hooks {
            let hooks = plan.hooks.get_or_insert_with(HooksConfig::default);
            hooks.before.extend(inc_hooks.before);
            hooks.after.extend(inc_hooks.after);
        }
    }
    Ok(())
}

/// Executes literal-argv command hooks without shell evaluation.
///
/// # Errors
/// Returns an error if parsing argv fails or any hook exits non-zero.
pub fn run_command_hooks(commands: &[String], plan: &Plan) -> Result<(), Error> {
    let ctx = template_context(plan, None, &LoadOptions::default());
    let env: BTreeMap<String, String> = BTreeMap::new();
    let options = crate::exec::ExecutionOptions {
        working_directory: Path::new("."),
        environment: &env,
    };
    for raw in commands {
        let rendered = template::render(raw, &ctx)?;
        let argv = neotales_args::split(&rendered);
        if argv.is_empty() {
            return Err("hook command is empty".into());
        }
        let status =
            crate::exec::execute_argv(&argv[0], &argv[1..], &options).map_err(Error::Process)?;
        if !status.success() {
            return Err(format!("hook `{}` exited with {status}", argv[0]).into());
        }
    }
    Ok(())
}

/// Executes configured artifact/checksum signing hooks and returns paths of written signatures.
///
/// # Errors
/// Returns an error if signing mode is unsupported or the signer exits non-zero.
pub fn run_sign_hooks(
    sign: &SignConfig,
    package_outputs: &[PathBuf],
    checksum_outputs: &[PathBuf],
) -> Result<Vec<PathBuf>, Error> {
    let targets: Vec<&PathBuf> = match sign.artifacts.as_deref().unwrap_or("checksum") {
        "all" => package_outputs
            .iter()
            .chain(checksum_outputs.iter())
            .collect(),
        "package" => package_outputs.iter().collect(),
        "checksum" => checksum_outputs.iter().collect(),
        other => {
            return Err(format!("unsupported sign.artifacts selector {other}").into());
        }
    };
    let (default_cmd, default_ext, default_args): (&str, &str, Vec<&str>) = match sign.mode.as_str()
    {
        "gpg" => (
            "gpg",
            ".asc",
            vec![
                "--armor",
                "--detach-sign",
                "--output",
                "{signature}",
                "{artifact}",
            ],
        ),
        "cosign" => (
            "cosign",
            ".sig",
            vec![
                "sign-blob",
                "--output-signature",
                "{signature}",
                "{artifact}",
            ],
        ),
        "command" => ("", ".sig", vec![]),
        other => return Err(format!("unsupported sign mode {other}").into()),
    };
    let cmd = sign
        .cmd
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(default_cmd);
    if cmd.is_empty() {
        return Err("sign mode `command` requires `cmd`".into());
    }
    let ext = checked_signature_extension(sign.signature_ext.as_deref().unwrap_or(default_ext))?;
    let env: BTreeMap<String, String> = BTreeMap::new();
    let options = crate::exec::ExecutionOptions {
        working_directory: Path::new("."),
        environment: &env,
    };

    let mut signatures = Vec::new();
    for artifact in targets {
        let sig_path = PathBuf::from(format!("{}{ext}", artifact.display()));
        let (stage, staged) = crate::staged_output(&sig_path)?;
        let arg_templates: Vec<String> = if sign.args.is_empty() {
            default_args.iter().map(|s| (*s).to_owned()).collect()
        } else {
            sign.args.clone()
        };
        let mut resolved_args = Vec::with_capacity(arg_templates.len());
        for arg in arg_templates {
            resolved_args.push(
                arg.replace("{artifact}", &artifact.to_string_lossy())
                    .replace("{signature}", &staged.to_string_lossy()),
            );
        }
        let status =
            crate::exec::execute_argv(cmd, &resolved_args, &options).map_err(Error::Process)?;
        if !status.success() {
            return Err(format!("signer `{cmd}` failed with {status}").into());
        }
        crate::install_staged_output(&staged, &sig_path)?;
        drop(stage);
        signatures.push(sig_path);
    }
    Ok(signatures)
}

pub(crate) fn checked_signature_extension(ext: &str) -> Result<&str, Error> {
    if ext.is_empty() || ext.contains(['/', '\\', ':']) {
        return Err("invalid signature extension".into());
    }
    Ok(ext)
}
