//! Synthetic backend tests; these do not claim cryptographic verification.
#![cfg(target_os = "linux")]

use std::{
    fs::{self, File},
    io::Read,
    path::PathBuf,
    sync::{Arc, Barrier},
};
use vaelpack_gpg::{
    Fingerprint, Pins,
    orchestrate::{Backend, BackendError, Captured, Signed, Verified, sign_and_publish},
};

const SIGN: &str = "[GNUPG:] BEGIN_SIGNING H8\n[GNUPG:] SIG_CREATED D 22 8 00 1700000000 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n";
const VERIFY: &str = "[GNUPG:] NEWSIG\n[GNUPG:] GOODSIG AAAAAAAAAAAAAAAA Test\n[GNUPG:] VALIDSIG AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA 2023-11-14 1700000000 0 4 0 22 8 00 BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB\n";

fn pins() -> Pins {
    Pins {
        signing: Fingerprint::parse(&"A".repeat(40)).unwrap(),
        primary: Fingerprint::parse(&"B".repeat(40)).unwrap(),
    }
}

fn capture(bytes: &[u8], complete: bool) -> Captured {
    Captured {
        bytes: bytes.to_vec(),
        complete,
    }
}

#[derive(Default, PartialEq, Eq)]
enum Fault {
    #[default]
    None,
    SignFailure,
    VerifyFailure,
    IncompleteSign,
    IncompleteSignature,
    IncompleteVerify,
}

struct Fake {
    seen: Vec<u8>,
    source: Option<PathBuf>,
    barrier: Option<Arc<Barrier>>,
    fault: Fault,
    signature_len: usize,
    calls: usize,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            seen: Vec::new(),
            source: None,
            barrier: None,
            fault: Fault::None,
            signature_len: 3,
            calls: 0,
        }
    }
}

impl Backend for Fake {
    fn sign(&mut self, mut input: File) -> Result<Signed, BackendError> {
        assert_eq!(self.calls, 0);
        self.calls += 1;
        input.read_to_end(&mut self.seen).unwrap();
        if let Some(source) = &self.source {
            fs::write(source, b"changed").unwrap();
        }
        Ok(Signed {
            success: self.fault != Fault::SignFailure,
            status: capture(SIGN.as_bytes(), self.fault != Fault::IncompleteSign),
            signature: capture(
                &vec![b's'; self.signature_len],
                self.fault != Fault::IncompleteSignature,
            ),
        })
    }

    fn verify(&mut self, mut input: File, signature: &[u8]) -> Result<Verified, BackendError> {
        assert_eq!(self.calls, 1);
        self.calls += 1;
        let mut verify = Vec::new();
        input.read_to_end(&mut verify).unwrap();
        assert_eq!(verify, self.seen);
        assert_eq!(signature, vec![b's'; self.signature_len]);
        if let Some(barrier) = &self.barrier {
            barrier.wait();
        }
        Ok(Verified {
            success: self.fault != Fault::VerifyFailure,
            status: capture(VERIFY.as_bytes(), self.fault != Fault::IncompleteVerify),
        })
    }
}

#[test]
fn mutation_does_not_change_the_signed_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let output = dir.path().join("signature");
    fs::write(&source, b"original").unwrap();
    let mut backend = Fake {
        source: Some(source.clone()),
        ..Fake::default()
    };
    sign_and_publish(&mut backend, &source, dir.path(), &output, &pins(), 8).unwrap();
    assert_eq!(backend.calls, 2);
    assert_eq!(backend.seen, b"original");
    assert_eq!(fs::read(source).unwrap(), b"changed");
    assert_eq!(fs::read(output).unwrap(), b"sss");
}

#[test]
fn rejects_failures_and_never_creates_output() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let output = dir.path().join("signature");
    fs::write(&source, b"data").unwrap();
    let fakes = [
        Fake {
            fault: Fault::SignFailure,
            ..Fake::default()
        },
        Fake {
            fault: Fault::VerifyFailure,
            ..Fake::default()
        },
        Fake {
            fault: Fault::IncompleteSign,
            ..Fake::default()
        },
        Fake {
            fault: Fault::IncompleteSignature,
            ..Fake::default()
        },
        Fake {
            fault: Fault::IncompleteVerify,
            ..Fake::default()
        },
        Fake {
            signature_len: 0,
            ..Fake::default()
        },
        Fake {
            signature_len: vaelpack_gpg::runner::MAX_SIGNATURE_BYTES + 1,
            ..Fake::default()
        },
    ];
    for mut backend in fakes {
        assert!(sign_and_publish(&mut backend, &source, dir.path(), &output, &pins(), 4).is_err());
        assert!(!output.exists());
    }
    let mut wrong = pins();
    wrong.primary = Fingerprint::parse(&"C".repeat(40)).unwrap();
    assert!(
        sign_and_publish(
            &mut Fake::default(),
            &source,
            dir.path(),
            &output,
            &wrong,
            4
        )
        .is_err()
    );
    assert!(!output.exists());
    assert!(
        sign_and_publish(
            &mut Fake::default(),
            &source,
            dir.path(),
            &output,
            &pins(),
            3
        )
        .is_err()
    );
}

#[test]
fn existing_output_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let output = dir.path().join("signature");
    fs::write(&source, b"data").unwrap();
    fs::write(&output, b"existing").unwrap();
    assert!(
        sign_and_publish(
            &mut Fake::default(),
            &source,
            dir.path(),
            &output,
            &pins(),
            4
        )
        .is_err()
    );
    assert_eq!(fs::read(output).unwrap(), b"existing");
}

#[test]
fn concurrent_creators_cannot_replace_the_winner() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let output = dir.path().join("signature");
    fs::write(&source, b"data").unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let source = source.clone();
            let output = output.clone();
            let scratch = dir.path().to_owned();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let mut backend = Fake {
                    barrier: Some(barrier),
                    ..Fake::default()
                };
                sign_and_publish(&mut backend, &source, &scratch, &output, &pins(), 4).is_ok()
            })
        })
        .collect();
    assert_eq!(
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(|result| *result)
            .count(),
        1
    );
    assert_eq!(fs::read(output).unwrap(), b"sss");
}
