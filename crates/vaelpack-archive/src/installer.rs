//! Shared standalone installer templates used by the archive and release writers.

/// Derives an ASCII environment variable namespace from a project or binary name.
#[must_use]
pub fn env_prefix(name: &str) -> String {
    let mut prefix: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if prefix.is_empty() || prefix.starts_with(|c: char| c.is_ascii_digit()) {
        prefix.insert(0, '_');
    }
    prefix
}

/// Renders a Bash installer with shell-quoted settings and a standalone script body.
#[must_use]
pub fn bash(settings: &[(&str, &str)], body: &str) -> String {
    use std::fmt::Write as _;
    let mut script = "#!/usr/bin/env bash\nset -eu\n".to_owned();
    for (key, value) in settings {
        let _ = writeln!(script, "{key}='{}'", value.replace('\'', "'\\''"));
    }
    script.push_str(include_str!("installer/common.sh"));
    script.push_str(body);
    script
}

/// Renders a PowerShell installer with literal settings and optional extra parameters.
#[must_use]
pub fn powershell(settings: &[(&str, &str)], extra_parameters: &str, body: &str) -> String {
    use std::fmt::Write as _;
    let mut script = format!(
        "#!/usr/bin/env pwsh\n#Requires -Version 5.1\nparam(\n{}{extra_parameters}\n)\n",
        include_str!("installer/parameters.ps1").trim_end()
    );
    script.push_str("$ErrorActionPreference = 'Stop'\n");
    for (key, value) in settings {
        let mut literal = String::new();
        for c in value.chars() {
            literal.push(c);
            // PowerShell also accepts typographic single quotes as delimiters.
            if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                literal.push(c);
            }
        }
        let _ = writeln!(script, "${key} = '{literal}'");
    }
    script.push_str(include_str!("installer/common.ps1"));
    script.push_str(body);
    script
}

pub(crate) fn local(format: &str, filename: &str, project: Option<&str>) -> String {
    let prefix =
        env_prefix(project.unwrap_or_else(|| filename.strip_suffix(".exe").unwrap_or(filename)));
    if format == "install.sh" {
        bash(
            &[("app", &prefix), ("payload", filename)],
            include_str!("installer/local.sh"),
        )
    } else {
        powershell(
            &[("App", &prefix), ("Payload", filename)],
            "",
            include_str!("installer/local.ps1"),
        )
    }
}
