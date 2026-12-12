//! Linux direct-child runner with bounded, nonblocking pipe capture.
//!
//! The caller must configure the trusted GPG executable and arguments, including
//! explicit home and caller-managed agent. `run` captures status on stdout;
//! `run_dual` captures signature on stdout and status on stderr. Diagnostics
//! on stderr contaminate status and must be rejected by the strict parser.
//! Killing the direct child cannot cancel work already handed to an agent or
//! guarantee termination of descendants. Executable, arguments, input and
//! working directory must be trusted. This is not a sandbox.

use std::{ffi::OsString, fs::File, path::Path, process::ExitStatus, time::Duration};

#[cfg(target_os = "linux")]
use crate::MAX_STATUS_BYTES;
use crate::{Capture, SafeIo};

/// Maximum retained signature bytes.
pub const MAX_SIGNATURE_BYTES: usize = 65_536;

/// Request for a single direct child. Arguments are passed literally, never via a shell.
pub struct Request<'a> {
    /// Absolute path to the trusted executable.
    pub executable: &'a Path,
    /// Literal arguments. Configure status and output descriptors for the chosen runner.
    pub arguments: &'a [OsString],
    /// Read-only stdin, for example a fresh handle to a held snapshot.
    pub input: File,
    /// Absolute runtime budget measured from immediately before spawning.
    pub timeout: Duration,
}

/// A completed child and its bounded status stream.
pub struct Output {
    /// Direct child's exit status. Callers must reject non-success.
    pub status: ExitStatus,
    bytes: Vec<u8>,
    complete: bool,
    signature: Option<(Vec<u8>, bool)>,
}

impl Output {
    /// Status for the strict parser. Incomplete or truncated captures are rejected there.
    #[must_use]
    pub fn capture(&self) -> Capture<'_> {
        Capture {
            bytes: &self.bytes,
            complete: self.complete,
        }
    }

    /// Bounded stdout signature for [`run_dual`]; absent for [`run`].
    /// Callers must reject incomplete captures before using any signature bytes.
    #[must_use]
    pub fn signature(&self) -> Option<Capture<'_>> {
        self.signature.as_ref().map(|(bytes, complete)| Capture {
            bytes,
            complete: *complete,
        })
    }
}

/// A redacted runner failure, without executable, arguments, output, or environment.
#[derive(Debug)]
pub enum Error {
    /// This platform does not support the bounded runner.
    Unsupported,
    /// The executable or timeout is invalid.
    InvalidRequest,
    /// Starting the direct child failed.
    Spawn(SafeIo),
    /// Capture setup, polling or reaping failed.
    Io(SafeIo),
    /// The direct child did not exit before the absolute deadline.
    Timeout,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "bounded child execution is unsupported",
            Self::InvalidRequest => "invalid child execution request",
            Self::Spawn(_) => "child startup failed",
            Self::Io(_) => "child execution failed",
            Self::Timeout => "child execution timed out",
        })
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(error) | Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// Runs one child with an empty environment, null stderr and bounded stdout.
///
/// Requires Linux and a trusted procfs if the supplied input handle requires it.
/// The deadline includes spawning, but operating-system spawn/kill/reap calls
/// themselves cannot be interrupted if the kernel blocks. After direct-child
/// exit, the runner allows at most 100 ms to drain inherited pipe handles.
/// Truncation, read errors and a post-exit drain timeout mark capture incomplete.
/// A returned successful exit status alone is never evidence of a valid signature.
/// For the complete acceptance contract, including checking both child exit
/// statuses, capture completeness, parser results and sequential use of the
/// identical held snapshot, see [`crate::validate`]. Neither this runner nor
/// that parser establishes the trustworthiness of the executable or keyring.
///
/// # Errors
/// Rejects unsupported platforms, non-absolute executables, zero or excessive
/// timeouts, setup failures, and direct-child timeout. On post-spawn failures the
/// runner attempts to kill and reap the direct child.
#[cfg(target_os = "linux")]
pub fn run(request: Request<'_>) -> Result<Output, Error> {
    run_inner(request, false)
}

/// Runs a child with independently bounded signature stdout and status stderr.
///
/// The child must use `--output - --status-fd 2`; stderr diagnostics are not
/// distinguished from machine status and must cause parsing to fail closed.
/// Both captures must be complete, and the exit status must be successful.
/// Other limits, trust assumptions and cleanup caveats are the same as [`run`].
///
/// # Errors
/// Returns the same failures as [`run`].
#[cfg(target_os = "linux")]
pub fn run_dual(request: Request<'_>) -> Result<Output, Error> {
    run_inner(request, true)
}

#[cfg(target_os = "linux")]
fn run_inner(request: Request<'_>, dual: bool) -> Result<Output, Error> {
    use std::{
        process::{Command, Stdio},
        time::Instant,
    };

    if !request.executable.is_absolute()
        || request.timeout.is_zero()
        || request.timeout > Duration::from_secs(300)
    {
        return Err(Error::InvalidRequest);
    }
    let deadline = Instant::now()
        .checked_add(request.timeout)
        .ok_or(Error::InvalidRequest)?;
    let mut child = Command::new(request.executable)
        .args(request.arguments)
        .env_clear()
        .stdin(Stdio::from(request.input))
        .stdout(Stdio::piped())
        .stderr(if dual { Stdio::piped() } else { Stdio::null() })
        .spawn()
        .map_err(|error| Error::Spawn(error.into()))?;
    let setup = (|| {
        let pipe = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("missing status pipe"))?;
        nonblocking(&pipe)?;
        let stderr = if dual {
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| std::io::Error::other("missing status pipe"))?;
            nonblocking(&stderr)?;
            Some(Stream::new(Box::new(stderr), MAX_STATUS_BYTES))
        } else {
            None
        };
        let cap = if dual {
            MAX_SIGNATURE_BYTES
        } else {
            MAX_STATUS_BYTES
        };
        Ok::<_, std::io::Error>((Stream::new(Box::new(pipe), cap), stderr))
    })();
    let (stdout, stderr) = match setup {
        Ok(pipe) => pipe,
        Err(error) => {
            terminate(&mut child)?;
            return Err(Error::Io(error.into()));
        }
    };
    capture_child(&mut child, stdout, stderr, deadline)
}

#[cfg(target_os = "linux")]
fn nonblocking(fd: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let flags = fcntl_getfl(fd).map_err(std::io::Error::from)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK).map_err(std::io::Error::from)
}

#[cfg(target_os = "linux")]
struct Stream {
    pipe: Option<Box<dyn std::io::Read>>,
    bytes: Vec<u8>,
    cap: usize,
    complete: bool,
}

#[cfg(target_os = "linux")]
impl Stream {
    fn new(pipe: Box<dyn std::io::Read>, cap: usize) -> Self {
        Self {
            pipe: Some(pipe),
            bytes: Vec::with_capacity(cap),
            cap,
            complete: true,
        }
    }

    fn drain(&mut self) -> bool {
        let Some(reader) = self.pipe.as_mut() else {
            return false;
        };
        let mut buffer = [0_u8; 4096];
        match reader.read(&mut buffer) {
            Ok(0) => self.pipe = None,
            Ok(count) => {
                let kept = count.min(self.cap - self.bytes.len());
                self.bytes.extend_from_slice(&buffer[..kept]);
                self.complete &= kept == count;
                return true;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => {
                self.complete = false;
                self.pipe = None;
            }
        }
        false
    }

    fn finish(mut self) -> (Vec<u8>, bool) {
        if self.pipe.is_some() {
            self.complete = false;
        }
        (self.bytes, self.complete)
    }
}

#[cfg(target_os = "linux")]
fn terminate(child: &mut std::process::Child) -> Result<(), Error> {
    match child.kill() {
        Ok(()) => child
            .wait()
            .map(|_| ())
            .map_err(|error| Error::Io(error.into())),
        Err(error) => match child.try_wait() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(Error::Io(error.into())),
            Err(poll_error) => Err(Error::Io(poll_error.into())),
        },
    }
}

#[cfg(target_os = "linux")]
fn capture_child(
    child: &mut std::process::Child,
    mut stdout: Stream,
    mut stderr: Option<Stream>,
    deadline: std::time::Instant,
) -> Result<Output, Error> {
    use std::time::Instant;
    let mut exited = None;
    let mut drain_deadline = None;
    loop {
        let mut progress = stdout.drain();
        if let Some(stream) = stderr.as_mut() {
            progress |= stream.drain();
        }
        if exited.is_none() {
            if Instant::now() >= deadline {
                drop((stdout, stderr));
                terminate(child)?;
                return Err(Error::Timeout);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exited = Some(status);
                    drain_deadline = Some(Instant::now() + Duration::from_millis(100));
                }
                Ok(None) => {}
                Err(error) => {
                    drop((stdout, stderr));
                    terminate(child)?;
                    return Err(Error::Io(error.into()));
                }
            }
        }
        if let Some(status) = exited
            && ((stdout.pipe.is_none() && stderr.as_ref().is_none_or(|s| s.pipe.is_none()))
                || drain_deadline.is_some_and(|end| Instant::now() >= end))
        {
            let out = stdout.finish();
            let (status_stream, signature) = match stderr {
                Some(stream) => (stream.finish(), Some(out)),
                None => (out, None),
            };
            return Ok(Output {
                status,
                bytes: status_stream.0,
                complete: status_stream.1,
                signature,
            });
        }
        if !progress {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Runs a child on Linux only; other platforms fail closed.
///
/// # Errors
/// Always returns [`Error::Unsupported`] on non-Linux platforms.
#[cfg(not(target_os = "linux"))]
pub fn run(_request: Request<'_>) -> Result<Output, Error> {
    Err(Error::Unsupported)
}

/// Runs a dual-stream child on Linux only; other platforms fail closed.
///
/// # Errors
/// Always returns [`Error::Unsupported`] on non-Linux platforms.
#[cfg(not(target_os = "linux"))]
pub fn run_dual(_request: Request<'_>) -> Result<Output, Error> {
    Err(Error::Unsupported)
}
