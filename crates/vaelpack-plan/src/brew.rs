use crate::{BrewMetadata, Error, Plan, io, scoop};
use std::{fmt::Write as _, io::Write, path::Path};

fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.split('-').all(|part| {
            !part.is_empty()
                && part.as_bytes()[0].is_ascii_lowercase()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && value.bytes().all(|b| (32..=126).contains(&b))
}

pub(crate) fn validate_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if package.format != "brew" {
            if package.brew.is_some() {
                return Err("brew metadata requires brew format".into());
            }
            continue;
        }
        let m = package.brew.as_ref().ok_or("brew requires metadata")?;
        if !plan.artifacts.is_empty()
            || plan.targets != crate::host_targets()
            || plan.packages.len() != 1
            || !package.artifacts.is_empty()
            || package.target.is_some()
            || package.deb.is_some()
            || package.rpm.is_some()
            || package.pacman.is_some()
            || package.npm.is_some()
            || package.scoop.is_some()
            || package.winget.is_some()
        {
            return Err(
                "brew requires one formula package and no artifacts or matrix targets".into(),
            );
        }
        if !name(&plan.project.name) || !name(&m.bin) {
            return Err(
                "brew name and bin must be lowercase alphanumeric words separated by hyphens"
                    .into(),
            );
        }
        if plan.project.version.is_empty()
            || plan.project.version.len() > 100
            || !plan
                .project
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        {
            return Err("invalid brew version".into());
        }
        if !scoop::public_url(&m.homepage) {
            return Err("brew homepage must use HTTPS with a DNS-style public-name suffix, labels of at most 63 bytes, and an unescaped path; local-only names, IP literals, ports, credentials, queries, and fragments are unsupported".into());
        }
        if m.platforms.is_empty() {
            validate_brew_entry(&m.url, &m.sha256, &m.os, &m.arch)?;
        } else {
            let mut seen = std::collections::BTreeSet::new();
            for entry in &m.platforms {
                validate_brew_entry(&entry.url, &entry.sha256, &entry.os, &entry.arch)?;
                if !seen.insert((entry.os.as_str(), entry.arch.as_str())) {
                    return Err("duplicate brew platform entry".into());
                }
            }
        }
        if !text(&m.description) || !text(&m.license) {
            return Err("invalid brew description or license".into());
        }
    }
    Ok(())
}

fn validate_brew_entry(url: &str, sha256: &str, os: &str, arch: &str) -> Result<(), Error> {
    if !scoop::public_url(url) {
        return Err("brew url must use HTTPS with a DNS-style public-name suffix, labels of at most 63 bytes, and an unescaped path; local-only names, IP literals, ports, credentials, queries, and fragments are unsupported".into());
    }
    if !(url.ends_with(".tar.gz")
        || Path::new(url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")))
    {
        return Err("brew url must name a .tar.gz or ZIP archive".into());
    }
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid brew SHA256".into());
    }
    if !matches!(os, "macos" | "linux") || !matches!(arch, "x86_64" | "arm64") {
        return Err("invalid brew target".into());
    }
    Ok(())
}

// Ruby single-quoted literals interpolate nothing; only slash and quote escape.
fn ruby(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

#[allow(clippy::too_many_lines)]
pub(crate) fn write(output: &Path, plan: &Plan, package: &crate::Package) -> Result<(), Error> {
    let m: &BrewMetadata = package.brew.as_ref().ok_or("brew requires metadata")?;
    let mut class = String::new();
    for part in plan.project.name.split('-') {
        let mut chars = part.chars();
        class.push(chars.next().unwrap_or_default().to_ascii_uppercase());
        class.push_str(chars.as_str());
    }
    let mut temp = tempfile::NamedTempFile::new_in(output.parent().ok_or("invalid brew output")?)
        .map_err(|e| io("cannot create brew formula", output, e))?;
    if m.kind.as_deref() == Some("cask") {
        let app_line = m
            .app
            .as_deref()
            .map_or_default(|a| format!("  app {}\n", ruby(a)));
        let bin_line = if m.app.is_none() {
            format!("  binary {}\n", ruby(&m.bin))
        } else {
            String::new()
        };
        let caveats = m
            .caveats
            .as_deref()
            .map_or_default(|c| format!("\n  caveats <<~EOS\n    {c}\n  EOS\n"));
        writeln!(
            temp,
            "cask {} do\n  version {}\n  sha256 {}\n\n  url {}\n  name {}\n  desc {}\n  homepage {}\n\n{app_line}{bin_line}{caveats}end",
            ruby(&plan.project.name),
            ruby(&plan.project.version),
            ruby(&m.sha256),
            ruby(&m.url),
            ruby(&plan.project.name),
            ruby(&m.description),
            ruby(&m.homepage),
        )
        .map_err(|e| io("cannot write brew cask", output, e))?;
    } else if !m.platforms.is_empty() {
        let caveats = m.caveats.as_deref().map_or_default(|c| {
            format!("\n  def caveats\n    <<~EOS\n      {c}\n    EOS\n  end\n")
        });
        let test_block = m
            .test
            .as_deref()
            .map_or_default(|t| format!("\n  test do\n    {t}\n  end\n"));
        let mut platform_blocks = String::new();
        for os_name in ["macos", "linux"] {
            let matching: Vec<_> = m.platforms.iter().filter(|p| p.os == os_name).collect();
            if matching.is_empty() {
                continue;
            }
            let _ = writeln!(platform_blocks, "\n  on_{os_name} do");
            for entry in matching {
                let arch_block = if entry.arch == "arm64" {
                    "on_arm"
                } else {
                    "on_intel"
                };
                let _ = writeln!(
                    platform_blocks,
                    "    {arch_block} do\n      url {}\n      sha256 {}\n    end",
                    ruby(&entry.url),
                    ruby(&entry.sha256)
                );
            }
            platform_blocks.push_str("  end\n");
        }
        writeln!(
            temp,
            "class {class} < Formula\n  desc {}\n  homepage {}\n  version {}\n  license {}\n{platform_blocks}\n  def install\n    bin.install {}\n  end{caveats}{test_block}\nend",
            ruby(&m.description),
            ruby(&m.homepage),
            ruby(&plan.project.version),
            ruby(&m.license),
            ruby(&m.bin)
        )
        .map_err(|e| io("cannot write multi-platform brew formula", output, e))?;
    } else {
        let os = if m.os == "macos" { "macos" } else { "linux" };
        let caveats = m.caveats.as_deref().map_or_default(|c| {
            format!("\n  def caveats\n    <<~EOS\n      {c}\n    EOS\n  end\n")
        });
        let test_block = m
            .test
            .as_deref()
            .map_or_default(|t| format!("\n  test do\n    {t}\n  end\n"));
        writeln!(
            temp,
            "class {class} < Formula\n  desc {}\n  homepage {}\n  url {}\n  sha256 {}\n  version {}\n  license {}\n\n  depends_on :{os}\n  depends_on arch: :{}\n\n  def install\n    bin.install {}\n  end{caveats}{test_block}\nend",
            ruby(&m.description),
            ruby(&m.homepage),
            ruby(&m.url),
            ruby(&m.sha256),
            ruby(&plan.project.version),
            ruby(&m.license),
            m.arch,
            ruby(&m.bin)
        )
        .map_err(|e| io("cannot write brew formula", output, e))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))
            .map_err(|e| io("cannot set brew formula permissions", output, e))?;
    }
    temp.persist(output)
        .map_err(|e| io("cannot replace brew formula", output, e.error))?;
    Ok(())
}
