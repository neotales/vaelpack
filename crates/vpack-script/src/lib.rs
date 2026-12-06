//! `VaelJS` (`vaeljs-lite-core` / `QuickJS`) configuration and lifecycle hook engine.
//!
//! Evaluates `vpack.ts`, `vpack.mts`, `vpack.js`, and `vpack.mjs` configuration
//! modules (including erasable TypeScript syntax, relative imports, async config
//! factories, `vael:*` standard library modules, and lifecycle hooks) as well as
//! legacy `plan(json)` amendment scripts.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

/// Git repository metadata exposed to `vpack.ts` / `vpack.js` config factories and hooks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitContext {
    /// Current exact git tag if `HEAD` is tagged.
    #[serde(default)]
    pub tag: String,
    /// Previous git tag reachable from `HEAD`.
    #[serde(default)]
    pub previous_tag: String,
    /// Full 40-char commit hash.
    #[serde(default)]
    pub commit: String,
    /// Short 7-char commit hash.
    #[serde(default)]
    pub short_commit: String,
    /// Current branch name.
    #[serde(default)]
    pub branch: String,
    /// Whether the working tree has uncommitted modifications.
    #[serde(default)]
    pub dirty: bool,
}

/// Host and release context passed to `vpack.ts` / `vpack.js` config factories and hooks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigContext {
    /// Host operating system (`std::env::consts::OS`).
    pub host_os: String,
    /// Host CPU architecture (`std::env::consts::ARCH`).
    pub host_arch: String,
    /// Directory containing the configuration file.
    pub project_dir: String,
    /// Path to the configuration file.
    pub config_path: String,
    /// Environment variables captured at load time.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Whether `--snapshot` mode is enabled.
    #[serde(default)]
    pub snapshot: bool,
    /// Whether `--nightly` mode is enabled.
    #[serde(default)]
    pub nightly: bool,
    /// Git repository context.
    #[serde(default)]
    pub git: GitContext,
}

impl Default for ConfigContext {
    fn default() -> Self {
        Self {
            host_os: std::env::consts::OS.to_owned(),
            host_arch: std::env::consts::ARCH.to_owned(),
            project_dir: ".".to_owned(),
            config_path: String::new(),
            env: BTreeMap::new(),
            snapshot: false,
            nightly: false,
            git: GitContext::default(),
        }
    }
}

/// Result of evaluating a `vpack.ts` / `vpack.js` configuration module.
#[derive(Debug, Clone)]
pub struct EvalConfigResult {
    /// Canonical JSON object produced by the config module.
    pub config_json: String,
    /// Canonical `snake_case` names of JS lifecycle hooks discovered on the module/config.
    pub hooks: Vec<String>,
}

/// A script or JS/TS config evaluation failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The binary was compiled without the optional `quickjs` / `vaeljs` feature.
    #[error("script requires the quickjs feature")]
    FeatureRequired,
    /// Path or filesystem preparation failed.
    #[error("cannot prepare script path {path}: {reason}")]
    Path {
        /// Script or config path.
        path: String,
        /// Explanation.
        reason: String,
    },
    /// The `VaelJS` `QuickJS` runtime failed during evaluation.
    #[error("VaelJS {operation} failed: {message}")]
    Interpreter {
        /// Operation that failed.
        operation: &'static str,
        /// Diagnostic message from `VaelJS`.
        message: String,
    },
    /// The script did not produce a valid JSON payload.
    #[error("invalid script output: {0}")]
    Output(String),
}

/// Whether this build includes the embedded `vaeljs-lite-core` `QuickJS` runtime.
pub const AVAILABLE: bool = cfg!(feature = "quickjs");

#[cfg(feature = "quickjs")]
const BEGIN_MARKER: &str = "__VPACK_PAYLOAD_BEGIN__";
#[cfg(feature = "quickjs")]
const END_MARKER: &str = "__VPACK_PAYLOAD_END__";
#[cfg(feature = "quickjs")]
const MEMORY_LIMIT_BYTES: usize = 128 * 1024 * 1024;
#[cfg(feature = "quickjs")]
const INTERRUPT_BUDGET: u64 = 10_000_000;

#[cfg(feature = "quickjs")]
fn extract_framed(captured: &str) -> Result<String, Error> {
    let Some((_, after_begin)) = captured.rsplit_once(BEGIN_MARKER) else {
        return Err(Error::Output("missing payload start marker".into()));
    };
    let Some((payload, _)) = after_begin.split_once(END_MARKER) else {
        return Err(Error::Output("missing payload end marker".into()));
    };
    Ok(payload.trim().to_owned())
}

#[cfg(feature = "quickjs")]
fn run_harness(
    module_name: &str,
    harness_source: &str,
    operation: &'static str,
) -> Result<String, Error> {
    use vaeljs_lite_core::{Runtime, RuntimeOptions};

    let stdout_buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let options = RuntimeOptions::new()
        .with_stdout(std::sync::Arc::clone(&stdout_buf))
        .with_memory_limit(MEMORY_LIMIT_BYTES)
        .with_interrupt_budget(INTERRUPT_BUDGET);
    let mut runtime = Runtime::with_options(options).map_err(|err| Error::Interpreter {
        operation: "initialization",
        message: err.to_string(),
    })?;
    runtime
        .run_source(module_name, harness_source)
        .map_err(|err| Error::Interpreter {
            operation,
            message: err.to_string(),
        })?;
    if let Some(code) = runtime.exit_code()
        && code != 0
    {
        return Err(Error::Interpreter {
            operation,
            message: format!("script exited with status {code}"),
        });
    }
    let captured = {
        let guard = stdout_buf
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        String::from_utf8_lossy(&guard).into_owned()
    };
    extract_framed(&captured)
}

#[cfg(feature = "quickjs")]
#[derive(Deserialize)]
struct ConfigEnvelope {
    config: serde_json::Value,
    hooks: Vec<String>,
}

#[cfg(feature = "quickjs")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookOut {
    has_value: bool,
    value: serde_json::Value,
}

#[cfg(feature = "quickjs")]
fn canonical_module_specifier(path: &Path) -> Result<(String, String), Error> {
    let canonical = std::fs::canonicalize(path).map_err(|err| Error::Path {
        path: path.display().to_string(),
        reason: err.to_string(),
    })?;
    let parent = canonical.parent().ok_or_else(|| Error::Path {
        path: path.display().to_string(),
        reason: "config file has no parent directory".into(),
    })?;
    let file_name = canonical
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(|| Error::Path {
            path: path.display().to_string(),
            reason: "config filename must be valid UTF-8".into(),
        })?;
    let harness_path = parent.join("__vpack_harness__.mjs");
    let harness_name = harness_path
        .to_str()
        .ok_or_else(|| Error::Path {
            path: path.display().to_string(),
            reason: "config directory path must be valid UTF-8".into(),
        })?
        .to_owned();
    let relative_specifier = format!("./{file_name}");
    Ok((harness_name, relative_specifier))
}

/// Evaluates a `vpack.ts`, `vpack.mts`, `vpack.js`, or `vpack.mjs` configuration file.
///
/// The module may export:
/// - `export default { ... }`
/// - `export default defineConfig({ ... })`
/// - `export default (ctx) => ({ ... })` or `export default async (ctx) => ({ ... })`
/// - `export const config = ...` (fallback when `default` is absent)
///
/// Callable lifecycle hooks on `config.hooks` or top-level module exports
/// (`amendPlan`, `beforeBuild`, `afterBuild`, `beforePackage`, `afterPackage`,
/// `beforeRelease`, `afterRelease`) are detected and returned in [`EvalConfigResult::hooks`].
///
/// # Errors
/// Returns an error if the `quickjs` feature is disabled, the file cannot be read,
/// TypeScript stripping or evaluation fails, or the module does not export an object.
#[cfg(feature = "quickjs")]
pub fn eval_config_file(path: &Path, ctx: &ConfigContext) -> Result<EvalConfigResult, Error> {
    let (harness_name, relative_specifier) = canonical_module_specifier(path)?;
    let spec_json = serde_json::to_string(&relative_specifier)
        .map_err(|e| Error::Output(format!("cannot encode specifier: {e}")))?;
    let ctx_json = serde_json::to_string(ctx)
        .map_err(|e| Error::Output(format!("cannot encode config context: {e}")))?;

    let harness = format!(
        r#"
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __ctx = {ctx_json};
globalThis.defineConfig = (cfg) => cfg;
globalThis.vpack = Object.freeze({{
    defineConfig: (cfg) => cfg,
    context: __ctx,
}});

const __mod = await import({spec_json});
let __raw = ("default" in __mod) ? __mod.default : (("config" in __mod) ? __mod.config : undefined);
if (typeof __raw === "function") {{
    __raw = await __raw(__ctx);
}}
if (__raw === null || typeof __raw !== "object" || Array.isArray(__raw)) {{
    throw new TypeError("vpack config module must export a configuration object or factory function returning one");
}}

const __hookMap = [
    ["amend_plan", "amendPlan"],
    ["before_build", "beforeBuild"],
    ["after_build", "afterBuild"],
    ["before_package", "beforePackage"],
    ["after_package", "afterPackage"],
    ["before_release", "beforeRelease"],
    ["after_release", "afterRelease"],
];

const __hooks = [];
const __clone = Object.assign({{}}, __raw);
if (__clone.hooks && typeof __clone.hooks === "object" && !Array.isArray(__clone.hooks)) {{
    const __cleanHooks = Object.assign({{}}, __clone.hooks);
    for (const [snake, camel] of __hookMap) {{
        if (typeof __cleanHooks[camel] === "function") {{
            __hooks.push(snake);
            delete __cleanHooks[camel];
        }} else if (typeof __cleanHooks[snake] === "function") {{
            __hooks.push(snake);
            delete __cleanHooks[snake];
        }}
    }}
    if (Object.keys(__cleanHooks).length === 0) {{
        delete __clone.hooks;
    }} else {{
        __clone.hooks = __cleanHooks;
    }}
}}
for (const [snake, camel] of __hookMap) {{
    if (!__hooks.includes(snake) && (typeof __mod[camel] === "function" || typeof __mod[snake] === "function")) {{
        __hooks.push(snake);
    }}
}}

const __envelope = JSON.stringify({{ config: __clone, hooks: __hooks }});
__emit("\n{BEGIN_MARKER}\n" + __envelope + "\n{END_MARKER}\n");
"#
    );

    let payload = run_harness(&harness_name, &harness, "config evaluation")?;
    let env: ConfigEnvelope =
        serde_json::from_str(&payload).map_err(|e| Error::Output(format!("bad JSON: {e}")))?;
    let config_json = serde_json::to_string(&env.config)
        .map_err(|e| Error::Output(format!("cannot re-encode config: {e}")))?;
    Ok(EvalConfigResult {
        config_json,
        hooks: env.hooks,
    })
}

/// Rejects TS/JS config evaluation when compiled without `quickjs`.
///
/// # Errors
/// Always returns [`Error::FeatureRequired`].
#[cfg(not(feature = "quickjs"))]
pub fn eval_config_file(_path: &Path, _ctx: &ConfigContext) -> Result<EvalConfigResult, Error> {
    Err(Error::FeatureRequired)
}

/// Invokes a named JavaScript/TypeScript lifecycle hook defined in a `vpack.ts` / `vpack.js` file.
///
/// `hook_name` is the canonical `snake_case` name (e.g. `"amend_plan"`, `"before_build"`).
/// Both `snake_case` and `camelCase` hook names (`amendPlan`, `beforeBuild`, etc.) are matched on
/// `config.hooks` and top-level module exports.
///
/// Returns `Ok(Some(json))` when the hook returns a non-`undefined` value, or `Ok(None)` when
/// the hook is absent or returns `undefined`.
///
/// # Errors
/// Returns an error if the `quickjs` feature is disabled or the hook throws.
#[cfg(feature = "quickjs")]
pub fn run_hook(
    path: &Path,
    hook_name: &str,
    payload_json: &str,
    ctx: &ConfigContext,
) -> Result<Option<String>, Error> {
    let (harness_name, relative_specifier) = canonical_module_specifier(path)?;
    let spec_json = serde_json::to_string(&relative_specifier)
        .map_err(|e| Error::Output(format!("cannot encode specifier: {e}")))?;
    let ctx_json = serde_json::to_string(ctx)
        .map_err(|e| Error::Output(format!("cannot encode config context: {e}")))?;
    let hook_snake_json = serde_json::to_string(hook_name)
        .map_err(|e| Error::Output(format!("cannot encode hook name: {e}")))?;
    let hook_camel = snake_to_camel(hook_name);
    let hook_camel_json = serde_json::to_string(&hook_camel)
        .map_err(|e| Error::Output(format!("cannot encode hook camel name: {e}")))?;
    let payload_str_json = serde_json::to_string(payload_json)
        .map_err(|e| Error::Output(format!("cannot encode payload: {e}")))?;

    let harness = format!(
        r#"
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __ctx = {ctx_json};
globalThis.defineConfig = (cfg) => cfg;
globalThis.vpack = Object.freeze({{
    defineConfig: (cfg) => cfg,
    context: __ctx,
}});

const __mod = await import({spec_json});
let __raw = ("default" in __mod) ? __mod.default : (("config" in __mod) ? __mod.config : undefined);
if (typeof __raw === "function") {{
    __raw = await __raw(__ctx);
}}
const __snake = {hook_snake_json};
const __camel = {hook_camel_json};
let __fn = undefined;
if (__raw && typeof __raw === "object" && __raw.hooks && typeof __raw.hooks === "object") {{
    if (typeof __raw.hooks[__camel] === "function") __fn = __raw.hooks[__camel];
    else if (typeof __raw.hooks[__snake] === "function") __fn = __raw.hooks[__snake];
}}
if (!__fn) {{
    if (typeof __mod[__camel] === "function") __fn = __mod[__camel];
    else if (typeof __mod[__snake] === "function") __fn = __mod[__snake];
}}

let __out = {{ hasValue: false, value: null }};
if (typeof __fn === "function") {{
    const __arg = JSON.parse({payload_str_json});
    const __res = await __fn(__arg, __ctx);
    if (__res !== undefined) {{
        __out = {{ hasValue: true, value: __res }};
    }}
}}
__emit("\n{BEGIN_MARKER}\n" + JSON.stringify(__out) + "\n{END_MARKER}\n");
"#
    );

    let payload = run_harness(&harness_name, &harness, "lifecycle hook")?;
    let out: HookOut =
        serde_json::from_str(&payload).map_err(|e| Error::Output(format!("bad hook JSON: {e}")))?;
    if out.has_value {
        let json = serde_json::to_string(&out.value)
            .map_err(|e| Error::Output(format!("cannot encode hook result: {e}")))?;
        Ok(Some(json))
    } else {
        Ok(None)
    }
}

/// Rejects hook execution when compiled without `quickjs`.
///
/// # Errors
/// Always returns [`Error::FeatureRequired`].
#[cfg(not(feature = "quickjs"))]
pub fn run_hook(
    _path: &Path,
    _hook_name: &str,
    _payload_json: &str,
    _ctx: &ConfigContext,
) -> Result<Option<String>, Error> {
    Err(Error::FeatureRequired)
}

#[cfg(feature = "quickjs")]
fn snake_to_camel(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut upper = false;
    for ch in input.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            out.push(ch.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Runs a legacy `plan(json)` amendment script on a JSON string using `VaelJS` `QuickJS`.
///
/// # Errors
/// Returns an error when `quickjs` is unavailable, the script fails, or `plan` does not return a string.
#[cfg(feature = "quickjs")]
pub fn run(source: &str, plan: &str) -> Result<String, Error> {
    let source_json = serde_json::to_string(source)
        .map_err(|e| Error::Output(format!("cannot encode script source: {e}")))?;
    let plan_json = serde_json::to_string(plan)
        .map_err(|e| Error::Output(format!("cannot encode plan json: {e}")))?;

    let harness = format!(
        r#"
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __source = {source_json};
const __planInput = {plan_json};
const __runner = new Function("__planInput", __source + "\n;if (typeof plan !== 'function') {{ throw new TypeError('script must define a plan(json) function'); }}\nreturn plan(__planInput);");
const __result = await __runner(__planInput);
if (typeof __result !== "string") {{
    throw new TypeError("plan(json) must return a JSON string");
}}
__emit("\n{BEGIN_MARKER}\n" + JSON.stringify(__result) + "\n{END_MARKER}\n");
"#
    );

    let payload = run_harness("__vpack_plan_script__.mjs", &harness, "plan script")?;
    serde_json::from_str::<String>(&payload)
        .map_err(|e| Error::Output(format!("invalid plan string result: {e}")))
}

/// Rejects scripts when this build does not include `quickjs`.
///
/// # Errors
/// Always returns an error because the `quickjs` feature is required.
#[cfg(not(feature = "quickjs"))]
pub fn run(_source: &str, _plan: &str) -> Result<String, Error> {
    Err(Error::FeatureRequired)
}

#[cfg(all(test, feature = "quickjs"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn evaluates_typescript_config_with_types_and_define_config() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("vpack.ts");
        fs::write(
            &cfg,
            r#"
interface ProjectInfo {
    name: string;
    version: string;
}

const project: ProjectInfo = { name: "demo-ts", version: "1.2.3" };

export default defineConfig({
    project,
    targets: [{ os: "linux", arch: "x86_64" }],
    artifacts: [{ id: "app", path: "app" }],
    packages: [{ format: "tar.gz", artifacts: ["app"] }],
});
"#,
        )
        .unwrap();

        let result = eval_config_file(&cfg, &ConfigContext::default()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result.config_json).unwrap();
        assert_eq!(parsed["project"]["name"], "demo-ts");
        assert_eq!(parsed["project"]["version"], "1.2.3");
        assert_eq!(result.hooks, Vec::<String>::new());
    }

    #[test]
    fn evaluates_async_factory_with_context_relative_imports_and_vael_builtins() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("shared.ts"),
            r#"
export const targets: Array<{ os: string; arch: string }> = [
    { os: "linux", arch: "x86_64" },
];
"#,
        )
        .unwrap();
        let cfg = dir.path().join("vpack.ts");
        fs::write(
            &cfg,
            r#"
import { join } from "vael:path";
import { targets } from "./shared.ts";

export default async (ctx: { env: Record<string, string>; snapshot: boolean }) => {
    console.log("debug log should not corrupt stdout payload");
    const ver = ctx.snapshot ? "0.0.0-snapshot" : (ctx.env.APP_VERSION ?? "0.1.0");
    return {
        project: { name: "factory-app", version: ver },
        dist: join("out", "dist"),
        targets,
        hooks: {
            amendPlan(plan: Record<string, unknown>) {
                return { ...plan, dist: "amended-dist" };
            },
            beforeBuild() {
                console.log("before build ran");
            },
        },
    };
};
"#,
        )
        .unwrap();

        let mut ctx = ConfigContext::default();
        ctx.env.insert("APP_VERSION".into(), "2.0.0".into());

        let result = eval_config_file(&cfg, &ctx).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result.config_json).unwrap();
        assert_eq!(parsed["project"]["version"], "2.0.0");
        assert_eq!(parsed["dist"], "out/dist");
        assert_eq!(result.hooks, vec!["amend_plan", "before_build"]);

        let amended = run_hook(&cfg, "amend_plan", &result.config_json, &ctx)
            .unwrap()
            .unwrap();
        let amended_val: serde_json::Value = serde_json::from_str(&amended).unwrap();
        assert_eq!(amended_val["dist"], "amended-dist");

        let before = run_hook(&cfg, "before_build", "{}", &ctx).unwrap();
        assert!(before.is_none());
    }

    #[test]
    fn evaluates_javascript_config_and_legacy_plan_script() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("vpack.js");
        fs::write(
            &cfg,
            r#"
export default {
    project: { name: "js-app", version: "0.5.0" },
};
"#,
        )
        .unwrap();

        let result = eval_config_file(&cfg, &ConfigContext::default()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result.config_json).unwrap();
        assert_eq!(parsed["project"]["name"], "js-app");

        let amended = run(
            r#"function plan(json) { const p = JSON.parse(json); p.dist = "custom"; return JSON.stringify(p); }"#,
            r#"{"dist":"dist"}"#,
        )
        .unwrap();
        let val: serde_json::Value = serde_json::from_str(&amended).unwrap();
        assert_eq!(val["dist"], "custom");
    }
}
