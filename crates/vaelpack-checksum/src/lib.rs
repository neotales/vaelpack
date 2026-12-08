//! Hashing for release artifacts.
use sha2::Digest;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Checksum failures with their original causes.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Unsupported algorithm.
    #[error("checksum algorithm {algorithm} is not implemented")]
    Unsupported {
        /// Algorithm name.
        algorithm: String,
    },
    /// Input could not be read.
    #[error("cannot read checksum input: {name}")]
    Io {
        /// Filename safe for display.
        name: String,
        /// Original path.
        path: PathBuf,
        /// Original error.
        #[source]
        source: std::io::Error,
    },
}
/// Returns the checksum filename for a supported algorithm.
/// Names are lowercase: `sha1`, `sha256`, `sha384`, `sha512`, `sha3-256`,
/// `sha3-512`, `blake2b`, `blake2s`, and `blake3`.
///
/// # Errors
/// Returns an error for an unknown algorithm.
pub fn filename(algorithm: &str) -> Result<&'static str, Error> {
    match algorithm {
        "sha1" => Ok("SHA1SUMS"),
        "sha256" => Ok("SHA256SUMS"),
        "sha384" => Ok("SHA384SUMS"),
        "sha512" => Ok("SHA512SUMS"),
        "sha3-256" => Ok("SHA3-256SUMS"),
        "sha3-512" => Ok("SHA3-512SUMS"),
        "blake2b" => Ok("BLAKE2B-SUMS"),
        "blake2s" => Ok("BLAKE2S-SUMS"),
        "blake3" => Ok("BLAKE3SUMS"),
        _ => Err(Error::Unsupported {
            algorithm: algorithm.into(),
        }),
    }
}
/// Hashes a file using a supported algorithm, returning lowercase hexadecimal.
///
/// Reads use bounded memory. Concurrent modification can produce a mixed digest;
/// callers requiring a snapshot must ensure the file is stable.
/// Symlinks are followed. Opening a FIFO may block, and reading an unbounded
/// special device may run indefinitely. Callers must provide trusted, finite
/// input; this function does not enforce those conditions.
///
/// # Errors
/// Returns an error if the algorithm is unknown or opening or reading the file fails.
/// An I/O error retains the original path and underlying error.
pub fn hash(algorithm: &str, path: &Path) -> Result<String, Error> {
    filename(algorithm)?;
    let io_error = |source| Error::Io {
        name: path
            .file_name()
            .map_or_else(|| "<file>".into(), |n| n.to_string_lossy().into_owned()),
        path: path.to_owned(),
        source,
    };
    let mut file = std::fs::File::open(path).map_err(&io_error)?;
    hash_reader(algorithm, &mut file).map_err(io_error)
}

// The algorithm has already been validated by filename.
fn hash_reader(algorithm: &str, reader: &mut impl Read) -> std::io::Result<String> {
    macro_rules! digest {
        ($ty:ty) => {{
            let mut hasher = <$ty>::new();
            read_chunks(reader, |bytes| hasher.update(bytes))?;
            hex_lower(&hasher.finalize())
        }};
    }
    Ok(match algorithm {
        "sha1" => digest!(sha1::Sha1),
        "sha256" => digest!(sha2::Sha256),
        "sha384" => digest!(sha2::Sha384),
        "sha512" => digest!(sha2::Sha512),
        "sha3-256" => digest!(sha3::Sha3_256),
        "sha3-512" => digest!(sha3::Sha3_512),
        "blake2b" => digest!(blake2::Blake2b512),
        "blake2s" => digest!(blake2::Blake2s256),
        "blake3" => {
            let mut hasher = blake3::Hasher::new();
            read_chunks(reader, |bytes| {
                hasher.update(bytes);
            })?;
            hasher.finalize().to_hex().to_string()
        }
        _ => unreachable!("algorithm was validated"),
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

fn read_chunks(reader: &mut impl Read, mut update: impl FnMut(&[u8])) -> std::io::Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => update(&buffer[..n]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BoundedReader {
        position: usize,
        reads: usize,
    }

    impl Read for BoundedReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if buffer.len() > 64 * 1024 {
                return Err(std::io::Error::other("read request exceeds limit"));
            }
            self.reads += 1;
            let count = buffer.len().min(102_400 - self.position);
            for (index, byte) in buffer[..count].iter_mut().enumerate() {
                *byte = u8::try_from((self.position + index) % 251).unwrap();
            }
            self.position += count;
            Ok(count)
        }
    }

    // Exact checksum and bounded-read assertions exercise a critical hot path.
    #[test]
    fn hashes_multiple_bounded_reads_against_independent_vectors() {
        for (algorithm, expected) in [
            // Independently generated with Python hashlib.
            (
                "sha256",
                "74588b7f0bcc354ac14d9cf199fa3a20c05f0c7293b9075b2f2e146e718de800",
            ),
            // BLAKE3 team published test_vectors.json, input_len 102400.
            (
                "blake3",
                "bc3e3d41a1146b069abffad3c0d44860cf664390afce4d9661f7902e7943e085",
            ),
        ] {
            let mut reader = BoundedReader {
                position: 0,
                reads: 0,
            };
            assert_eq!(hash_reader(algorithm, &mut reader).unwrap(), expected);
            assert_eq!(reader.position, 102_400);
            assert!(reader.reads >= 3);
        }
    }
}
