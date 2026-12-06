//! Strict, offline parsing of bounded `GnuPG` status streams.
//!
//! This module does not invoke `GnuPG`, verify signatures, check exit status, or
//! establish key trust. Callers must independently do those things. It accepts
//! only the documented subset needed for one detached binary signature and
//! fails closed on unknown status keywords, additional fixed fields, repeated
//! records, and unsupported timestamp formats. This intentionally sacrifices
//! the forward compatibility recommended by `GnuPG`'s DETAILS document.

use std::fmt;

/// Path-free I/O details safe to expose in signing error chains.
///
/// Original I/O error messages and nested sources are discarded; only the
/// standard error kind and numeric operating-system code are retained.
#[derive(Debug)]
pub struct SafeIo {
    kind: std::io::ErrorKind,
    os_code: Option<i32>,
}

impl From<std::io::Error> for SafeIo {
    fn from(error: std::io::Error) -> Self {
        Self {
            kind: error.kind(),
            os_code: error.raw_os_error(),
        }
    }
}

impl fmt::Display for SafeIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "I/O error ({:?}", self.kind)?;
        if let Some(code) = self.os_code {
            write!(f, ", OS code {code}")?;
        }
        f.write_str(")")
    }
}

impl std::error::Error for SafeIo {}

/// Bounded direct-child execution; this does not launch an agent or sign by itself.
pub mod runner;

/// Snapshot-based orchestration with an injected, trusted signing backend.
pub mod orchestrate;

/// Explicit caller-managed GPG backend for the orchestration seam.
pub mod gpg_backend;

/// Maximum accepted length of each complete status stream, in bytes.
pub const MAX_STATUS_BYTES: usize = 65_536;

/// A full `OpenPGP` v4 or v5/v6 fingerprint, normalized to uppercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint(String);

impl Fingerprint {
    /// Parses exactly 40 or 64 hexadecimal characters.
    ///
    /// # Errors
    /// Rejects abbreviated or non-hexadecimal fingerprints.
    pub fn parse(value: &str) -> Result<Self, StatusError> {
        if !matches!(value.len(), 40 | 64) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StatusError);
        }
        Ok(Self(value.to_ascii_uppercase()))
    }

    /// Returns the canonical uppercase fingerprint.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A malformed, incomplete, conflicting, or unacceptable status stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusError;

impl fmt::Display for StatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid or unacceptable GnuPG status")
    }
}

impl std::error::Error for StatusError {}

/// The pinned signing and primary fingerprints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pins {
    /// Full fingerprint of the exact signing key or subkey.
    pub signing: Fingerprint,
    /// Full fingerprint of its primary key.
    pub primary: Fingerprint,
}

/// Machine status captured by a bounded reader.
#[derive(Clone, Copy)]
pub struct Capture<'a> {
    /// Bytes actually captured from the dedicated status descriptor.
    pub bytes: &'a [u8],
    /// False if the reader timed out, encountered an error, or truncated data.
    pub complete: bool,
}

/// The common signature parameters confirmed by both status streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureStatus {
    /// Public-key algorithm number.
    pub public_key_algorithm: u32,
    /// Digest algorithm number.
    pub digest_algorithm: u32,
    /// Signature creation time in seconds since the Unix epoch.
    pub created_at: u64,
}

fn decimal<T: std::str::FromStr>(value: &str) -> Result<T, StatusError> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(StatusError);
    }
    value.parse().map_err(|_| StatusError)
}

fn date(value: &str) -> Result<(), StatusError> {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
    {
        return Err(StatusError);
    }
    let year: u32 = decimal(&value[..4])?;
    let month: u32 = decimal(&value[5..7])?;
    let day: u32 = decimal(&value[8..])?;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return Err(StatusError),
    };
    if year == 0 || day == 0 || day > days {
        return Err(StatusError);
    }
    Ok(())
}

fn lines(capture: Capture<'_>) -> Result<impl Iterator<Item = &str>, StatusError> {
    if !capture.complete
        || capture.bytes.len() > MAX_STATUS_BYTES
        || !capture.bytes.ends_with(b"\n")
    {
        return Err(StatusError);
    }
    let text = std::str::from_utf8(capture.bytes).map_err(|_| StatusError)?;
    if text.bytes().any(|b| b.is_ascii_control() && b != b'\n') {
        return Err(StatusError);
    }
    Ok(text.strip_suffix('\n').ok_or(StatusError)?.split('\n'))
}

fn record(line: &str) -> Result<(&str, Vec<&str>), StatusError> {
    let body = line.strip_prefix("[GNUPG:] ").ok_or(StatusError)?;
    let mut fields = body.split(' ');
    let keyword = fields.next().ok_or(StatusError)?;
    if keyword.is_empty() || !keyword.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
        return Err(StatusError);
    }
    Ok((keyword, fields.collect()))
}

fn unique<T>(slot: &mut Option<T>, value: T) -> Result<(), StatusError> {
    if slot.replace(value).is_some() {
        return Err(StatusError);
    }
    Ok(())
}

fn escaped(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    !value.is_empty()
}

fn considered(fields: &[&str], pins: &Pins) -> Result<(), StatusError> {
    if fields.len() != 2 || Fingerprint::parse(fields[0])? != pins.primary {
        return Err(StatusError);
    }
    let flags: u32 = decimal(fields[1])?;
    if flags > 3 {
        return Err(StatusError);
    }
    Ok(())
}

/// Validates one signing stream and one verification stream against both pins.
///
/// Both captures must be complete, bounded, newline-terminated dedicated GPG
/// status streams. The caller must also require successful exit statuses and
/// ensure verification actually used the same snapshot as signing. A successful
/// parse does not guarantee that the GPG executable, keyring or agent is trusted.
/// `VALIDSIG`'s optional primary fingerprint is mandatory here. For simplicity,
/// this strict subset allows at most one signing `KEY_CONSIDERED` and at most
/// two verification `KEY_CONSIDERED` records: one before `GOODSIG`, and,
/// only if that first record was present, one after `VALIDSIG` and before
/// `TRUST_`. Both must match the pinned primary and have documented flags.
/// It allows one `BEGIN_SIGNING`, one `SIG_ID`, and one `TRUST_` record;
/// other legitimate `GnuPG` output fails closed. The optional
/// `BEGIN_SIGNING H<number>` field is checked against the digest algorithm.
///
/// An application can gate acceptance like this. The runner supplying these
/// values must itself bound and drain each status pipe, set `complete` false
/// on truncation or read/timeout failure, and sequentially feed both children
/// fresh read-only handles to the **same held snapshot**. This example uses
/// deliberately failing synthetic outcomes, not real signature verification.
///
/// ```
/// # #[cfg(any(unix, windows))]
/// # {
/// use vaelpack_gpg::{validate, Capture, Fingerprint, Pins, SignatureStatus};
/// use std::process::ExitStatus;
/// #[cfg(unix)]
/// use std::os::unix::process::ExitStatusExt;
/// #[cfg(windows)]
/// use std::os::windows::process::ExitStatusExt;
///
/// fn accept(
///     sign_exit: ExitStatus, verify_exit: ExitStatus,
///     sign: Capture<'_>, verify: Capture<'_>, pins: &Pins,
/// ) -> Result<SignatureStatus, &'static str> {
///     if !sign_exit.success() || !verify_exit.success() || !sign.complete || !verify.complete {
///         return Err("process or capture failed");
///     }
///     validate(sign, verify, pins).map_err(|_| "status rejected")
/// }
/// let pins = Pins {
///     signing: Fingerprint::parse(&"A".repeat(40)).unwrap(),
///     primary: Fingerprint::parse(&"B".repeat(40)).unwrap(),
/// };
/// #[cfg(unix)]
/// let failed = ExitStatus::from_raw(1 << 8);
/// #[cfg(windows)]
/// let failed = ExitStatus::from_raw(1);
/// let success = ExitStatus::from_raw(0);
/// let incomplete = Capture { bytes: b"", complete: false };
/// assert!(accept(failed, success, incomplete, incomplete, &pins).is_err());
/// assert!(accept(success, success, incomplete, incomplete, &pins).is_err());
/// let invalid = Capture { bytes: b"invalid\n", complete: true };
/// assert!(accept(success, success, invalid, invalid, &pins).is_err());
/// # }
/// ```
///
/// # Errors
/// Rejects malformed, truncated, duplicate, unexpected, negative, conflicting
/// or unpinned status, including unsupported ISO-formatted timestamps.
pub fn validate(
    signing: Capture<'_>,
    verification: Capture<'_>,
    pins: &Pins,
) -> Result<SignatureStatus, StatusError> {
    let created = validate_signing(signing, pins)?;
    validate_verification(verification, pins, &created)?;
    Ok(created)
}

fn validate_signing(signing: Capture<'_>, pins: &Pins) -> Result<SignatureStatus, StatusError> {
    let mut created = None;
    let mut signing_key = false;
    let mut begin: Option<Option<u32>> = None;
    for line in lines(signing)? {
        let (keyword, f) = record(line)?;
        match keyword {
            "KEY_CONSIDERED" if !signing_key && begin.is_none() => {
                considered(&f, pins)?;
                signing_key = true;
            }
            "BEGIN_SIGNING" if begin.is_none() && created.is_none() => {
                let hash = match f.as_slice() {
                    [] => None,
                    [value] => Some(decimal(value.strip_prefix('H').ok_or(StatusError)?)?),
                    _ => return Err(StatusError),
                };
                begin = Some(hash);
            }
            "SIG_CREATED" if f.len() == 6 && begin.is_some() => {
                if f[0] != "D" || f[3] != "00" || Fingerprint::parse(f[5])? != pins.signing {
                    return Err(StatusError);
                }
                unique(
                    &mut created,
                    SignatureStatus {
                        public_key_algorithm: decimal(f[1])?,
                        digest_algorithm: decimal(f[2])?,
                        created_at: decimal(f[4])?,
                    },
                )?;
            }
            _ => return Err(StatusError),
        }
    }
    let created = created.ok_or(StatusError)?;
    if begin
        .flatten()
        .is_some_and(|hash| hash != created.digest_algorithm)
    {
        return Err(StatusError);
    }
    Ok(created)
}

fn valid_signature(f: &[&str], pins: &Pins) -> Result<SignatureStatus, StatusError> {
    if Fingerprint::parse(f[0])? != pins.signing
        || Fingerprint::parse(f[9])? != pins.primary
        || f[8] != "00"
    {
        return Err(StatusError);
    }
    let _: u64 = decimal(f[3])?;
    let version: u32 = decimal(f[4])?;
    let reserved: u32 = decimal(f[5])?;
    if !(3..=6).contains(&version) || reserved != 0 {
        return Err(StatusError);
    }
    date(f[1])?;
    Ok(SignatureStatus {
        public_key_algorithm: decimal(f[6])?,
        digest_algorithm: decimal(f[7])?,
        created_at: decimal(f[2])?,
    })
}

fn valid_trust(f: &[&str]) -> bool {
    (1..=3).contains(&f.len())
        && f[0] == "0"
        && f.get(1).is_none_or(|model| {
            matches!(
                *model,
                "classic"
                    | "pgp"
                    | "external"
                    | "tofu"
                    | "tofu+pgp"
                    | "always"
                    | "direct"
                    | "shell"
                    | "chain"
                    | "steed"
                    | "unknown"
            )
        })
        && f.get(2).is_none_or(|mbox| escaped(mbox))
}

fn validate_verification(
    verification: Capture<'_>,
    pins: &Pins,
    created: &SignatureStatus,
) -> Result<(), StatusError> {
    let mut valid = None;
    let mut good = false;
    let mut new_signature = false;
    let mut verification_key = false;
    let mut post_verification_key = false;
    let mut signature_id: Option<u64> = None;
    let mut trust = false;
    for line in lines(verification)? {
        let (keyword, f) = record(line)?;
        match keyword {
            "NEWSIG" => {
                if new_signature
                    || good
                    || valid.is_some()
                    || !matches!(f.as_slice(), [] | [_])
                    || f.first().is_some_and(|value| !escaped(value))
                {
                    return Err(StatusError);
                }
                new_signature = true;
            }
            "KEY_CONSIDERED" if new_signature && !verification_key && !good => {
                considered(&f, pins)?;
                verification_key = true;
            }
            "KEY_CONSIDERED"
                if verification_key && valid.is_some() && !post_verification_key && !trust =>
            {
                considered(&f, pins)?;
                post_verification_key = true;
            }
            "SIG_ID" if new_signature && !good && f.len() == 3 => {
                let unpadded = f[0].trim_end_matches('=');
                if unpadded.is_empty()
                    || f[0].len() - unpadded.len() > 2
                    || !unpadded
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b))
                {
                    return Err(StatusError);
                }
                date(f[1])?;
                unique(&mut signature_id, decimal(f[2])?)?;
            }
            "TRUST_UNDEFINED" | "TRUST_NEVER" | "TRUST_MARGINAL" | "TRUST_FULLY"
            | "TRUST_ULTIMATE"
                if valid.is_some() && !trust =>
            {
                if !valid_trust(&f) {
                    return Err(StatusError);
                }
                trust = true;
            }
            "GOODSIG" if f.len() >= 2 => {
                let id = f[0].to_ascii_uppercase();
                if !new_signature
                    || good
                    || f[1].is_empty()
                    || !matches!(id.len(), 16 | 40 | 64)
                    || !id.bytes().all(|b| b.is_ascii_hexdigit())
                    || !pins.signing.as_str().ends_with(&id)
                    || !escaped(&f[1..].join(" "))
                {
                    return Err(StatusError);
                }
                good = true;
            }
            "VALIDSIG" if f.len() == 10 => {
                if !new_signature || !good {
                    return Err(StatusError);
                }
                unique(&mut valid, valid_signature(&f, pins)?)?;
            }
            _ => return Err(StatusError),
        }
    }
    if !new_signature
        || !good
        || created.public_key_algorithm == 0
        || created.digest_algorithm == 0
        || signature_id.is_some_and(|id| id != created.created_at)
        || valid.as_ref() != Some(created)
    {
        return Err(StatusError);
    }
    Ok(())
}
