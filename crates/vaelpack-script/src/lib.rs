//! `VaelJS` (`vaeljs-lite-core` / `QuickJS`) configuration, builder, packager, and lifecycle hook engine.
//!
//! Evaluates `vpack.ts`, `vpack.mts`, `vpack.js`, and `vpack.mjs` configuration
//! modules (including erasable TypeScript syntax, relative imports, `defineConfig((ctx) => ...)`,
//! `vael:*` standard library modules, custom JS/TS artifact builders, custom JS/TS packagers,
//! and lifecycle hooks) as well as legacy `plan(json)` amendment scripts.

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

/// Host, filesystem, environment, and release context passed to `defineConfig((ctx) => ...)` and hooks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)]
pub struct ConfigContext {
    /// Current working directory where `vpack` was invoked.
    pub cwd: String,
    /// Host operating system (`std::env::consts::OS`).
    pub host_os: String,
    /// Host CPU architecture (`std::env::consts::ARCH`).
    pub host_arch: String,
    /// Convenience flag: `true` on Windows hosts.
    #[serde(default)]
    pub is_windows: bool,
    /// Convenience flag: `true` on Linux hosts.
    #[serde(default)]
    pub is_linux: bool,
    /// Convenience flag: `true` on macOS hosts.
    #[serde(default)]
    pub is_macos: bool,
    /// Directory containing the configuration file.
    pub project_dir: String,
    /// Path to the configuration file.
    pub config_path: String,
    /// Environment variables captured at load time (merged with loaded `.env` defaults).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Variables parsed from `.env` and `--env-file` sources.
    #[serde(default)]
    pub dotenv: BTreeMap<String, String>,
    /// Optional `--target` filters passed on the CLI.
    #[serde(default)]
    pub targets: Vec<String>,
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
        let cwd =
            std::env::current_dir().map_or_else(|_| ".".to_owned(), |p| p.display().to_string());
        Self {
            cwd,
            host_os: std::env::consts::OS.to_owned(),
            host_arch: std::env::consts::ARCH.to_owned(),
            is_windows: cfg!(windows),
            is_linux: cfg!(target_os = "linux"),
            is_macos: cfg!(target_os = "macos"),
            project_dir: ".".to_owned(),
            config_path: String::new(),
            env: BTreeMap::new(),
            dotenv: BTreeMap::new(),
            targets: Vec::new(),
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

/// Shared JS prelude that attaches filesystem, process, and env helper methods onto `ctx`.
#[cfg(feature = "quickjs")]
const CTX_PRELUDE: &str = r#"
import * as __vfs from "vael:fs";
import * as __vpath from "vael:path";
import * as __vexec from "vael:exec";

function __attachHelpers(target, baseCtx) {
    const resolvePath = (...parts) => __vpath.resolve(baseCtx.projectDir || baseCtx.cwd || ".", ...parts);
    return Object.assign(target, {
        resolve: resolvePath,
        exists: (p) => {
            try { __vfs.statSync(resolvePath(p)); return true; } catch { return false; }
        },
        readText: (p) => __vfs.readTextFileSync(resolvePath(p)),
        readBytes: (p) => __vfs.readFileSync(resolvePath(p)),
        readJson: (p) => JSON.parse(__vfs.readTextFileSync(resolvePath(p))),
        writeText: (p, text) => __vfs.writeTextFileSync(resolvePath(p), String(text)),
        writeBytes: (p, bytes) => __vfs.writeFileSync(resolvePath(p), bytes),
        exec: (program, args = [], opts = {}) => __vexec.execSync(program, args, opts),
        which: (program) => __vexec.whichSync(program),
        envGet: (key, fallback = "") => {
            if (baseCtx.env && Object.prototype.hasOwnProperty.call(baseCtx.env, key)) {
                return baseCtx.env[key];
            }
            if (baseCtx.dotenv && Object.prototype.hasOwnProperty.call(baseCtx.dotenv, key)) {
                return baseCtx.dotenv[key];
            }
            return fallback;
        },
    });
}
"#;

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
/// - `export default defineConfig((ctx) => ({ ... }))` (sync or async)
/// - `export default (ctx) => ({ ... })` (sync or async)
/// - `export const config = ...` (fallback when `default` is absent)
///
/// Callable lifecycle hooks, custom artifact `build.run(ctx)` functions, and custom
/// package `run(ctx)` functions are detected, registered by hook ID, and stripped prior
/// to JSON serialization so the host invokes them at the appropriate pipeline phase.
///
/// # Errors
/// Returns an error if the `quickjs` feature is disabled, the file cannot be read,
/// TypeScript stripping or evaluation fails, or the module does not export an object.
#[cfg(feature = "quickjs")]
#[allow(clippy::too_many_lines)]
pub fn eval_config_file(path: &Path, ctx: &ConfigContext) -> Result<EvalConfigResult, Error> {
    let (harness_name, relative_specifier) = canonical_module_specifier(path)?;
    let spec_json = serde_json::to_string(&relative_specifier)
        .map_err(|e| Error::Output(format!("cannot encode specifier: {e}")))?;
    let ctx_json = serde_json::to_string(ctx)
        .map_err(|e| Error::Output(format!("cannot encode config context: {e}")))?;

    let harness = format!(
        r#"{CTX_PRELUDE}
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __rawCtx = {ctx_json};
const __ctx = __attachHelpers(Object.assign({{}}, __rawCtx), __rawCtx);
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

// Extract custom JS/TS artifact builder functions (`build: (ctx) => ...` or `build: {{ run(ctx) {{ ... }} }}`).
for (const key of ["artifacts", "artifact"]) {{
    if (Array.isArray(__clone[key])) {{
        __clone[key] = __clone[key].map((art, idx) => {{
            if (!art || typeof art !== "object") return art;
            const copy = Object.assign({{}}, art);
            const hookId = typeof copy.id === "string" && copy.id.length > 0 ? copy.id : String(idx);
            if (typeof copy.build === "function") {{
                copy.build = {{ tool: "script", scriptHook: hookId }};
            }} else if (copy.build && typeof copy.build === "object" && typeof copy.build.run === "function") {{
                const bcopy = Object.assign({{}}, copy.build);
                delete bcopy.run;
                bcopy.tool = bcopy.tool || "script";
                bcopy.scriptHook = hookId;
                copy.build = bcopy;
            }}
            return copy;
        }});
    }}
}}

// Extract custom JS/TS package functions (`run(ctx) {{ ... }}`).
for (const key of ["packages", "package"]) {{
    if (Array.isArray(__clone[key])) {{
        __clone[key] = __clone[key].map((pkg, idx) => {{
            if (!pkg || typeof pkg !== "object") return pkg;
            if (typeof pkg.run === "function") {{
                const pcopy = Object.assign({{}}, pkg);
                delete pcopy.run;
                pcopy.format = pcopy.format || "custom";
                pcopy.scriptHook = String(idx);
                return pcopy;
            }}
            return pkg;
        }});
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
        r#"{CTX_PRELUDE}
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __rawCtx = {ctx_json};
const __ctx = __attachHelpers(Object.assign({{}}, __rawCtx), __rawCtx);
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

/// Invokes a user-provided custom JS/TS artifact build function (`build: (ctx) => ...` or `build.run(ctx)`).
///
/// # Errors
/// Returns an error if `quickjs` is disabled, the build function is missing, or execution throws.
#[cfg(feature = "quickjs")]
pub fn run_artifact_builder(
    path: &Path,
    hook_id: &str,
    payload_json: &str,
    ctx: &ConfigContext,
) -> Result<(), Error> {
    let (harness_name, relative_specifier) = canonical_module_specifier(path)?;
    let spec_json = serde_json::to_string(&relative_specifier)
        .map_err(|e| Error::Output(format!("cannot encode specifier: {e}")))?;
    let ctx_json = serde_json::to_string(ctx)
        .map_err(|e| Error::Output(format!("cannot encode config context: {e}")))?;
    let hook_id_json = serde_json::to_string(hook_id)
        .map_err(|e| Error::Output(format!("cannot encode hook id: {e}")))?;
    let payload_str_json = serde_json::to_string(payload_json)
        .map_err(|e| Error::Output(format!("cannot encode build payload: {e}")))?;

    let harness = format!(
        r#"{CTX_PRELUDE}
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __rawCtx = {ctx_json};
const __ctx = __attachHelpers(Object.assign({{}}, __rawCtx), __rawCtx);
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
const __hookId = {hook_id_json};
const __list = Array.isArray(__raw.artifacts) ? __raw.artifacts : (Array.isArray(__raw.artifact) ? __raw.artifact : []);
let __fn = undefined;
for (let i = 0; i < __list.length; i++) {{
    const art = __list[i];
    if (!art || typeof art !== "object") continue;
    const candidateId = typeof art.id === "string" && art.id.length > 0 ? art.id : String(i);
    if (candidateId === __hookId) {{
        if (typeof art.build === "function") __fn = art.build;
        else if (art.build && typeof art.build.run === "function") __fn = art.build.run;
        break;
    }}
}}
if (typeof __fn !== "function") {{
    throw new TypeError("custom build function not found for artifact: " + __hookId);
}}
const __payload = JSON.parse({payload_str_json});
const __buildCtx = __attachHelpers(Object.assign({{}}, __rawCtx, __payload), __rawCtx);
await __fn(__buildCtx, __ctx);
__emit("\n{BEGIN_MARKER}\n{{\"ok\":true}}\n{END_MARKER}\n");
"#
    );

    let _ = run_harness(&harness_name, &harness, "custom artifact builder")?;
    Ok(())
}

/// Rejects custom JS/TS artifact builders when compiled without `quickjs`.
///
/// # Errors
/// Always returns [`Error::FeatureRequired`].
#[cfg(not(feature = "quickjs"))]
pub fn run_artifact_builder(
    _path: &Path,
    _hook_id: &str,
    _payload_json: &str,
    _ctx: &ConfigContext,
) -> Result<(), Error> {
    Err(Error::FeatureRequired)
}

/// Invokes a user-provided custom JS/TS packager function (`package.run(ctx)`).
///
/// # Errors
/// Returns an error if `quickjs` is disabled, the packager function is missing, or execution throws.
#[cfg(feature = "quickjs")]
pub fn run_custom_packager(
    path: &Path,
    hook_id: &str,
    payload_json: &str,
    ctx: &ConfigContext,
) -> Result<(), Error> {
    let (harness_name, relative_specifier) = canonical_module_specifier(path)?;
    let spec_json = serde_json::to_string(&relative_specifier)
        .map_err(|e| Error::Output(format!("cannot encode specifier: {e}")))?;
    let ctx_json = serde_json::to_string(ctx)
        .map_err(|e| Error::Output(format!("cannot encode config context: {e}")))?;
    let hook_id_json = serde_json::to_string(hook_id)
        .map_err(|e| Error::Output(format!("cannot encode hook id: {e}")))?;
    let payload_str_json = serde_json::to_string(payload_json)
        .map_err(|e| Error::Output(format!("cannot encode packager payload: {e}")))?;

    let harness = format!(
        r#"{CTX_PRELUDE}
const __emit = globalThis.console.log;
globalThis.console.log = (...args) => globalThis.console.error(...args);
const __rawCtx = {ctx_json};
const __ctx = __attachHelpers(Object.assign({{}}, __rawCtx), __rawCtx);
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
const __idx = Number({hook_id_json});
const __list = Array.isArray(__raw.packages) ? __raw.packages : (Array.isArray(__raw.package) ? __raw.package : []);
const __pkg = __list[__idx];
if (!__pkg || typeof __pkg.run !== "function") {{
    throw new TypeError("custom packager run() function not found at package index: " + __idx);
}}
const __payload = JSON.parse({payload_str_json});
const __pkgCtx = __attachHelpers(Object.assign({{}}, __rawCtx, __payload), __rawCtx);
await __pkg.run(__pkgCtx, __ctx);
__emit("\n{BEGIN_MARKER}\n{{\"ok\":true}}\n{END_MARKER}\n");
"#
    );

    let _ = run_harness(&harness_name, &harness, "custom packager")?;
    Ok(())
}

/// Rejects custom JS/TS packagers when compiled without `quickjs`.
///
/// # Errors
/// Always returns [`Error::FeatureRequired`].
#[cfg(not(feature = "quickjs"))]
pub fn run_custom_packager(
    _path: &Path,
    _hook_id: &str,
    _payload_json: &str,
    _ctx: &ConfigContext,
) -> Result<(), Error> {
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
    fn evaluates_define_config_factory_with_cwd_read_json_and_custom_build_pack() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"name":"from-file","version":"4.2.0"}"#,
        )
        .unwrap();
        let cfg = dir.path().join("vpack.ts");
        fs::write(
            &cfg,
            r#"
export default defineConfig((ctx) => {
    const pkg = ctx.readJson("package.json") as { name: string; version: string };
    return {
        project: { name: pkg.name, version: pkg.version },
        artifacts: [{
            id: "gen",
            path: "out/gen.bin",
            build: {
                run(bctx: { output: string; writeText: (p: string, s: string) => void; cwd: string }) {
                    bctx.writeText(bctx.output, "built-in:" + bctx.cwd);
                },
            },
        }],
        packages: [{
            format: "custom",
            artifacts: ["gen"],
            run(pctx: { dest: string; artifacts: string[]; readText: (p: string) => string; writeText: (p: string, s: string) => void }) {
                const body = pctx.readText(pctx.artifacts[0]);
                pctx.writeText(pctx.dest, "PACKED:" + body);
            },
        }],
    };
});
"#,
        )
        .unwrap();

        let ctx = ConfigContext {
            cwd: dir.path().display().to_string(),
            project_dir: dir.path().display().to_string(),
            config_path: cfg.display().to_string(),
            ..ConfigContext::default()
        };

        let result = eval_config_file(&cfg, &ctx).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result.config_json).unwrap();
        assert_eq!(parsed["project"]["name"], "from-file");
        assert_eq!(parsed["project"]["version"], "4.2.0");
        assert_eq!(parsed["artifacts"][0]["build"]["tool"], "script");
        assert_eq!(parsed["artifacts"][0]["build"]["scriptHook"], "gen");
        assert_eq!(parsed["packages"][0]["scriptHook"], "0");

        let built_out = dir.path().join("built.bin");
        let build_payload =
            serde_json::json!({ "output": built_out.display().to_string() }).to_string();
        run_artifact_builder(&cfg, "gen", &build_payload, &ctx).unwrap();
        let built_text = fs::read_to_string(&built_out).unwrap();
        assert!(built_text.starts_with("built-in:"));

        let pkg_out = dir.path().join("out.custom");
        let pkg_payload = serde_json::json!({
            "dest": pkg_out.display().to_string(),
            "artifacts": [built_out.display().to_string()],
        })
        .to_string();
        run_custom_packager(&cfg, "0", &pkg_payload, &ctx).unwrap();
        let packed = fs::read_to_string(&pkg_out).unwrap();
        assert!(packed.starts_with("PACKED:built-in:"));
    }
}
