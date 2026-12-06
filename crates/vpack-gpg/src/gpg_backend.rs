//! Explicit `GnuPG` backend. This is not a signing CLI or a sandbox.
//!
//! The executable, GPG home, `pubring.kbx`, scratch directory, filesystem,
//! mount namespace and external agent must be trusted. The caller must start
//! and manage the agent beforehand; this backend never starts or stops it.
//! Agent activity may continue after a direct-child timeout.

use std::{
    ffi::OsString,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    Fingerprint,
    orchestrate::{Backend, BackendError, Captured, Signed, Verified},
    runner::{self, Request},
};

/// Backend using an explicit executable, home, signing fingerprint and scratch directory.
pub struct GpgBackend {
    executable: PathBuf,
    home: PathBuf,
    scratch: PathBuf,
    signing: Fingerprint,
    timeout: Duration,
}

impl GpgBackend {
    /// Configures the backend without launching a process or accessing key material.
    ///
    /// Paths must be absolute and trusted; `home/pubring.kbx` must already be
    /// an existing file. A trusted prestarted agent must already serve that home.
    /// Other keyring layouts are not supported. This function is not a sandbox.
    ///
    /// # Errors
    /// Rejects invalid paths or a timeout outside the runner's supported range.
    pub fn new(
        executable: &Path,
        home: &Path,
        scratch: &Path,
        signing: Fingerprint,
        timeout: Duration,
    ) -> Result<Self, BackendError> {
        if !executable.is_absolute()
            || !executable.is_file()
            || !home.is_absolute()
            || !home.is_dir()
            || !home.join("pubring.kbx").is_file()
            || !scratch.is_absolute()
            || !scratch.is_dir()
            || timeout.is_zero()
            || timeout > Duration::from_secs(300)
        {
            return Err(BackendError::Configuration);
        }
        Ok(Self {
            executable: executable.to_owned(),
            home: home.to_owned(),
            scratch: scratch.to_owned(),
            signing,
            timeout,
        })
    }

    fn common_args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = ["--no-options", "--homedir"]
            .into_iter()
            .map(Into::into)
            .collect();
        args.push(self.home.as_os_str().to_owned());
        args.extend(
            ["--no-default-keyring", "--keyring"]
                .into_iter()
                .map(OsString::from),
        );
        args.push(self.home.join("pubring.kbx").into_os_string());
        args.extend(
            [
                "--no-autostart",
                "--batch",
                "--no-tty",
                "--pinentry-mode",
                "error",
                "--disable-dirmngr",
                "--no-auto-key-retrieve",
                "--no-auto-key-locate",
            ]
            .into_iter()
            .map(OsString::from),
        );
        args
    }
}

fn owned(capture: crate::Capture<'_>) -> Captured {
    Captured {
        bytes: capture.bytes.to_vec(),
        complete: capture.complete,
    }
}

impl From<runner::Error> for BackendError {
    fn from(error: runner::Error) -> Self {
        match error {
            runner::Error::InvalidRequest => Self::Configuration,
            runner::Error::Unsupported => Self::Unsupported,
            runner::Error::Spawn(source) => Self::Startup(source),
            runner::Error::Io(source) => Self::Execution(source),
            runner::Error::Timeout => Self::Timeout,
        }
    }
}

impl Backend for GpgBackend {
    fn sign(&mut self, input: File) -> Result<Signed, BackendError> {
        let mut args = self.common_args();
        args.extend(
            ["--status-fd", "2", "--local-user"]
                .into_iter()
                .map(OsString::from),
        );
        args.push(format!("{}!", self.signing.as_str()).into());
        args.extend(
            ["--output", "-", "--detach-sign"]
                .into_iter()
                .map(OsString::from),
        );
        let result = runner::run_dual(Request {
            executable: &self.executable,
            arguments: &args,
            input,
            timeout: self.timeout,
        })
        .map_err(BackendError::from)?;
        Ok(Signed {
            success: result.status.success(),
            status: owned(result.capture()),
            signature: owned(result.signature().ok_or(BackendError::InvalidSignature)?),
        })
    }

    fn verify(&mut self, input: File, signature: &[u8]) -> Result<Verified, BackendError> {
        if signature.is_empty() || signature.len() > runner::MAX_SIGNATURE_BYTES {
            return Err(BackendError::InvalidSignature);
        }
        let mut staged = tempfile::NamedTempFile::new_in(&self.scratch)
            .map_err(|error| BackendError::Temporary(error.into()))?;
        staged
            .write_all(signature)
            .map_err(|error| BackendError::Temporary(error.into()))?;
        staged
            .flush()
            .map_err(|error| BackendError::Temporary(error.into()))?;
        let mut args = self.common_args();
        args.extend(
            ["--status-fd", "1", "--verify"]
                .into_iter()
                .map(OsString::from),
        );
        args.push(staged.path().as_os_str().to_owned());
        args.push("-".into());
        let result = runner::run(Request {
            executable: &self.executable,
            arguments: &args,
            input,
            timeout: self.timeout,
        })
        .map_err(BackendError::from)?;
        Ok(Verified {
            success: result.status.success(),
            status: owned(result.capture()),
        })
    }
}
