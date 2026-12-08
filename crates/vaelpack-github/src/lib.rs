//! Offline planning for GitHub releases and multi-forge HTTPS release publishing.
/// Multi-forge (`GitHub`, `GitLab`, `Gitea`, `Forgejo`) release client and planner.
pub mod forge;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

/// Explicit inputs for an offline plan.
///
/// Linux pins the final component with `O_PATH | O_NOFOLLOW` and checks its
/// type before reopening it for reading through procfs. Parent symlinks are
/// followed; the path parents and process mount namespace, including procfs,
/// must be trusted. Procfs must be mounted and accessible. Other platforms fail
/// closed. Concurrent file mutation may produce a mixed hash; this is not an
/// immutable upload snapshot.
pub struct Inputs {
    /// GitHub owner.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Existing release tag (not checked offline).
    pub tag: String,
    /// Explicit asset paths.
    pub assets: Vec<PathBuf>,
}

/// An offline plan, not confirmation that a tag or release exists.
#[derive(Serialize)]
pub struct Plan {
    /// Always `offline-dry-run`.
    pub mode: &'static str,
    /// GitHub owner.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Unverified tag.
    pub tag: String,
    /// Hashes of selected inputs.
    pub assets: Vec<Asset>,
}

/// An asset as read during planning.
#[derive(Serialize)]
pub struct Asset {
    /// Final path component.
    pub name: String,
    /// Number of bytes read.
    pub size: u64,
    /// Lowercase SHA-256 digest of the bytes read.
    pub sha256: String,
}

/// A redacted planning failure. I/O failures retain their original source.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Inputs are invalid.
    #[error("invalid GitHub plan inputs")]
    InvalidInputs,
    /// An asset name is invalid or duplicated.
    #[error("invalid or duplicate asset name")]
    InvalidAssetName,
    /// An asset could not be opened, inspected, or read.
    #[error("cannot read asset")]
    Io(#[source] std::io::Error),
    /// The opened asset is not a regular file.
    #[error("asset must be a regular file")]
    NotRegular,
    /// The pinned file and reopened file differ.
    #[error("asset changed during open")]
    Changed,
    /// The process fd directory is not procfs.
    #[error("trusted procfs is unavailable")]
    InvalidProcfs,
    /// The platform cannot safely open untrusted final path components.
    #[error("safe asset opening is unsupported on this platform")]
    UnsupportedPlatform,
    /// The asset's length exceeded the supported range.
    #[error("asset is too large")]
    TooLarge,
}

/// Hashes explicit inputs without reading environment variables or writing files.
///
/// No HTTP requests are made. This does not check a tag or produce an upload
/// snapshot; see [`Inputs`] for trust and concurrency limitations.
///
/// ```
/// # #[cfg(target_os = "linux")]
/// # {
/// use vaelpack_github::{Inputs, plan};
/// let result = plan(&Inputs {
///     owner: "owner".into(), repo: "repo".into(), tag: "v1".into(),
///     assets: vec![concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").into()],
/// });
/// assert_eq!(result.unwrap().assets.len(), 1);
/// # }
/// ```
///
/// # Errors
/// Returns an error if inputs are invalid or an asset cannot be safely read.
pub fn plan(inputs: &Inputs) -> Result<Plan, Error> {
    if inputs.owner.is_empty()
        || inputs.repo.is_empty()
        || inputs.tag.is_empty()
        || inputs.assets.is_empty()
    {
        return Err(Error::InvalidInputs);
    }
    let mut names = HashSet::new();
    let mut assets = Vec::new();
    for path in &inputs.assets {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .ok_or(Error::InvalidAssetName)?;
        if !names.insert(name.to_owned()) {
            return Err(Error::InvalidAssetName);
        }
        let mut file = open_asset(path)?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buffer = [0u8; 8192];
        loop {
            let count = file.read(&mut buffer).map_err(Error::Io)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
            size = size.checked_add(count as u64).ok_or(Error::TooLarge)?;
        }
        assets.push(Asset {
            name: name.into(),
            size,
            sha256: hex_lower(&hash.finalize()),
        });
    }
    Ok(Plan {
        mode: "offline-dry-run",
        owner: inputs.owner.clone(),
        repo: inputs.repo.clone(),
        tag: inputs.tag.clone(),
        assets,
    })
}

#[cfg(target_os = "linux")]
fn open_asset(path: &std::path::Path) -> Result<File, Error> {
    use rustix::fs::{FileType, Mode, OFlags, PROC_SUPER_MAGIC, fstat, fstatfs, open, openat};
    use std::os::fd::AsRawFd;

    // O_PATH pins the object without opening it for I/O; NOFOLLOW pins a
    // trailing symlink itself rather than its target. The pinned fd stays alive
    // until the procfs reopen and identity check have completed.
    let pinned = open(
        path,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| Error::Io(e.into()))?;
    let before = fstat(&pinned).map_err(|e| Error::Io(e.into()))?;
    reopen_regular(FileType::from_raw_mode(before.st_mode), || {
        let proc_dir = open(
            "/proc/self/fd",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| Error::Io(e.into()))?;
        if fstatfs(&proc_dir).map_err(|e| Error::Io(e.into()))?.f_type != PROC_SUPER_MAGIC {
            return Err(Error::InvalidProcfs);
        }
        let read_fd = openat(
            &proc_dir,
            pinned.as_raw_fd().to_string(),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| Error::Io(e.into()))?;
        let after = fstat(&read_fd).map_err(|e| Error::Io(e.into()))?;
        if FileType::from_raw_mode(after.st_mode) != FileType::RegularFile
            || before.st_dev != after.st_dev
            || before.st_ino != after.st_ino
        {
            return Err(Error::Changed);
        }
        Ok(File::from(read_fd))
    })
}

#[cfg(target_os = "linux")]
fn reopen_regular<T>(
    kind: rustix::fs::FileType,
    reopen: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if kind != rustix::fs::FileType::RegularFile {
        return Err(Error::NotRegular);
    }
    reopen()
}

#[cfg(not(target_os = "linux"))]
fn open_asset(_path: &std::path::Path) -> Result<File, Error> {
    Err(Error::UnsupportedPlatform)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use rustix::fs::FileType;
    use std::cell::Cell;

    #[test]
    fn special_types_never_reach_data_open() {
        for kind in [
            FileType::CharacterDevice,
            FileType::BlockDevice,
            FileType::Fifo,
            FileType::Symlink,
            FileType::Directory,
            FileType::Socket,
            FileType::Unknown,
        ] {
            let called = Cell::new(false);
            let result = reopen_regular(kind, || {
                called.set(true);
                Ok(())
            });
            assert!(matches!(result, Err(Error::NotRegular)));
            assert!(!called.get());
        }
    }

    #[test]
    fn snapshot_reopen_rejects_untrusted_procfs_and_nonregular_files() {
        let temp = tempfile::tempdir().unwrap();
        let file = tempfile::tempfile_in(temp.path()).unwrap();
        assert!(matches!(
            reopen_snapshot_in(&file, temp.path()),
            Err(Error::InvalidProcfs)
        ));
        assert!(matches!(
            reopen_snapshot_in(&file, &temp.path().join("missing")),
            Err(Error::Io(_))
        ));
        let directory = File::open(temp.path()).unwrap();
        assert!(matches!(
            reopen_snapshot_in(&directory, std::path::Path::new("/proc/self/fd")),
            Err(Error::NotRegular)
        ));
    }
}

/// Read-only reconciliation primitives for a future publisher.
///
/// This module performs no writes and supplies no HTTP transport. A real
/// publisher must independently secure its transport, snapshots, and writes.
pub mod reconcile;

/// A private temporary snapshot and its digest. The stored bytes, rather than
/// the potentially changing source, must be used for any eventual upload.
pub struct SnapshotFile {
    file: File,
    metadata: reconcile::Snapshot,
}

impl SnapshotFile {
    /// Metadata calculated while copying the exact stored bytes.
    #[must_use]
    pub fn metadata(&self) -> &reconcile::Snapshot {
        &self.metadata
    }

    /// Rewinds the snapshot before reading it for an upload.
    ///
    /// # Errors
    /// Returns a redacted I/O error if rewinding fails.
    pub fn rewind(&mut self) -> Result<(), Error> {
        self.file.seek(SeekFrom::Start(0)).map_err(Error::Io)?;
        Ok(())
    }

    /// Opens the stored snapshot read-only at offset zero for child stdin.
    ///
    /// Linux requires trusted, accessible procfs and a trusted mount namespace.
    /// The returned handle has a separate file offset from this snapshot and
    /// from other handles returned by this method. Clones of that handle share
    /// its offset: use clones sequentially and explicitly rewind as needed.
    /// Prefer requesting a fresh handle for each sequential child and wait for
    /// the previous child to finish before starting the next.
    ///
    /// Read-only access is not a sandbox: processes with sufficient filesystem
    /// permissions or access to this process can still modify the underlying
    /// file, including by changing its mode. Before reopening, Linux removes
    /// write permission from the temporary file to prevent ordinary writable
    /// reopens. The caller, children, filesystem and temporary directory must
    /// be trusted, without concurrent mutation.
    ///
    /// # Errors
    /// Returns an error if flushing or the verified read-only reopen fails, or
    /// if the platform is not Linux.
    pub fn child_input(&mut self) -> Result<File, Error> {
        self.file.flush().map_err(Error::Io)?;
        reopen_snapshot(&self.file)
    }
}

#[cfg(target_os = "linux")]
fn reopen_snapshot(file: &File) -> Result<File, Error> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(std::fs::Permissions::from_mode(0o400))
        .map_err(Error::Io)?;
    reopen_snapshot_in(file, std::path::Path::new("/proc/self/fd"))
}

#[cfg(target_os = "linux")]
fn reopen_snapshot_in(file: &File, proc_path: &std::path::Path) -> Result<File, Error> {
    use rustix::fs::{FileType, Mode, OFlags, PROC_SUPER_MAGIC, fstat, fstatfs, open, openat};
    use std::os::fd::AsRawFd;

    let before = fstat(file).map_err(|e| Error::Io(e.into()))?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
        return Err(Error::NotRegular);
    }
    let dir = open(
        proc_path,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| Error::Io(e.into()))?;
    if fstatfs(&dir).map_err(|e| Error::Io(e.into()))?.f_type != PROC_SUPER_MAGIC {
        return Err(Error::InvalidProcfs);
    }
    let fd = openat(
        &dir,
        file.as_raw_fd().to_string(),
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| Error::Io(e.into()))?;
    let after = fstat(&fd).map_err(|e| Error::Io(e.into()))?;
    if FileType::from_raw_mode(after.st_mode) != FileType::RegularFile
        || before.st_dev != after.st_dev
        || before.st_ino != after.st_ino
    {
        return Err(Error::Changed);
    }
    Ok(File::from(fd))
}

#[cfg(not(target_os = "linux"))]
fn reopen_snapshot(_file: &File) -> Result<File, Error> {
    Err(Error::UnsupportedPlatform)
}

impl Read for SnapshotFile {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buffer)
    }
}

/// Copies a regular asset to a private anonymous temporary file while hashing it.
///
/// The input-opening trust assumptions described on [`Inputs`] also apply:
/// parent symlinks are followed, the path parents and process mount namespace
/// (including procfs) must be trusted, and procfs must be mounted and
/// accessible on Linux. Other platforms fail closed.
///
/// The byte bound is enforced on the copy, including files that grow while read.
/// Concurrent source mutation can yield a mixed snapshot; the digest still covers
/// precisely the stored bytes. No network requests are performed.
///
/// The file is created in [`std::env::temp_dir`], which must be trusted and
/// outside any uv project root. It occupies at most `max_bytes` of file contents
/// (filesystem allocation may be larger), retained until the returned
/// [`SnapshotFile`] is dropped and all duplicated OS handles are closed.
/// Use [`snapshot_in`] to choose a trusted scratch directory explicitly.
///
/// # Errors
/// Returns an error if the input cannot be safely opened, the snapshot cannot
/// be written, or the byte bound is exceeded.
pub fn snapshot(path: &std::path::Path, max_bytes: u64) -> Result<SnapshotFile, Error> {
    snapshot_in(path, max_bytes, &std::env::temp_dir())
}

/// Like [`snapshot`], but creates the temporary file in `scratch`.
///
/// The caller must provide a trusted directory outside uv project roots. The
/// same lifetime, disk usage bound, and input trust assumptions as [`snapshot`]
/// apply; no directory is created.
///
/// # Errors
/// Returns an error if the input cannot be safely opened, the snapshot cannot
/// be written, or the byte bound is exceeded.
pub fn snapshot_in(
    path: &std::path::Path,
    max_bytes: u64,
    scratch: &std::path::Path,
) -> Result<SnapshotFile, Error> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or(Error::InvalidAssetName)?
        .to_owned();
    let mut source = open_asset(path)?;
    let mut file = tempfile::tempfile_in(scratch).map_err(Error::Io)?;
    let mut hash = Sha256::new();
    let mut size = 0_u64;
    let mut buffer = [0_u8; 8192];
    loop {
        let count = source.read(&mut buffer).map_err(Error::Io)?;
        if count == 0 {
            break;
        }
        size = size.checked_add(count as u64).ok_or(Error::TooLarge)?;
        if size > max_bytes {
            return Err(Error::TooLarge);
        }
        file.write_all(&buffer[..count]).map_err(Error::Io)?;
        hash.update(&buffer[..count]);
    }
    file.seek(SeekFrom::Start(0)).map_err(Error::Io)?;
    Ok(SnapshotFile {
        file,
        metadata: reconcile::Snapshot {
            name,
            size,
            sha256: hex_lower(&hash.finalize()),
        },
    })
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}
