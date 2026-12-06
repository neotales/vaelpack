//! Ruby builder supporting Matz's Spinel AOT compiler (`spinel`), standalone Ruby wrappers, and Gems.

use crate::{Builder, Error, Target};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

/// Configuration for the `ruby` builder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RubyBuilder {
    /// Backend mode: `"spinel"` (default, Matz's Ruby AOT compiler), `"wrapper"`, or `"gem"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Optional explicit executable path (`spinel` or `gem`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    /// Optional RBS signature directory passed to Spinel via `--rbs <dir>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rbs_dir: Option<String>,
    /// Spinel integer overflow policy: `"raise"`, `"wrap"`, or `"promote"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub int_overflow: Option<String>,
    /// Explicit Spinel target triple (e.g. `"wasm32-wasi"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// Returns the normalized Ruby build mode (`"spinel"`, `"wrapper"`, or `"gem"`).
///
/// # Errors
/// Returns an error for unknown Ruby builder modes.
pub fn mode(builder: &Builder) -> Result<&str, Error> {
    let selected = builder
        .ruby
        .as_ref()
        .and_then(|r| r.mode.as_deref())
        .unwrap_or("spinel");
    match selected {
        "spinel" | "wrapper" | "gem" => Ok(selected),
        other => Err(format!(
            "unsupported ruby builder mode {other}; expected spinel, wrapper, or gem"
        )
        .into()),
    }
}

/// Validates Ruby builder settings before invoking any tool.
///
/// # Errors
/// Returns an error when required fields or enum options are invalid.
pub fn validate(builder: &Builder) -> Result<(), Error> {
    let _ = mode(builder)?;
    if let Some(ruby) = &builder.ruby
        && let Some(overflow) = &ruby.int_overflow
        && !matches!(overflow.as_str(), "raise" | "wrap" | "promote")
    {
        return Err(format!(
            "unsupported ruby.int_overflow {overflow}; expected raise, wrap, or promote"
        )
        .into());
    }
    Ok(())
}

/// Builds literal argv for Spinel AOT or `RubyGem` builds.
///
/// # Errors
/// Returns an error if `entry` is missing, mode is `"wrapper"` (which runs in-process),
/// or Spinel options are invalid.
pub fn builder_argv(
    builder: &Builder,
    out: &str,
    target: Option<&Target>,
) -> Result<Vec<String>, Error> {
    validate(builder)?;
    let entry = builder
        .entry
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or("builder requires entry")?;
    let ruby = builder.ruby.as_ref();
    match mode(builder)? {
        "spinel" => {
            let exec = ruby
                .and_then(|r| r.executable.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or("spinel");
            let mut argv = vec![
                exec.to_owned(),
                entry.to_owned(),
                "-o".into(),
                out.to_owned(),
            ];
            if let Some(rbs) = ruby.and_then(|r| r.rbs_dir.as_deref())
                && !rbs.is_empty()
            {
                argv.extend(["--rbs".into(), rbs.to_owned()]);
            }
            if let Some(overflow) = ruby.and_then(|r| r.int_overflow.as_deref()) {
                argv.push(format!("--int-overflow={overflow}"));
            }
            let explicit_target = ruby
                .and_then(|r| r.target.as_deref())
                .or(builder.target.as_deref());
            if let Some(triple) = explicit_target {
                argv.push(format!("--target={triple}"));
            } else if let Some(t) = target
                && (t.os == "wasi" || t.arch == "wasm32")
            {
                argv.push("--target=wasm32-wasi".into());
            }
            Ok(argv)
        }
        "gem" => {
            let exec = ruby
                .and_then(|r| r.executable.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or("gem");
            Ok(vec![
                exec.to_owned(),
                "build".into(),
                entry.to_owned(),
                "--output".into(),
                out.to_owned(),
            ])
        }
        "wrapper" => Err("ruby wrapper mode writes directly without external argv".into()),
        _ => unreachable!(),
    }
}

/// Writes a self-contained executable Ruby script from `entry` into `output`.
///
/// # Errors
/// Returns an error if `entry` cannot be read or `output` cannot be written.
pub fn write_wrapper(builder: &Builder, output: &Path) -> Result<(), Error> {
    let entry = builder
        .entry
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or("ruby wrapper builder requires entry")?;
    let src = fs::read_to_string(entry)
        .map_err(|e| Error::Invalid(format!("cannot read ruby entry {entry}: {e}")))?;
    let body = if src.starts_with("#!") {
        src
    } else {
        format!("#!/usr/bin/env ruby\n# frozen_string_literal: true\n\n{src}")
    };
    fs::write(output, body)
        .map_err(|e| Error::Invalid(format!("cannot write ruby wrapper: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(output, fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinel_argv_includes_rbs_overflow_and_target() {
        let builder: Builder = serde_json::from_str(
            r#"{
                "tool": "ruby",
                "entry": "src/cli.rb",
                "ruby": {
                    "mode": "spinel",
                    "rbs_dir": "sig",
                    "int_overflow": "promote",
                    "target": "wasm32-wasi"
                }
            }"#,
        )
        .unwrap();
        let argv = builder_argv(&builder, "dist/cli", None).unwrap();
        assert_eq!(
            argv,
            [
                "spinel",
                "src/cli.rb",
                "-o",
                "dist/cli",
                "--rbs",
                "sig",
                "--int-overflow=promote",
                "--target=wasm32-wasi"
            ]
        );
    }

    #[test]
    fn rejects_invalid_ruby_mode_and_overflow() {
        let bad_mode: Builder =
            serde_json::from_str(r#"{"tool":"ruby","entry":"app.rb","ruby":{"mode":"bogus"}}"#)
                .unwrap();
        assert!(validate(&bad_mode).is_err());

        let bad_overflow: Builder = serde_json::from_str(
            r#"{"tool":"ruby","entry":"app.rb","ruby":{"int_overflow":"ignore"}}"#,
        )
        .unwrap();
        assert!(validate(&bad_overflow).is_err());
    }
}
