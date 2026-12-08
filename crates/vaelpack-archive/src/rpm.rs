use crate::{Error, invalid, io};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// Required RPM metadata for executable artifacts.
pub struct Metadata<'a> {
    /// Package name.
    pub name: &'a str,
    /// Upstream version, without release or epoch.
    pub version: &'a str,
    /// Explicit target architecture.
    pub architecture: &'a str,
    /// RPM release.
    pub release: &'a str,
    /// Package license.
    pub license: &'a str,
    /// Single-line summary.
    pub summary: &'a str,
    /// Runtime requirements, e.g. `glibc >= 2:2.34-1` or `libc.so.6()(64bit)`.
    ///
    /// Each string is at most 512 ASCII bytes, contains no control characters,
    /// and consists of one capability token or three space-separated tokens:
    /// capability, operator (`=`, `<`, `<=`, `>`, `>=`), and EVR.
    /// Leading, trailing, and repeated spaces are accepted.
    /// A capability starts with an ASCII letter, digit, or `/`; subsequent
    /// characters are ASCII letters, digits, `.`, `_`, `+`, `-`, `/`, or
    /// balanced parentheses. `rpmlib(` prefixes and `/`-separated `.` or
    /// `..` components are rejected.
    /// EVR is `[epoch:]version[-release]`: epoch is nonempty ASCII digits;
    /// version and optional release are nonempty ASCII letters, digits, `.`,
    /// `_`, `+`, `~`, or `^`. Rich dependency expressions are unsupported.
    pub requires: &'a [String],
}

fn requirement(value: &str) -> Result<::rpm::Dependency, &'static str> {
    if value.len() > 512 {
        return Err("exceeds 512 bytes");
    }
    if !value.is_ascii() || value.bytes().any(|c| c.is_ascii_control()) {
        return Err("contains non-ASCII or control characters");
    }
    let parts: Vec<_> = value.split_ascii_whitespace().collect();
    let Some(name) = parts.first().copied() else {
        return Err("missing capability");
    };
    let mut depth = 0_u32;
    if !name
        .as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'/')
        || name.starts_with("rpmlib(")
        || !name.bytes().all(|c| match c {
            b'(' => {
                depth += 1;
                true
            }
            b')' if depth > 0 => {
                depth -= 1;
                true
            }
            _ => c.is_ascii_alphanumeric() || b"._+-/".contains(&c),
        })
        || depth != 0
        || name.split('/').any(|part| part == "." || part == "..")
    {
        return Err("invalid capability");
    }
    if parts.len() == 1 {
        return Ok(::rpm::Dependency::any(name));
    }
    let [_, operator, evr] = parts.as_slice() else {
        return Err("expected a capability or capability, operator, and EVR");
    };
    if !["=", "<", "<=", ">", ">="].contains(operator) {
        return Err("unsupported comparison operator");
    }
    let (epoch, version_release) = evr
        .split_once(':')
        .map_or((None, *evr), |(epoch, rest)| (Some(epoch), rest));
    let (version, release) = version_release
        .split_once('-')
        .map_or((version_release, None), |(version, release)| {
            (version, Some(release))
        });
    let valid_part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._+~^".contains(&c))
    };
    if epoch.is_some_and(|e| e.is_empty() || !e.bytes().all(|c| c.is_ascii_digit()))
        || !valid_part(version)
        || release.is_some_and(|r| !valid_part(r))
    {
        return Err("invalid epoch, version, or release");
    }
    match *operator {
        "=" => Ok(::rpm::Dependency::eq(name, *evr)),
        "<" => Ok(::rpm::Dependency::less(name, *evr)),
        "<=" => Ok(::rpm::Dependency::less_eq(name, *evr)),
        ">" => Ok(::rpm::Dependency::greater(name, *evr)),
        ">=" => Ok(::rpm::Dependency::greater_eq(name, *evr)),
        _ => Err("unsupported comparison operator"),
    }
}

fn indexed_requirement(index: usize, value: &str) -> Result<::rpm::Dependency, Error> {
    requirement(value).map_err(|reason| Error::RpmRequirement {
        index: index + 1,
        reason,
    })
}

/// Validate metadata and installation names before writing.
///
/// # Errors
/// Returns an error when inputs are outside the supported subset.
pub fn validate(metadata: &Metadata<'_>, artifacts: &[PathBuf]) -> Result<(), Error> {
    let token = |s: &str, extra: &[u8]| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
    };
    let field = |s: &str| !s.trim().is_empty() && s.bytes().all(|c| (32..=126).contains(&c));
    if !token(metadata.name, b"._+-") || !metadata.name.as_bytes()[0].is_ascii_alphanumeric() {
        return Err(invalid("rpm", "invalid package name"));
    }
    if !token(metadata.version, b"._+~") || !token(metadata.release, b"._+~") {
        return Err(invalid("rpm", "invalid version or release"));
    }
    if !["x86_64", "aarch64", "i686", "ppc64le", "s390x", "riscv64"]
        .contains(&metadata.architecture)
    {
        return Err(invalid("rpm", "unsupported architecture"));
    }
    if !field(metadata.license) || !field(metadata.summary) {
        return Err(invalid("rpm", "invalid license or summary"));
    }
    for (index, dependency) in metadata.requires.iter().enumerate() {
        indexed_requirement(index, dependency)?;
    }
    if artifacts.is_empty() {
        return Err(invalid("rpm", "package requires artifacts"));
    }
    let mut names = HashSet::new();
    for path in artifacts {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid("rpm", "invalid artifact filename"))?;
        if !token(filename, b"._+-")
            || filename == "."
            || filename == ".."
            || !names.insert(filename)
        {
            return Err(invalid("rpm", "invalid or duplicate artifact filename"));
        }
    }
    Ok(())
}

/// Write an RPM atomically, rejecting output symlinks and input aliases.
/// The caller is responsible for asserting artifact architecture.
/// Concurrent filesystem mutation is unsupported.
///
/// # Errors
/// Returns an error for invalid metadata, aliases, or package and filesystem failures.
pub fn write(output: &Path, metadata: &Metadata<'_>, artifacts: &[PathBuf]) -> Result<(), Error> {
    validate(metadata, artifacts)?;
    match std::fs::symlink_metadata(output) {
        Ok(m) if m.file_type().is_symlink() => return Err(invalid("rpm", "output is a symlink")),
        Ok(_) => {
            for path in artifacts {
                if same_file::is_same_file(output, path)
                    .map_err(|e| io("cannot compare package input", path, e))?
                {
                    return Err(invalid("rpm", "package output aliases artifact"));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("cannot inspect package output", output, e)),
    }
    let config = ::rpm::BuildConfig::v4().compression(::rpm::CompressionType::Gzip);
    let mut builder = ::rpm::PackageBuilder::new(
        metadata.name,
        metadata.version,
        metadata.license,
        metadata.architecture,
        metadata.summary,
    );
    builder
        .release(metadata.release)
        .description(metadata.summary)
        .using_config(config);
    for (index, dependency) in metadata.requires.iter().enumerate() {
        builder.requires(indexed_requirement(index, dependency)?);
    }
    for path in artifacts {
        let file = std::fs::metadata(path).map_err(|e| io("cannot inspect artifact", path, e))?;
        if !file.is_file() {
            return Err(invalid("rpm", "artifact is not a file"));
        }
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid("rpm", "invalid artifact filename"))?;
        builder
            .with_file(
                path,
                ::rpm::FileOptions::new(format!("/usr/bin/{filename}"))
                    .mode(::rpm::FileMode::regular(0o755))
                    .user("root")
                    .group("root"),
            )
            .map_err(|_| invalid("rpm", "cannot add artifact"))?;
    }
    let package = builder
        .build()
        .map_err(|_| invalid("rpm", "cannot build package"))?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| io("cannot create package", output, e))?;
    package
        .write(temporary.as_file_mut())
        .map_err(|_| invalid("rpm", "cannot write package"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))
            .map_err(|e| io("cannot set package permissions", output, e))?;
    }
    temporary
        .persist(output)
        .map_err(|e| io("cannot save package", output, e.error))?;
    Ok(())
}
