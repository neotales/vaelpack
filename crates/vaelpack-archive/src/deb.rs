use crate::{Error, invalid, io};
use std::{
    collections::HashSet,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

/// Required Debian package metadata. Artifacts are installed as executables in `/usr/bin`.
pub struct Metadata<'a> {
    /// Debian package name.
    pub name: &'a str,
    /// Debian package version.
    pub version: &'a str,
    /// Debian architecture, such as `amd64`.
    pub architecture: &'a str,
    /// Package maintainer, a single line.
    pub maintainer: &'a str,
    /// Short, single-line package description.
    pub description: &'a str,
}

fn field(value: &str) -> bool {
    !value.trim().is_empty() && value.bytes().all(|b| (32..=126).contains(&b))
}

/// Validates Debian metadata and artifact names without writing files.
///
/// # Errors
/// Returns an error for invalid metadata, empty artifacts, or conflicting filenames.
pub fn validate(metadata: &Metadata<'_>, artifacts: &[PathBuf]) -> Result<(), Error> {
    let name = metadata.name.as_bytes();
    if name.len() < 2
        || !name[0].is_ascii_lowercase() && !name[0].is_ascii_digit()
        || !name
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(c))
    {
        return Err(invalid("deb", "invalid package name"));
    }
    let (epoch, version) = metadata
        .version
        .split_once(':')
        .map_or((None, metadata.version), |(epoch, rest)| {
            (Some(epoch), rest)
        });
    let (upstream, revision) = version
        .rsplit_once('-')
        .map_or((version, None), |(upstream, revision)| {
            (upstream, Some(revision))
        });
    if epoch.is_some_and(|e| e.is_empty() || !e.bytes().all(|c| c.is_ascii_digit()))
        || !upstream.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || !upstream
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+~-".contains(&c))
        || revision.is_some_and(|r| {
            r.is_empty()
                || !r
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".+~".contains(&c))
        })
    {
        return Err(invalid("deb", "invalid package version"));
    }
    // This deliberately supported subset is fail-closed; architecture-independent
    // packages are not appropriate for executable artifacts.
    if ![
        "amd64", "arm64", "armel", "armhf", "i386", "ppc64el", "riscv64", "s390x",
    ]
    .contains(&metadata.architecture)
    {
        return Err(invalid("deb", "unsupported Debian architecture"));
    }
    if !field(metadata.maintainer) || !field(metadata.description) {
        return Err(invalid("deb", "invalid maintainer or description"));
    }
    if artifacts.is_empty() {
        return Err(invalid("deb", "package requires artifacts"));
    }
    let mut names = HashSet::new();
    for path in artifacts {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid("deb", "invalid artifact filename"))?;
        if filename.is_empty()
            || !filename
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
            || !names.insert(filename)
        {
            return Err(invalid("deb", "invalid or duplicate artifact filename"));
        }
    }
    Ok(())
}

fn tar_gz(entries: &[(&Path, &str, u32)]) -> Result<Vec<u8>, Error> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(encoder);
    for (source, destination, mode) in entries {
        let mut input = File::open(source).map_err(|e| io("cannot read artifact", source, e))?;
        let size = input
            .metadata()
            .map_err(|e| io("cannot inspect artifact", source, e))?;
        if !size.is_file() {
            return Err(invalid("deb", "artifact is not a file"));
        }
        let mut header = tar::Header::new_gnu();
        header.set_size(size.len());
        header.set_mode(*mode);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_cksum();
        tar.append_data(&mut header, destination, &mut input)
            .map_err(|e| io("cannot add artifact", source, e))?;
    }
    tar.into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .map_err(|e| io("cannot finish package", Path::new("package"), e))
}

fn member(output: &mut File, name: &str, bytes: &[u8], path: &Path) -> Result<(), Error> {
    let header = format!(
        "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
        0,
        0,
        0,
        "100644",
        bytes.len()
    );
    if header.len() != 60 {
        return Err(invalid("deb", "package member too large"));
    }
    output
        .write_all(header.as_bytes())
        .and_then(|()| output.write_all(bytes))
        .and_then(|()| {
            if bytes.len() % 2 == 1 {
                output.write_all(b"\n")
            } else {
                Ok(())
            }
        })
        .map_err(|e| io("cannot write package", path, e))
}

/// Writes a Debian binary package containing the supplied executable artifacts.
///
/// The caller must ensure each artifact targets the declared architecture. An existing
/// output is replaced only after the complete package is written to a temporary file
/// in the destination directory. On failure the previous output is preserved; temporary
/// files are removed best-effort. Concurrent modification of paths is not supported.
/// Input/output aliases and output symlinks are rejected.
/// On Unix, the completed package is published with mode 0644.
///
/// # Errors
/// Returns an error for invalid metadata, artifacts, aliases, or file operations.
pub fn write(output: &Path, metadata: &Metadata<'_>, artifacts: &[PathBuf]) -> Result<(), Error> {
    validate(metadata, artifacts)?;
    match std::fs::symlink_metadata(output) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(invalid("deb", "output is a symlink"));
        }
        Ok(_) => {
            for artifact in artifacts {
                if same_file::is_same_file(output, artifact)
                    .map_err(|e| io("cannot compare package input", artifact, e))?
                {
                    return Err(invalid("deb", "package output aliases artifact"));
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io("cannot inspect package output", output, error)),
    }
    let control = format!(
        "Package: {}\nVersion: {}\nArchitecture: {}\nMaintainer: {}\nDescription: {}\n",
        metadata.name,
        metadata.version,
        metadata.architecture,
        metadata.maintainer,
        metadata.description
    );
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_size(control.len() as u64);
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    tar.append_data(&mut header, "./control", control.as_bytes())
        .map_err(|e| io("cannot write control", output, e))?;
    let control = tar
        .into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .map_err(|e| io("cannot finish control", output, e))?;
    let destinations: Vec<String> = artifacts
        .iter()
        .map(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| format!("./usr/bin/{n}"))
                .ok_or_else(|| invalid("deb", "invalid artifact filename"))
        })
        .collect::<Result<_, _>>()?;
    let entries: Vec<_> = artifacts
        .iter()
        .zip(&destinations)
        .map(|(p, d)| (p.as_path(), d.as_str(), 0o755))
        .collect();
    let data = tar_gz(&entries)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| io("cannot create package", output, e))?;
    let file = temporary.as_file_mut();
    file.write_all(b"!<arch>\n")
        .map_err(|e| io("cannot write package", output, e))?;
    member(file, "debian-binary", b"2.0\n", output)?;
    member(file, "control.tar.gz", &control, output)?;
    member(file, "data.tar.gz", &data, output)?;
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
