//! Archive and offline installer generation.
/// Debian binary package generation.
pub mod deb;
/// RPM binary package generation.
pub mod rpm;
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

/// Archive generation failures, including the original underlying error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An unsupported archive format was requested.
    #[error("format {format} is not implemented")]
    UnsupportedFormat {
        /// Requested format.
        format: String,
    },
    /// An invalid input was supplied.
    #[error("{message} for {format}")]
    InvalidRequest {
        /// Request format.
        format: String,
        /// Explanation.
        message: &'static str,
    },
    /// An RPM runtime requirement is malformed.
    #[error("invalid runtime requirement {index} for rpm: {reason}")]
    RpmRequirement {
        /// One-based position in the configured requirements list.
        index: usize,
        /// Safe explanation that does not contain the supplied requirement.
        reason: &'static str,
    },
    /// A filesystem operation failed.
    #[error("{operation}: {name}")]
    Io {
        /// Operation attempted.
        operation: &'static str,
        /// Safe filename for display.
        name: String,
        /// Full path for programmatic inspection.
        path: PathBuf,
        /// Original error.
        #[source]
        source: std::io::Error,
    },
    /// The zip encoder failed.
    #[error("zip encoding failed: {name}")]
    Zip {
        /// Safe filename for display.
        name: String,
        /// Full path for programmatic inspection.
        path: PathBuf,
        /// Original error.
        #[source]
        source: zip::result::ZipError,
    },
}
fn name(path: &Path) -> String {
    path.file_name().map_or_else(
        || "<directory>".into(),
        |v| v.to_string_lossy().into_owned(),
    )
}
fn io(operation: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        operation,
        name: name(path),
        path: path.to_owned(),
        source,
    }
}
fn invalid(format: &str, message: &'static str) -> Error {
    Error::InvalidRequest {
        format: format.into(),
        message,
    }
}

/// Options controlling archive layout and extra bundled files.
#[derive(Debug, Clone, Default)]
pub struct ArchiveOptions {
    /// Optional top-level directory prefix inside the archive (e.g. `myapp-1.0.0`).
    pub wrap_in_directory: Option<String>,
    /// Extra files bundled into the archive as `(source_path, archive_relative_dest)`.
    pub extra_files: Vec<(PathBuf, String)>,
}

fn archive_entry_name(prefix: Option<&str>, rel: &str) -> String {
    match prefix {
        Some(dir) if !dir.is_empty() => format!("{}/{rel}", dir.trim_end_matches('/')),
        _ => rel.to_owned(),
    }
}

fn write_tar<W: Write>(
    writer: W,
    format: &str,
    output: &Path,
    artifacts: &[PathBuf],
    opts: &ArchiveOptions,
) -> Result<W, Error> {
    let mut archive = tar::Builder::new(writer);
    for path in artifacts {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid(format, "missing artifact filename"))?;
        let entry = archive_entry_name(opts.wrap_in_directory.as_deref(), filename);
        archive
            .append_path_with_name(path, &entry)
            .map_err(|e| io("cannot add artifact", path, e))?;
    }
    for (src, dst) in &opts.extra_files {
        let entry = archive_entry_name(opts.wrap_in_directory.as_deref(), dst);
        archive
            .append_path_with_name(src, &entry)
            .map_err(|e| io("cannot add extra file", src, e))?;
    }
    archive
        .into_inner()
        .map_err(|e| io("cannot finish archive", output, e))
}

fn write_zip(
    format: &str,
    output: &Path,
    artifacts: &[PathBuf],
    opts: &ArchiveOptions,
) -> Result<(), Error> {
    let file = File::create(output).map_err(|e| io("cannot create archive", output, e))?;
    let mut archive = zip::ZipWriter::new(file);
    for path in artifacts {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid(format, "invalid artifact filename"))?;
        let entry = archive_entry_name(opts.wrap_in_directory.as_deref(), filename);
        archive
            .start_file(
                entry,
                zip::write::SimpleFileOptions::default().unix_permissions(0o755),
            )
            .map_err(|source| Error::Zip {
                name: name(output),
                path: output.to_owned(),
                source,
            })?;
        let mut input = File::open(path).map_err(|e| io("cannot read artifact", path, e))?;
        std::io::copy(&mut input, &mut archive)
            .map_err(|e| io("cannot write artifact", path, e))?;
    }
    for (src, dst) in &opts.extra_files {
        let entry = archive_entry_name(opts.wrap_in_directory.as_deref(), dst);
        archive
            .start_file(
                entry,
                zip::write::SimpleFileOptions::default().unix_permissions(0o644),
            )
            .map_err(|source| Error::Zip {
                name: name(output),
                path: output.to_owned(),
                source,
            })?;
        let mut input = File::open(src).map_err(|e| io("cannot read extra file", src, e))?;
        std::io::copy(&mut input, &mut archive)
            .map_err(|e| io("cannot write extra file", src, e))?;
    }
    archive.finish().map_err(|source| Error::Zip {
        name: name(output),
        path: output.to_owned(),
        source,
    })?;
    Ok(())
}

/// Writes an archive or local installer for the supplied artifact files.
///
/// For tar and ZIP archives, a symlink to a regular artifact is followed and
/// the target's contents are stored under the symlink's filename; the symlink
/// itself is not stored. The caller is responsible for validating inputs and
/// preventing output paths from aliasing artifacts before calling this function.
///
/// # Errors
/// Returns an error when the format is unsupported or a file operation fails.
pub fn write(format: &str, output: &Path, artifacts: &[PathBuf]) -> Result<(), Error> {
    write_with_options(format, output, artifacts, &ArchiveOptions::default())
}

/// Writes an archive, raw binary, or local installer with optional [`ArchiveOptions`].
///
/// # Errors
/// Returns an error when the format is unsupported or a file operation fails.
pub fn write_with_options(
    format: &str,
    output: &Path,
    artifacts: &[PathBuf],
    opts: &ArchiveOptions,
) -> Result<(), Error> {
    match format {
        "binary" => {
            if artifacts.len() != 1 {
                return Err(invalid(
                    format,
                    "binary format requires exactly one artifact",
                ));
            }
            std::fs::copy(&artifacts[0], output)
                .map_err(|e| io("cannot copy binary artifact", output, e))?;
        }
        "tar" | "tar.gz" | "tar.xz" | "tar.zst" => {
            let file = File::create(output).map_err(|e| io("cannot create archive", output, e))?;
            match format {
                "tar" => {
                    write_tar(file, format, output, artifacts, opts)?;
                }
                "tar.gz" => {
                    let encoder =
                        flate2::write::GzEncoder::new(file, flate2::Compression::default());
                    write_tar(encoder, format, output, artifacts, opts)?
                        .finish()
                        .map_err(|e| io("cannot finish archive", output, e))?;
                }
                "tar.xz" => {
                    let encoder = xz2::write::XzEncoder::new(file, 6);
                    write_tar(encoder, format, output, artifacts, opts)?
                        .finish()
                        .map_err(|e| io("cannot finish archive", output, e))?;
                }
                "tar.zst" => {
                    let encoder = zstd::stream::write::Encoder::new(file, 0)
                        .map_err(|e| io("cannot create archive", output, e))?;
                    write_tar(encoder, format, output, artifacts, opts)?
                        .finish()
                        .map_err(|e| io("cannot finish archive", output, e))?;
                }
                _ => unreachable!(),
            }
        }
        "zip" => write_zip(format, output, artifacts, opts)?,
        "install.sh" | "install.ps1" => {
            if artifacts.len() != 1 {
                return Err(invalid(format, "installer requires exactly one artifact"));
            }
            let path = &artifacts[0];
            let filename = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| invalid(format, "invalid artifact filename"))?;
            if !filename
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            {
                return Err(invalid(format, "unsafe artifact filename"));
            }
            let text = if format == "install.sh" {
                format!(
                    "#!/usr/bin/env bash\nset -eu\n[ \"$#\" -eq 1 ] || {{ echo 'usage: install.sh PREFIX' >&2; exit 1; }}\ncase \"$0\" in\n  */*) script_dir=${{0%/*}}; [ -n \"$script_dir\" ] || script_dir=/ ;;\n  *) script_dir=. ;;\nesac\nmkdir -p -- \"$1/bin\"\ninstall -m 755 -- \"$script_dir/{filename}\" \"$1/bin/{filename}\"\n"
                )
            } else {
                format!(
                    "param([Parameter(Mandatory=$true)][string]$Prefix)\n$ErrorActionPreference = 'Stop'\nNew-Item -ItemType Directory -Force -Path (Join-Path $Prefix 'bin') | Out-Null\nCopy-Item -LiteralPath (Join-Path $PSScriptRoot '{filename}') -Destination (Join-Path $Prefix 'bin/{filename}') -Force\n"
                )
            };
            File::create(output)
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(|e| io("cannot write installer", output, e))?;
        }
        _ => {
            return Err(Error::UnsupportedFormat {
                format: format.into(),
            });
        }
    }
    Ok(())
}
