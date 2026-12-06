//! Explicit native `GnuPG` subkey-status compatibility lane.

#[test]
#[ignore = "requires Linux, VPACK_TEST_GPG and VPACK_TEST_GPGCONF; run in an isolated network namespace"]
fn gpg_subkey_status_native() {
    #[cfg(not(target_os = "linux"))]
    panic!("native GPG status lane requires Linux");
    #[cfg(target_os = "linux")]
    native::run();
}

#[cfg(target_os = "linux")]
mod native {
    use std::{
        ffi::OsString,
        fs::{self, File},
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        process::{Command, Output},
        time::Duration,
    };
    use vaelpack_gpg::{
        Capture, Fingerprint, Pins,
        gpg_backend::GpgBackend,
        orchestrate::{Backend, BackendError, Signed, Verified, sign_and_publish},
        validate,
    };

    struct TestHome {
        dir: tempfile::TempDir,
        gpgconf: PathBuf,
    }

    impl TestHome {
        fn command(&self, executable: &Path) -> Command {
            let mut command = Command::new(executable);
            command
                .env_clear()
                .env("HOME", self.dir.path())
                .env("GNUPGHOME", self.dir.path());
            command
        }

        fn conf(&self, args: &[&str]) -> Output {
            self.command(&self.gpgconf)
                .arg("--homedir")
                .arg(self.dir.path())
                .args(args)
                .output()
                .expect("cannot run test gpgconf")
        }

        fn gpg(&self, executable: &Path, args: &[OsString]) -> Output {
            self.command(executable)
                .arg("--no-options")
                .arg("--homedir")
                .arg(self.dir.path())
                .args(args)
                .output()
                .expect("cannot run test gpg")
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = self.conf(&["--kill", "gpg-agent"]);
        }
    }

    fn binary(name: &str) -> PathBuf {
        let value = std::env::var_os(name).expect("explicit test executable required");
        let path = PathBuf::from(value);
        assert!(
            path.is_absolute() && path.is_file(),
            "invalid test executable"
        );
        path
    }

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn success(output: &Output) {
        assert!(output.status.success(), "test GPG process failed");
    }

    fn generate_keys(home: &TestHome, gpg: &Path) -> (String, String) {
        success(&home.conf(&["--launch", "gpg-agent"]));
        success(&home.gpg(
            gpg,
            &args(&[
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
                "--quick-generate-key",
                "Disposable Test <test@example.invalid>",
                "ed25519",
                "cert",
                "0",
            ]),
        ));
        let list_args = args(&[
            "--batch",
            "--with-colons",
            "--fingerprint",
            "--fingerprint",
            "--list-keys",
        ]);
        let initial = home.gpg(gpg, &list_args);
        success(&initial);
        let primary = fingerprints(&initial.stdout)[0].clone();
        let mut add = args(&[
            "--batch",
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-add-key",
        ]);
        add.push(primary.clone().into());
        add.extend(args(&["ed25519", "sign", "0"]));
        success(&home.gpg(gpg, &add));
        let listed = home.gpg(gpg, &list_args);
        success(&listed);
        let fingerprints = fingerprints(&listed.stdout);
        assert_eq!(fingerprints.len(), 2);
        assert_eq!(fingerprints[0], primary);
        let signing = fingerprints[1].clone();
        assert_ne!(signing, primary);
        (primary, signing)
    }

    pub(super) fn run() {
        let gpg = binary("VPACK_TEST_GPG");
        let home = TestHome {
            dir: tempfile::tempdir().expect("cannot create disposable home"),
            gpgconf: binary("VPACK_TEST_GPGCONF"),
        };
        fs::set_permissions(home.dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (primary, signing) = generate_keys(&home, &gpg);
        let input = home.dir.path().join("input");
        let signature = home.dir.path().join("signature");
        fs::write(&input, b"synthetic public fixture").unwrap();
        let mut common = args(&["--no-default-keyring", "--keyring"]);
        common.push(home.dir.path().join("pubring.kbx").into_os_string());
        common.extend(args(&[
            "--no-autostart",
            "--batch",
            "--no-tty",
            "--pinentry-mode",
            "error",
            "--disable-dirmngr",
            "--no-auto-key-retrieve",
            "--no-auto-key-locate",
        ]));
        let mut sign = common.clone();
        sign.extend(args(&["--status-fd", "2", "--local-user"]));
        sign.push(format!("{signing}!").into());
        sign.extend(args(&["--output", "-", "--detach-sign"]));
        sign.push(input.as_os_str().to_owned());
        let signed = home.gpg(&gpg, &sign);
        success(&signed);
        assert!(signed.stdout.len() > 1);
        fs::write(&signature, &signed.stdout).unwrap();
        let mut verify = common;
        verify.extend(args(&["--status-fd", "1", "--verify"]));
        verify.push(signature.into_os_string());
        verify.push(input.as_os_str().to_owned());
        let verified = home.gpg(&gpg, &verify);
        success(&verified);
        assert_eq!(
            verified
                .stdout
                .split(|b| *b == b'\n')
                .filter(|line| line.starts_with(b"[GNUPG:] KEY_CONSIDERED "))
                .count(),
            2,
            "expected the observed GPG subkey lookup sequence"
        );
        let pins = Pins {
            signing: Fingerprint::parse(&signing).unwrap(),
            primary: Fingerprint::parse(&primary).unwrap(),
        };
        let result = validate(
            Capture {
                bytes: &signed.stderr,
                complete: true,
            },
            Capture {
                bytes: &verified.stdout,
                complete: true,
            },
            &pins,
        );
        if result.is_err() {
            let redact = |bytes: &[u8]| {
                String::from_utf8_lossy(bytes)
                    .replace(&primary, "<PRIMARY>")
                    .replace(&signing, "<SIGNING>")
            };
            panic!(
                "disposable statuses rejected: sign={} verify={}",
                redact(&signed.stderr),
                redact(&verified.stdout)
            );
        }
        orchestration(&home, &gpg, &input, &pins);
    }

    struct Tampered(GpgBackend);

    impl Backend for Tampered {
        fn sign(&mut self, input: File) -> Result<Signed, BackendError> {
            let mut signed = self.0.sign(input)?;
            signed.signature.bytes[0] ^= 1;
            Ok(signed)
        }

        fn verify(&mut self, input: File, signature: &[u8]) -> Result<Verified, BackendError> {
            self.0.verify(input, signature)
        }
    }

    fn orchestration(home: &TestHome, gpg: &Path, input: &Path, pins: &Pins) {
        let scratch = home.dir.path().join("scratch");
        fs::create_dir(&scratch).unwrap();
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).unwrap();
        let backend = || {
            GpgBackend::new(
                gpg,
                home.dir.path(),
                &scratch,
                pins.signing.clone(),
                Duration::from_secs(5),
            )
            .expect("valid explicit backend")
        };
        let output = home.dir.path().join("output.sig");
        sign_and_publish(&mut backend(), input, &scratch, &output, pins, 1024)
            .expect("real detached signing failed");
        let existing = fs::read(&output).unwrap();
        assert!(existing.len() > 1);
        assert!(sign_and_publish(&mut backend(), input, &scratch, &output, pins, 1024).is_err());
        assert_eq!(fs::read(&output).unwrap(), existing);

        let bad_output = home.dir.path().join("bad.sig");
        let wrong = Pins {
            signing: pins.signing.clone(),
            primary: Fingerprint::parse(&"0".repeat(40)).unwrap(),
        };
        assert!(
            sign_and_publish(&mut backend(), input, &scratch, &bad_output, &wrong, 1024).is_err()
        );
        assert!(!bad_output.exists());
        assert!(
            sign_and_publish(
                &mut Tampered(backend()),
                input,
                &scratch,
                &bad_output,
                pins,
                1024
            )
            .is_err()
        );
        assert!(!bad_output.exists());

        success(&home.conf(&["--kill", "gpg-agent"]));
        assert!(
            sign_and_publish(&mut backend(), input, &scratch, &bad_output, pins, 1024).is_err()
        );
        assert!(!bad_output.exists());
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
    }

    fn fingerprints(colons: &[u8]) -> Vec<String> {
        std::str::from_utf8(colons)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let fields: Vec<_> = line.split(':').collect();
                (fields.first() == Some(&"fpr")).then(|| fields.get(9).unwrap().to_string())
            })
            .collect()
    }
}
