//! Detached-signature orchestration using an injected, explicitly trusted backend.
//! [`crate::gpg_backend::GpgBackend`] provides a caller-configured GPG backend;
//! this library does not expose a signing CLI.
//!
//! This is not a sandbox. The runner, executable, keyring, agent, source path
//! parents, output directory, scratch directory, filesystem, mount namespace
//! and procfs must be trusted and free of concurrent hostile mutation.
//! The returned signature covers only the held snapshot; concurrent source
//! mutation may create a mixed snapshot. Nothing guarantees that the source or
//! any subsequently published artifact matches that snapshot.

use std::{fs::File, io::Write, path::Path};

use crate::{
    Capture, MAX_STATUS_BYTES, Pins, SafeIo, SignatureStatus, runner::MAX_SIGNATURE_BYTES,
};

/// Owned bounded-capture result supplied by a trusted backend.
pub struct Captured {
    /// Captured bytes; the backend must enforce its bound during capture.
    pub bytes: Vec<u8>,
    /// False after a timeout, read error, overflow or incomplete drain.
    pub complete: bool,
}

/// The signing child's result supplied by the backend.
pub struct Signed {
    /// Whether the direct child exited successfully.
    pub success: bool,
    /// The machine status stream, separately captured.
    pub status: Captured,
    /// The detached signature, separately captured.
    pub signature: Captured,
}

/// The verification child's result supplied by the backend.
pub struct Verified {
    /// Whether the direct child exited successfully.
    pub success: bool,
    /// The machine status stream, separately captured.
    pub status: Captured,
}

/// A redacted backend failure. Process output, paths and arguments are not included.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// Explicit executable, keyring, home, scratch or timeout is invalid.
    #[error("invalid signing backend configuration")]
    Configuration,
    /// The executable could not be started.
    #[error("cannot start signing child")]
    Startup(#[source] SafeIo),
    /// The direct child timed out; external agent work may continue.
    #[error("signing child timed out; caller-managed agent may continue")]
    Timeout,
    /// Process capture, polling or cleanup failed.
    #[error("signing child execution failed")]
    Execution(#[source] SafeIo),
    /// Preparing or writing the temporary verification signature failed.
    #[error("cannot prepare temporary signature")]
    Temporary(#[source] SafeIo),
    /// The supplied signature was empty or exceeded the bound.
    #[error("invalid detached signature")]
    InvalidSignature,
    /// The requested platform does not support bounded execution.
    #[error("signing backend unsupported on this platform")]
    Unsupported,
}

/// Trusted backend which must use the given input handles and exact signature.
///
/// It must synchronously wait for each direct child, enforce absolute timeouts,
/// bound captures while reading, and report all incompleteness. It must verify
/// the supplied signature against the supplied input, without rereading the
/// source path. Implementations and any external agent are trusted: this API
/// cannot prove that a backend actually performed the claimed operations.
pub trait Backend {
    /// Signs the supplied snapshot handle and returns detached signature and status.
    ///
    /// # Errors
    /// Returns an error on startup, timeout or execution failure.
    fn sign(&mut self, input: File) -> Result<Signed, BackendError>;

    /// Independently verifies the exact signature against the supplied snapshot.
    ///
    /// # Errors
    /// Returns an error on startup, timeout or execution failure.
    fn verify(&mut self, input: File, signature: &[u8]) -> Result<Verified, BackendError>;
}

/// A redacted orchestration failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Snapshot creation or handle preparation failed.
    #[error("cannot prepare snapshot: {reason}")]
    Snapshot {
        /// A path-free explanation.
        reason: &'static str,
        /// A path-free I/O cause, when available.
        #[source]
        cause: Option<SafeIo>,
    },
    /// The supplied backend failed.
    #[error("{0}")]
    Backend(#[source] BackendError),
    /// A signing or verification child returned a nonzero status.
    #[error(
        "signing or verification child failed; check caller-managed agent and key availability"
    )]
    ChildFailed,
    /// A status or signature capture was incomplete or exceeded its bound.
    #[error("signing or verification capture incomplete or oversized")]
    CaptureIncomplete,
    /// Signature is empty or status records are malformed or disagree with pins.
    #[error("signature status or fingerprint pins rejected")]
    StatusRejected,
    /// A private output file could not be created, written or persisted.
    #[error("cannot publish signature without overwriting")]
    Output(#[source] SafeIo),
    /// Output does not have a usable filename.
    #[error("invalid output path")]
    InvalidOutput,
}

/// Signs and verifies one held snapshot, then atomically publishes without replacement.
///
/// At most `max_input_bytes` are copied to an anonymous scratch file. The
/// backend receives fresh, independent, read-only handles sequentially, at
/// offset zero. Both successful exit statuses, complete bounded captures, and
/// matching signing/primary fingerprints are required before a temporary
/// output is created. Publication uses a no-clobber operation in the output
/// directory, and fails if the filesystem does not support it. Temporary
/// output may briefly appear there; trusted directories are required.
///
/// The backend and environment must satisfy the trust conditions in the module
/// and [`Backend`] documentation. This function does not implement GPG,
/// establish network isolation, cancel external agents, validate the current
/// source after the snapshot, or prove anything about a published artifact.
/// Snapshot opening and child-input preparation are Linux-only; other
/// platforms fail closed rather than performing signing or publication.
///
/// This executable example uses an intentionally failing mock. It never
/// cryptographically verifies anything and must not be trusted for signing.
///
/// ```
/// # #[cfg(target_os = "linux")]
/// # {
/// use vaelpack_gpg::{Fingerprint, Pins, orchestrate::{
///     Backend, BackendError, Error, Signed, Verified, sign_and_publish,
/// }};
/// use std::fs::{self, File};
///
/// struct Mock;
/// impl Backend for Mock {
///     fn sign(&mut self, _: File) -> Result<Signed, BackendError> {
///         Err(BackendError::Configuration)
///     }
///     fn verify(&mut self, _: File, _: &[u8]) -> Result<Verified, BackendError> {
///         Err(BackendError::Configuration)
///     }
/// }
///
/// let dir = tempfile::tempdir()?;
/// let source = dir.path().join("input");
/// let output = dir.path().join("input.sig");
/// fs::write(&source, b"synthetic fixture")?;
/// let pins = Pins {
///     signing: Fingerprint::parse(&"A".repeat(40))?,
///     primary: Fingerprint::parse(&"B".repeat(40))?,
/// };
/// let result = sign_and_publish(
///     &mut Mock, &source, dir.path(), &output, &pins, 1024,
/// );
/// assert!(matches!(result, Err(Error::Backend(_))));
/// assert!(!output.exists());
/// # }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
/// Rejects unsafe input, backend failure, non-success or incomplete/oversized
/// results, invalid status, and any output or no-clobber failure.
pub fn sign_and_publish(
    backend: &mut impl Backend,
    source: &Path,
    scratch: &Path,
    output: &Path,
    pins: &Pins,
    max_input_bytes: u64,
) -> Result<SignatureStatus, Error> {
    if output.file_name().is_none() {
        return Err(Error::InvalidOutput);
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut snapshot =
        vaelpack_github::snapshot_in(source, max_input_bytes, scratch).map_err(snapshot_error)?;
    let signed = backend
        .sign(snapshot.child_input().map_err(snapshot_error)?)
        .map_err(Error::Backend)?;
    if !signed.success {
        return Err(Error::ChildFailed);
    }
    if !valid_capture(&signed.signature, MAX_SIGNATURE_BYTES)
        || !valid_capture(&signed.status, MAX_STATUS_BYTES)
    {
        return Err(Error::CaptureIncomplete);
    }
    if signed.signature.bytes.is_empty() {
        return Err(Error::StatusRejected);
    }
    let verified = backend
        .verify(
            snapshot.child_input().map_err(snapshot_error)?,
            &signed.signature.bytes,
        )
        .map_err(Error::Backend)?;
    if !verified.success {
        return Err(Error::ChildFailed);
    }
    if !valid_capture(&verified.status, MAX_STATUS_BYTES) {
        return Err(Error::CaptureIncomplete);
    }
    let status = crate::validate(
        Capture {
            bytes: &signed.status.bytes,
            complete: signed.status.complete,
        },
        Capture {
            bytes: &verified.status.bytes,
            complete: verified.status.complete,
        },
        pins,
    )
    .map_err(|_| Error::StatusRejected)?;
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| Error::Output(error.into()))?;
    temp.write_all(&signed.signature.bytes)
        .map_err(|error| Error::Output(error.into()))?;
    temp.persist_noclobber(output)
        .map_err(|error| Error::Output(error.error.into()))?;
    Ok(status)
}

fn valid_capture(capture: &Captured, max: usize) -> bool {
    capture.complete && capture.bytes.len() <= max
}

fn snapshot_error(error: vaelpack_github::Error) -> Error {
    use vaelpack_github::Error as Source;
    let (reason, cause) = match error {
        Source::Io(error) => ("I/O failure", Some(error.into())),
        Source::InvalidInputs => ("invalid input", None),
        Source::InvalidAssetName => ("invalid input name", None),
        Source::NotRegular => ("input is not a regular file", None),
        Source::Changed => ("input changed during open", None),
        Source::InvalidProcfs => ("trusted procfs unavailable", None),
        Source::UnsupportedPlatform => ("platform unsupported", None),
        Source::TooLarge => ("input exceeds size limit", None),
    };
    Error::Snapshot { reason, cause }
}
