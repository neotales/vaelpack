//! First-class `vpack.ts` / `vpack.js` configuration loading, normalization, and lifecycle hooks.

use crate::{Error, Plan};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};
use vpack_script::{ConfigContext, GitContext};

/// Runtime options passed when loading a release configuration.
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// Build a snapshot release without requiring a clean git tag.
    pub snapshot: bool,
    /// Build a nightly release using the configured nightly version template.
    pub nightly: bool,
    /// Optional target filter (`os-arch`, e.g. `linux-x86_64`) for partial/split builds.
    pub targets: Vec<String>,
}

/// Returns `true` when `path` has a JavaScript or TypeScript module extension.
#[must_use]
pub fn is_script_config(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|v| v.to_str()),
        Some("ts" | "mts" | "js" | "mjs")
    )
}

/// Captures git repository metadata for the directory containing `dir`.
///
/// Non-fatal when `dir` is not inside a git worktree or `git` is absent.
#[must_use]
pub fn detect_git_context(dir: &Path) -> GitContext {
    let run_git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if s.is_empty() { None } else { Some(s) }
    };

    let commit = run_git(&["rev-parse", "HEAD"]).unwrap_or_default();
    let short_commit = run_git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_default();
    let branch = run_git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let tag = run_git(&["describe", "--tags", "--exact-match"]).unwrap_or_default();
    let previous_tag = if tag.is_empty() {
        run_git(&["describe", "--tags", "--abbrev=0"]).unwrap_or_default()
    } else {
        run_git(&["describe", "--tags", "--abbrev=0", &format!("{tag}^")]).unwrap_or_default()
    };
    let dirty = run_git(&["status", "--porcelain"]).is_some();

    GitContext {
        tag,
        previous_tag,
        commit,
        short_commit,
        branch,
        dirty,
    }
}

/// Builds a [`ConfigContext`] for evaluating a `vpack.ts` / `vpack.js` file.
#[must_use]
pub fn build_context(path: &Path, opts: &LoadOptions) -> ConfigContext {
    let project_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let git = detect_git_context(&project_dir);
    ConfigContext {
        host_os: std::env::consts::OS.to_owned(),
        host_arch: std::env::consts::ARCH.to_owned(),
        project_dir: project_dir.display().to_string(),
        config_path: path.display().to_string(),
        env,
        snapshot: opts.snapshot,
        nightly: opts.nightly,
        git,
    }
}

/// Evaluates a `vpack.ts` / `vpack.js` file via `vpack-script`, normalizing TS/JS idioms.
///
/// # Errors
/// Returns an error if `quickjs` is disabled, evaluation fails, or the output is invalid JSON.
pub fn eval_config(path: &Path, opts: &LoadOptions) -> Result<(Value, Vec<String>), Error> {
    if !vpack_script::AVAILABLE {
        return Err("vpack.ts/vpack.js config requires the quickjs feature".into());
    }
    let ctx = build_context(path, opts);
    let evaluated = vpack_script::eval_config_file(path, &ctx)?;
    let raw: Value = serde_json::from_str(&evaluated.config_json).map_err(Error::Json)?;
    let normalized = normalize_js_config(raw);
    Ok((normalized, evaluated.hooks))
}

/// Invokes a named JS/TS lifecycle hook from a `vpack.ts` / `vpack.js` config file.
///
/// If the hook is `amend_plan` and returns a modified object, it is normalized and deserialized
/// into a [`Plan`]. Other hooks (`before_build`, `after_build`, `before_package`, `after_package`)
/// run for their side effects and ignore return values.
///
/// # Errors
/// Returns an error if the hook fails or returns an invalid plan.
pub fn run_hook(
    config_path: &Path,
    hook_name: &str,
    plan: &Plan,
    opts: &LoadOptions,
) -> Result<Option<Plan>, Error> {
    if !vpack_script::AVAILABLE {
        return Err("vpack.ts/vpack.js hook requires the quickjs feature".into());
    }
    let ctx = build_context(config_path, opts);
    let payload = serde_json::to_string(plan).map_err(Error::Json)?;
    let Some(result_json) = vpack_script::run_hook(config_path, hook_name, &payload, &ctx)? else {
        return Ok(None);
    };
    if hook_name == "amend_plan" {
        let raw: Value = serde_json::from_str(&result_json).map_err(Error::Json)?;
        let normalized = normalize_js_config(raw);
        let mut updated: Plan = serde_json::from_value(normalized).map_err(Error::Json)?;
        updated.source_script.clone_from(&plan.source_script);
        updated.js_hooks.clone_from(&plan.js_hooks);
        Ok(Some(updated))
    } else {
        Ok(None)
    }
}

/// Normalizes ergonomic TypeScript/JavaScript config objects into canonical schema 1 JSON.
///
/// - Defaults `schema` to `1` when omitted.
/// - Aliases top-level plural keys (`targets` -> `target`, `artifacts` -> `artifact`,
///   `packages` -> `package`, `checksums` -> `checksum`).
/// - Converts `camelCase` field names to `snake_case` while preserving user-defined string map keys
///   (`env`, `labels`, `architectures`, `deb_architectures`, `rpm_architectures`,
///   `pacman_architectures`, `npm_platforms`, `platforms`).
#[must_use]
pub fn normalize_js_config(value: Value) -> Value {
    let Value::Object(mut obj) = normalize_value(value, false) else {
        return Value::Null;
    };
    if !obj.contains_key("schema") {
        obj.insert("schema".into(), Value::from(1_u64));
    }
    for (plural, singular) in [
        ("targets", "target"),
        ("artifacts", "artifact"),
        ("packages", "package"),
        ("checksums", "checksum"),
    ] {
        if let Some(val) = obj.remove(plural)
            && !obj.contains_key(singular)
        {
            obj.insert(singular.into(), val);
        }
    }
    Value::Object(obj)
}

const PRESERVE_MAP_KEYS: &[&str] = &[
    "env",
    "labels",
    "architectures",
    "deb_architectures",
    "rpm_architectures",
    "pacman_architectures",
    "npm_platforms",
    "platforms",
];

fn normalize_value(value: Value, preserve_keys: bool) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                let key = if preserve_keys { k } else { camel_to_snake(&k) };
                let child_preserve = PRESERVE_MAP_KEYS.contains(&key.as_str());
                let normalized = normalize_value(v, child_preserve);
                out.insert(key, normalized);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| normalize_value(item, false))
                .collect(),
        ),
        other => other,
    }
}

fn camel_to_snake(input: &str) -> String {
    if !input.chars().any(|c| c.is_ascii_uppercase()) {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len() + 4);
    for (idx, ch) in input.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_camel_case_and_plural_ts_keys_preserving_target_maps() {
        let input = serde_json::json!({
            "project": { "name": "demo", "version": "1.0.0" },
            "targets": [{ "os": "linux", "arch": "x86_64" }],
            "artifacts": [{
                "id": "app",
                "path": "app-{os}-{arch}",
                "matrix": true,
                "debArchitectures": { "linux-x86_64": "amd64" },
                "build": { "tool": "cargo", "manifestPath": "Cargo.toml" }
            }],
            "packages": [{
                "format": "winget",
                "artifacts": [],
                "winget": {
                    "identifier": "Pub.App",
                    "locale": "en-US",
                    "publisher": "Pub",
                    "name": "App",
                    "license": "MIT",
                    "description": "Demo",
                    "url": "https://example.org/app.exe",
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "architecture": "x64",
                    "installerType": "exe"
                }
            }],
            "checksums": { "algorithms": ["sha256"] }
        });
        let out = normalize_js_config(input);
        assert_eq!(out["schema"], 1);
        assert!(out["target"].is_array());
        assert!(out["artifact"].is_array());
        assert_eq!(out["artifact"][0]["build"]["manifest_path"], "Cargo.toml");
        assert_eq!(
            out["artifact"][0]["deb_architectures"]["linux-x86_64"],
            "amd64"
        );
        assert_eq!(out["package"][0]["winget"]["installer_type"], "exe");
        assert_eq!(out["checksum"]["algorithms"][0], "sha256");
    }
}
