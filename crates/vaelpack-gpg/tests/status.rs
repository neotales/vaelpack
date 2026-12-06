//! Synthetic documented `GnuPG` status records, without keys or processes.
use vaelpack_gpg::{Capture, Fingerprint, MAX_STATUS_BYTES, Pins, validate};

#[test]
fn safe_io_discards_context_and_nested_sources() {
    use std::error::Error as _;
    let unsafe_error = std::io::Error::other("SYNTHETIC_SECRET_PATH");
    let safe = vaelpack_gpg::SafeIo::from(unsafe_error);
    assert!(safe.to_string().contains("Other"));
    assert!(!safe.to_string().contains("SYNTHETIC_SECRET_PATH"));
    assert!(!format!("{safe:?}").contains("SYNTHETIC_SECRET_PATH"));
    assert!(safe.source().is_none());
    let safe_os = vaelpack_gpg::SafeIo::from(std::io::Error::from_raw_os_error(2));
    assert!(safe_os.to_string().contains("NotFound"));
    assert!(safe_os.to_string().contains("OS code 2"));
}

const SIGNING: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const PRIMARY: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
const SIGN: &str = "[GNUPG:] KEY_CONSIDERED BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB 2\n\
[GNUPG:] BEGIN_SIGNING H8\n\
[GNUPG:] SIG_CREATED D 22 8 00 1700000000 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n";
const VERIFY: &str = "[GNUPG:] NEWSIG\n\
[GNUPG:] KEY_CONSIDERED BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB 0\n\
[GNUPG:] SIG_ID example 2023-11-14 1700000000\n\
[GNUPG:] GOODSIG AAAAAAAAAAAAAAAA Test User\n\
[GNUPG:] VALIDSIG AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA 2023-11-14 1700000000 0 4 0 22 8 00 BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB\n\
[GNUPG:] TRUST_UNDEFINED 0 pgp\n";

fn pins() -> Pins {
    Pins {
        signing: Fingerprint::parse(SIGNING).unwrap(),
        primary: Fingerprint::parse(PRIMARY).unwrap(),
    }
}

fn check(sign: &str, verify: &str) -> bool {
    validate(
        Capture {
            bytes: sign.as_bytes(),
            complete: true,
        },
        Capture {
            bytes: verify.as_bytes(),
            complete: true,
        },
        &pins(),
    )
    .is_ok()
}

#[test]
fn accepts_documented_detached_status_and_pins() {
    assert!(check(SIGN, VERIFY));
    assert_eq!(
        Fingerprint::parse(&"a".repeat(64)).unwrap().as_str(),
        "A".repeat(64)
    );
    for invalid in ["", "1234", &"x".repeat(40), &"a".repeat(41)] {
        assert!(Fingerprint::parse(invalid).is_err());
    }
}

#[test]
fn rejects_missing_duplicate_conflicting_and_unpinned_records() {
    assert!(!check("", VERIFY));
    assert!(!check(SIGN, ""));
    assert!(!check(&SIGN.repeat(2), VERIFY));
    assert!(!check(SIGN, &VERIFY.repeat(2)));
    assert!(!check(&SIGN.replace(SIGNING, PRIMARY), VERIFY));
    assert!(!check(SIGN, &VERIFY.replace(PRIMARY, SIGNING)));
    assert!(!check(SIGN, &VERIFY.replace("1700000000", "1700000001")));
    assert!(!check(SIGN, &VERIFY.replace("22 8 00", "22 9 00")));
    assert!(!check(
        SIGN,
        &VERIFY.replace("GOODSIG AAAAAAAAAAAAAAAA", "GOODSIG BBBBBBBBBBBBBBBB")
    ));
    assert!(!check(SIGN, &VERIFY.replace("[GNUPG:] NEWSIG\n", "")));
    assert!(!check(
        SIGN,
        &VERIFY.replace("[GNUPG:] GOODSIG", "[GNUPG:] BADSIG")
    ));
}

#[test]
fn rejects_bad_expired_revoked_unknown_and_malformed_status() {
    for keyword in [
        "BADSIG",
        "ERRSIG",
        "EXPSIG",
        "EXPKEYSIG",
        "REVKEYSIG",
        "KEYEXPIRED",
        "SIGEXPIRED",
        "KEYREVOKED",
        "FAILURE",
        "ERROR",
        "UNKNOWN",
    ] {
        assert!(
            !check(SIGN, &format!("{VERIFY}[GNUPG:] {keyword} 1\n")),
            "{keyword}"
        );
    }
    for sign in [
        SIGN.replace("SIG_CREATED D", "SIG_CREATED S"),
        SIGN.replace("22 8 00", "22 8 01"),
        SIGN.replace("1700000000", "20231114T000000"),
        SIGN.replace("[GNUPG:]", "GNUPG:"),
        SIGN.trim_end().to_owned(),
    ] {
        assert!(!check(&sign, VERIFY));
    }
    assert!(!check(SIGN, &VERIFY.replace("2023-11-14", "invalid")));
    assert!(!check(SIGN, &VERIFY.replace(" 0 4 0 22", " 0 4 x 22")));
    assert!(!check(
        SIGN,
        &VERIFY.replace(&format!(" {PRIMARY}\n"), "\n")
    ));
}

#[test]
fn rejects_incomplete_oversized_non_utf8_and_unterminated_capture() {
    for capture in [
        Capture {
            bytes: SIGN.as_bytes(),
            complete: false,
        },
        Capture {
            bytes: &vec![b'x'; MAX_STATUS_BYTES + 1],
            complete: true,
        },
        Capture {
            bytes: b"\xff\n",
            complete: true,
        },
        Capture {
            bytes: b"[GNUPG:] SIG_CREATED",
            complete: true,
        },
    ] {
        assert!(
            validate(
                capture,
                Capture {
                    bytes: VERIFY.as_bytes(),
                    complete: true
                },
                &pins()
            )
            .is_err()
        );
    }
    assert!(
        validate(
            Capture {
                bytes: SIGN.as_bytes(),
                complete: true
            },
            Capture {
                bytes: VERIFY.as_bytes(),
                complete: false
            },
            &pins()
        )
        .is_err()
    );
}

#[test]
fn rejects_malformed_repeated_and_out_of_order_known_records() {
    for sign in [
        SIGN.replace("KEY_CONSIDERED", "KEY_CONSIDERED nonsense"),
        SIGN.replace(" 2\n", " nope\n"),
        SIGN.replace(" 2\n", " 4\n"),
        SIGN.replace("BEGIN_SIGNING H8", "BEGIN_SIGNING rubbish"),
        SIGN.replace("BEGIN_SIGNING H8", "BEGIN_SIGNING H9"),
        SIGN.replace("BEGIN_SIGNING H8", "BEGIN_SIGNING H8 extra"),
        SIGN.replace(
            "BEGIN_SIGNING H8",
            "BEGIN_SIGNING H8\n[GNUPG:] BEGIN_SIGNING H8",
        ),
        SIGN.replace(&format!("{SIGNING}\n"), &format!("{SIGNING} extra\n")),
    ] {
        assert!(!check(&sign, VERIFY), "{sign}");
    }
    for verify in [
        VERIFY.replace("NEWSIG\n", "NEWSIG a b\n"),
        VERIFY.replace("NEWSIG\n", "NEWSIG %xx\n"),
        VERIFY.replace("TRUST_UNDEFINED 0 pgp", "TRUST_NEVER nonsense"),
        VERIFY.replace("TRUST_UNDEFINED 0 pgp", "TRUST_UNDEFINED 0 nonsense"),
        VERIFY.replace("TRUST_UNDEFINED 0 pgp", "TRUST_UNDEFINED 0 pgp x extra"),
        VERIFY.replace(
            "TRUST_UNDEFINED 0 pgp",
            "TRUST_UNDEFINED 0 pgp\n[GNUPG:] TRUST_NEVER 0",
        ),
        VERIFY.replace("SIG_ID example", "SIG_ID ex=ample"),
        VERIFY.replace(
            "SIG_ID example 2023-11-14 1700000000",
            "SIG_ID example 2023-11-14 1",
        ),
        VERIFY.replace("SIG_ID example", "SIG_ID example\n[GNUPG:] SIG_ID example"),
        VERIFY.replace(
            &format!("{PRIMARY}\n[GNUPG:] TRUST"),
            &format!("{PRIMARY} extra\n[GNUPG:] TRUST"),
        ),
        VERIFY.replace("GOODSIG AAAAAAAAAAAAAAAA", "GOODSIG AAAAAAAAAAAAAAAA %xx"),
        VERIFY.replace("KEY_CONSIDERED", "KEY_CONSIDERED nonsense"),
    ] {
        assert!(!check(SIGN, &verify), "{verify}");
    }
}

#[test]
fn accepts_only_the_observed_two_lookup_sequence_for_the_pinned_primary() {
    let considered = format!("[GNUPG:] KEY_CONSIDERED {PRIMARY} 0\n");
    let actual = VERIFY.replace(
        "[GNUPG:] TRUST_UNDEFINED",
        &format!("{considered}[GNUPG:] TRUST_UNDEFINED"),
    );
    assert!(check(SIGN, &actual));
    assert!(!check(
        SIGN,
        &actual.replace(
            &format!("{considered}[GNUPG:] TRUST_UNDEFINED"),
            &format!("{considered}{considered}[GNUPG:] TRUST_UNDEFINED")
        )
    ));
    assert!(!check(
        SIGN,
        &actual.replace(
            &format!("{considered}[GNUPG:] TRUST_UNDEFINED"),
            &format!("[GNUPG:] KEY_CONSIDERED {SIGNING} 0\n[GNUPG:] TRUST_UNDEFINED")
        )
    ));
    assert!(!check(SIGN, &actual.replacen(&considered, "", 1)));
    assert!(!check(
        SIGN,
        &actual.replace(
            &format!("{considered}[GNUPG:] TRUST_UNDEFINED"),
            "[GNUPG:] KEY_CONSIDERED bad 0\n[GNUPG:] TRUST_UNDEFINED"
        )
    ));
    assert!(!check(
        SIGN,
        &actual.replace(
            &format!("{considered}[GNUPG:] TRUST_UNDEFINED"),
            &format!("[GNUPG:] KEY_CONSIDERED {PRIMARY} 4\n[GNUPG:] TRUST_UNDEFINED")
        )
    ));
    let moved = VERIFY.replace(&considered, "");
    assert!(!check(
        SIGN,
        &moved.replace(
            "[GNUPG:] GOODSIG",
            &format!("{considered}{considered}[GNUPG:] GOODSIG")
        )
    ));
    assert!(!check(SIGN, &format!("{VERIFY}{considered}")));
}
