//! Standalone signing CLI tests. Native key material is disposable and isolated.
use std::process::Command;

#[test]
fn sign_help_and_missing_options_are_explicit() {
    let binary = env!("CARGO_BIN_EXE_vpack");
    let help = Command::new(binary)
        .args(["sign", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for term in [
        "caller must start",
        "1073741824",
        "mixed snapshot",
        "trust verification",
        "agent",
    ] {
        assert!(text.contains(term), "{term}");
    }
    let failed = Command::new(binary).arg("sign").output().unwrap();
    assert!(!failed.status.success());
}

#[test]
#[ignore = "requires Linux, VPACK_TEST_GPG and VPACK_TEST_GPGCONF; run in an isolated network namespace"]
fn gpg_sign_cli_native() {
    #[cfg(not(target_os = "linux"))]
    panic!("native GPG CLI lane requires Linux");
    #[cfg(target_os = "linux")]
    native::run();
}

#[cfg(target_os = "linux")]
#[test]
fn fake_gpg_failures_are_categorized_and_redacted() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("SYNTHETIC_SENSITIVE_TOKEN");
    fs::create_dir(&dir).unwrap();
    let home = dir.join("home");
    let scratch = dir.join("scratch");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&scratch).unwrap();
    fs::write(home.join("pubring.kbx"), b"synthetic").unwrap();
    let input = dir.join("input");
    let output = dir.join("output");
    fs::write(&input, b"synthetic").unwrap();
    let executable = dir.join("fake-gpg");
    let signing = "A".repeat(40);
    let primary = "B".repeat(40);
    let run = |path: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .env_clear()
            .arg("sign")
            .arg("--gpg")
            .arg(path)
            .arg("--homedir")
            .arg(&home)
            .arg("--scratch")
            .arg(&scratch)
            .args([
                "--signing-fingerprint",
                &signing,
                "--primary-fingerprint",
                &primary,
            ])
            .arg("--input")
            .arg(&input)
            .arg("--output")
            .arg(&output)
            .args(["--max-bytes", "64", "--timeout-seconds", "1"])
            .output()
            .unwrap()
    };
    let check = |result: std::process::Output, message: &str| {
        assert!(!result.status.success());
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert!(stderr.contains(message), "{stderr}");
        assert!(!stderr.contains("SYNTHETIC_SENSITIVE_TOKEN"));
        assert!(!stderr.contains(&signing));
        assert!(!stderr.contains(&primary));
        assert!(!output.exists());
    };
    check(
        run(&dir.join("missing")),
        "invalid signing backend configuration",
    );
    fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o600)).unwrap();
    check(run(&executable), "cannot start signing child");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        &executable,
        "#!/bin/sh\nprintf SYNTHETIC_SENSITIVE_TOKEN >&2\nexit 7\n",
    )
    .unwrap();
    check(run(&executable), "signing or verification child failed");
    fs::write(&executable, "#!/bin/sh\nexec /usr/bin/sleep 10\n").unwrap();
    check(run(&executable), "caller-managed agent may continue");
    fs::write(
        &executable,
        "#!/bin/sh\n/usr/bin/head -c 70000 /dev/zero\nexit 0\n",
    )
    .unwrap();
    check(run(&executable), "capture incomplete or oversized");
    let script = "#!/bin/sh\ncase \" $* \" in\n*' --detach-sign '*) printf sig; printf '[GNUPG:] BEGIN_SIGNING H8\\n[GNUPG:] SIG_CREATED D 22 8 00 1700000000 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\\n' >&2;;\n*) printf '[GNUPG:] NEWSIG\\n[GNUPG:] GOODSIG AAAAAAAAAAAAAAAA Synthetic\\n[GNUPG:] VALIDSIG AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA 2023-11-14 1700000000 0 4 0 22 8 00 CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC\\n';;\nesac\n";
    fs::write(&executable, script).unwrap();
    check(
        run(&executable),
        "signature status or fingerprint pins rejected",
    );
}

#[cfg(target_os = "linux")]
fn assert_safe_io_diagnostic(output: &std::process::Output, category: &str) {
    assert!(!output.status.success());
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains(category), "{diagnostic}");
    assert!(diagnostic.contains("I/O error ("), "{diagnostic}");
    for forbidden in [
        "SYNTHETIC_SECRET_SCRATCH",
        "SYNTHETIC_SECRET_OUTPUT",
        "SYNTHETIC_FAKE_GPG_OUTPUT",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
    ] {
        assert!(!diagnostic.contains(forbidden), "{diagnostic}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn temporary_signature_failure_does_not_expose_scratch_path() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::Path,
    };
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let scratch = dir.path().join("SYNTHETIC_SECRET_SCRATCH");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&scratch).unwrap();
    fs::write(home.join("pubring.kbx"), b"synthetic").unwrap();
    let input = dir.path().join("input");
    let output = dir.path().join("output");
    let fake = dir.path().join("fake-gpg");
    let invoked = dir.path().join("invoked");
    fs::write(&input, b"synthetic").unwrap();
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\n/usr/bin/touch '{}'\n/usr/bin/rmdir '{}'\nprintf sig\nprintf '[GNUPG:] BEGIN_SIGNING H8\\n[GNUPG:] SIG_CREATED D 22 8 00 1700000000 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\\n[GNUPG:] SYNTHETIC_FAKE_GPG_OUTPUT\\n' >&2\n",
            invoked.display(), scratch.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |destination: &Path| {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .env_clear()
            .arg("sign")
            .arg("--gpg")
            .arg(&fake)
            .arg("--homedir")
            .arg(&home)
            .arg("--scratch")
            .arg(&scratch)
            .args([
                "--signing-fingerprint",
                &"A".repeat(40),
                "--primary-fingerprint",
                &"B".repeat(40),
            ])
            .arg("--input")
            .arg(&input)
            .arg("--output")
            .arg(destination)
            .output()
            .unwrap()
    };
    let result = run(&output);
    assert_safe_io_diagnostic(&result, "cannot prepare temporary signature");
    assert!(String::from_utf8_lossy(&result.stderr).contains("NotFound"));
    assert!(invoked.exists());
    assert!(!output.exists());

    // Snapshot failure occurs before GPG; assert the fixture was not invoked.
    fs::remove_file(&invoked).unwrap();
    symlink("/proc", &scratch).unwrap();
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\n/usr/bin/touch '{}'\nprintf SYNTHETIC_FAKE_GPG_OUTPUT >&2\nexit 17\n",
            invoked.display()
        ),
    )
    .unwrap();
    let result = run(&output);
    assert_safe_io_diagnostic(&result, "cannot prepare snapshot");
    assert!(!invoked.exists());
    assert!(!output.exists());

    // An output tempfile error after successful mocked verification is redacted.
    fs::remove_file(&scratch).unwrap();
    fs::create_dir(&scratch).unwrap();
    let script = format!(
        "#!/bin/sh\n/usr/bin/touch '{}'\ncase \" $* \" in\n*' --detach-sign '*) printf sig; printf '[GNUPG:] BEGIN_SIGNING H8\\n[GNUPG:] SIG_CREATED D 22 8 00 1700000000 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\\n' >&2;;\n*) printf '[GNUPG:] NEWSIG\\n[GNUPG:] GOODSIG AAAAAAAAAAAAAAAA SYNTHETIC_FAKE_GPG_OUTPUT\\n[GNUPG:] VALIDSIG AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA 2023-11-14 1700000000 0 4 0 22 8 00 BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB\\n';;\nesac\n",
        invoked.display()
    );
    fs::write(&fake, script).unwrap();
    let missing = dir
        .path()
        .join("SYNTHETIC_SECRET_OUTPUT")
        .join("output.sig");
    let result = run(&missing);
    assert_safe_io_diagnostic(&result, "cannot publish signature without overwriting");
    assert!(String::from_utf8_lossy(&result.stderr).contains("NotFound"));
    assert!(invoked.exists());
    assert!(!missing.exists());
}

#[cfg(target_os = "linux")]
mod native {
    use std::{
        ffi::OsString,
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::{Path, PathBuf},
        process::{Command, Output},
    };

    struct TestHome {
        home: tempfile::TempDir,
        gpg: PathBuf,
        gpgconf: PathBuf,
    }
    impl TestHome {
        fn command(&self, executable: &Path) -> Command {
            let mut cmd = Command::new(executable);
            cmd.env_clear()
                .env("HOME", self.home.path())
                .env("GNUPGHOME", self.home.path());
            cmd
        }
        fn gpg(&self, args: &[OsString]) -> Output {
            self.command(&self.gpg)
                .arg("--no-options")
                .arg("--homedir")
                .arg(self.home.path())
                .args(args)
                .output()
                .unwrap()
        }
        fn conf(&self, args: &[&str]) -> Output {
            self.command(&self.gpgconf)
                .arg("--homedir")
                .arg(self.home.path())
                .args(args)
                .output()
                .unwrap()
        }
    }
    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = self.conf(&["--kill", "gpg-agent"]);
        }
    }
    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }
    fn binary(name: &str) -> PathBuf {
        let p = PathBuf::from(std::env::var_os(name).expect("explicit test executable required"));
        assert!(p.is_absolute() && p.is_file());
        p
    }
    fn success(output: &Output) {
        assert!(output.status.success(), "disposable GPG command failed");
    }
    fn public_fingerprints(output: &Output) -> Vec<String> {
        success(output);
        std::str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let fields: Vec<_> = line.split(':').collect();
                (fields.first() == Some(&"fpr")).then(|| fields[9].to_owned())
            })
            .collect()
    }
    fn keys(home: &TestHome) -> (String, String) {
        success(&home.conf(&["--launch", "gpg-agent"]));
        success(&home.gpg(&args(&[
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
        ])));
        let list = args(&[
            "--batch",
            "--with-colons",
            "--fingerprint",
            "--fingerprint",
            "--list-keys",
        ]);
        let primary = public_fingerprints(&home.gpg(&list))[0].clone();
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
        success(&home.gpg(&add));
        let result = public_fingerprints(&home.gpg(&list));
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], primary);
        (primary, result[1].clone())
    }
    fn cli(
        home: &TestHome,
        scratch: &Path,
        input: &Path,
        output: &Path,
        signing: &str,
        primary: &str,
    ) -> Output {
        home.command(Path::new(env!("CARGO_BIN_EXE_vpack")))
            .arg("sign")
            .arg("--gpg")
            .arg(&home.gpg)
            .arg("--homedir")
            .arg(home.home.path())
            .arg("--scratch")
            .arg(scratch)
            .args([
                "--signing-fingerprint",
                signing,
                "--primary-fingerprint",
                primary,
            ])
            .arg("--input")
            .arg(input)
            .arg("--output")
            .arg(output)
            .args(["--max-bytes", "1024", "--timeout-seconds", "5"])
            .output()
            .unwrap()
    }
    pub(super) fn run() {
        let home = TestHome {
            home: tempfile::tempdir().unwrap(),
            gpg: binary("VPACK_TEST_GPG"),
            gpgconf: binary("VPACK_TEST_GPGCONF"),
        };
        fs::set_permissions(home.home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (primary, signing) = keys(&home);
        let scratch = home.home.path().join("scratch");
        fs::create_dir(&scratch).unwrap();
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).unwrap();
        let input = home.home.path().join("input");
        let output = home.home.path().join("input.sig");
        let fail = home.home.path().join("fail.sig");
        fs::write(&input, b"synthetic input").unwrap();
        let result = cli(&home, &scratch, &input, &output, &signing, &primary);
        assert!(
            result.status.success(),
            "sign CLI failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let signature = fs::read(&output).unwrap();
        assert!(signature.len() > 1);
        assert!(
            !cli(&home, &scratch, &input, &output, &signing, &primary)
                .status
                .success()
        );
        assert_eq!(fs::read(&output).unwrap(), signature);
        assert!(
            !cli(&home, &scratch, &input, &input, &signing, &primary)
                .status
                .success()
        );
        assert_eq!(fs::read(&input).unwrap(), b"synthetic input");
        assert!(
            !cli(&home, &scratch, &input, &fail, &signing, &"0".repeat(40))
                .status
                .success()
        );
        assert!(!fail.exists());
        assert!(
            !cli(&home, &scratch, &input, &fail, &"0".repeat(40), &primary)
                .status
                .success()
        );
        assert!(!fail.exists());
        let link = home.home.path().join("link");
        symlink(&input, &link).unwrap();
        assert!(
            !cli(&home, &scratch, &link, &fail, &signing, &primary)
                .status
                .success()
        );
        assert!(!fail.exists());
        fs::write(&input, vec![b'x'; 1025]).unwrap();
        assert!(
            !cli(&home, &scratch, &input, &fail, &signing, &primary)
                .status
                .success()
        );
        assert!(!fail.exists());
        fs::write(&input, b"tampered input").unwrap();
        let mut verify = args(&["--no-default-keyring", "--keyring"]);
        verify.push(home.home.path().join("pubring.kbx").into_os_string());
        verify.extend(args(&[
            "--no-autostart",
            "--batch",
            "--no-tty",
            "--disable-dirmngr",
            "--no-auto-key-retrieve",
            "--verify",
        ]));
        verify.push(output.into_os_string());
        verify.push(input.as_os_str().to_owned());
        assert!(!home.gpg(&verify).status.success());
        success(&home.conf(&["--kill", "gpg-agent"]));
        let absent = cli(&home, &scratch, &input, &fail, &signing, &primary);
        assert!(!absent.status.success());
        let diagnostic = String::from_utf8(absent.stderr).unwrap();
        assert!(diagnostic.contains("signing or verification child failed"));
        assert!(!diagnostic.contains(&signing));
        assert!(!diagnostic.contains(&primary));
        assert!(!diagnostic.contains(home.home.path().to_str().unwrap()));
        assert!(!fail.exists());
        assert_eq!(fs::read_dir(scratch).unwrap().count(), 0);
    }
}
