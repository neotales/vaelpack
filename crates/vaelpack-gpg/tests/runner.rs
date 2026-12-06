//! Synthetic direct-child tests without `GnuPG`, keys, or shell scripts.
#![cfg(target_os = "linux")]

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    process::{Command, Stdio},
    sync::{Arc, Barrier},
    time::{Duration, Instant},
};
use vaelpack_gpg::runner::{self, Error, Request};

#[test]
fn fixture_child() {
    if !std::env::args().any(|arg| arg == "fixture_child") {
        return;
    }
    if std::env::var_os("VPACK_TEST_DESCENDANT").is_some() {
        let release = std::path::PathBuf::from(std::env::var_os("VPACK_TEST_RELEASE").unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !release.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        fs::write(release.with_extension("done"), b"done").unwrap();
        return;
    }
    let mut mode = String::new();
    std::io::stdin().read_to_string(&mut mode).unwrap();
    if let Some(path) = mode.strip_prefix("hang:") {
        fs::write(path, std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(30));
    } else if let Some(args) = mode.strip_prefix("descendant:") {
        let (held, path) = args.split_once(':').unwrap();
        // Intentionally outlive the direct child. The test releases this
        // specific descendant via its private marker, including on panic.
        #[allow(clippy::zombie_processes)]
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fixture_child", "--nocapture"])
            .env("VPACK_TEST_DESCENDANT", "1")
            .env("VPACK_TEST_RELEASE", path)
            .stdin(Stdio::null())
            .stdout(if held == "stderr" {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .stderr(if held == "stdout" {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .spawn()
            .unwrap();
    } else if mode == "flood" {
        std::io::stdout().write_all(&vec![b'x'; 300_000]).unwrap();
    } else if mode == "dual-flood" {
        let barrier = Arc::new(Barrier::new(3));
        let out_barrier = Arc::clone(&barrier);
        let out = std::thread::spawn(move || {
            out_barrier.wait();
            std::io::stdout().write_all(&vec![b'x'; 300_000]).unwrap();
        });
        let err_barrier = Arc::clone(&barrier);
        let err = std::thread::spawn(move || {
            err_barrier.wait();
            std::io::stderr().write_all(&vec![b'y'; 300_000]).unwrap();
        });
        barrier.wait();
        out.join().unwrap();
        err.join().unwrap();
    } else if mode == "signature-flood" {
        std::io::stdout().write_all(&vec![b'x'; 300_000]).unwrap();
        std::io::stderr().write_all(b"status").unwrap();
    } else if mode == "status-flood" {
        std::io::stdout().write_all(b"signature").unwrap();
        std::io::stderr().write_all(&vec![b'y'; 300_000]).unwrap();
    } else if mode == "error" {
        print!("not a status line");
        std::process::exit(7);
    } else if mode == "environment" {
        assert!(std::env::var_os("VPACK_SYNTHETIC_SENTINEL").is_none());
        print!("environment-cleared");
    }
}

struct Descendant {
    dir: tempfile::TempDir,
}

impl Descendant {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn mode(&self, held: &str) -> String {
        format!(
            "descendant:{held}:{}",
            self.dir.path().join("release").display()
        )
    }
    fn release(&self) -> bool {
        let release = self.dir.path().join("release");
        let _ = fs::write(&release, b"release");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !release.with_extension("done").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        release.with_extension("done").exists()
    }
}

impl Drop for Descendant {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

fn execute(mode: &str, timeout: Duration) -> Result<runner::Output, Error> {
    execute_with_mode(mode, timeout, false)
}

fn execute_with_mode(mode: &str, timeout: Duration, dual: bool) -> Result<runner::Output, Error> {
    let mut input = tempfile::tempfile().unwrap();
    input.write_all(mode.as_bytes()).unwrap();
    input.seek(SeekFrom::Start(0)).unwrap();
    let executable = std::env::current_exe().unwrap();
    let args: Vec<OsString> = ["--exact", "fixture_child", "--nocapture"]
        .into_iter()
        .map(Into::into)
        .collect();
    let request = Request {
        executable: &executable,
        arguments: &args,
        input,
        timeout,
    };
    if dual {
        runner::run_dual(request)
    } else {
        runner::run(request)
    }
}

#[test]
fn deadline_kills_and_reaps_direct_child() {
    let dir = tempfile::tempdir().unwrap();
    let pid_path = dir.path().join("pid");
    let start = Instant::now();
    assert!(matches!(
        execute(
            &format!("hang:{}", pid_path.display()),
            Duration::from_millis(500)
        ),
        Err(Error::Timeout)
    ));
    assert!(start.elapsed() < Duration::from_secs(5));
    let pid = fs::read_to_string(pid_path).unwrap();
    assert!(!std::path::Path::new("/proc").join(pid).exists());
}

#[test]
fn descendant_held_pipe_is_incomplete_and_returns_promptly() {
    let descendant = Descendant::new();
    let start = Instant::now();
    let result = execute(&descendant.mode("both"), Duration::from_secs(3)).unwrap();
    assert!(result.status.success());
    assert!(!result.capture().complete);
    assert!(start.elapsed() < Duration::from_millis(700));
    assert!(descendant.release());
}

#[test]
fn excess_output_is_bounded_and_incomplete() {
    let result = execute("flood", Duration::from_secs(3)).unwrap();
    assert!(result.status.success());
    assert!(!result.capture().complete);
    assert_eq!(result.capture().bytes.len(), vaelpack_gpg::MAX_STATUS_BYTES);
    assert_rejected_by_parser(&result);
}

#[test]
fn dual_stream_caps_are_independent_and_fair() {
    for (mode, signature_complete, status_complete) in [
        ("dual-flood", false, false),
        ("signature-flood", false, true),
        ("status-flood", true, false),
    ] {
        let output = execute_with_mode(mode, Duration::from_secs(3), true).unwrap();
        assert!(output.status.success());
        let signature = output.signature().unwrap();
        let status = output.capture();
        assert_eq!(signature.complete, signature_complete, "{mode}");
        assert_eq!(status.complete, status_complete, "{mode}");
        assert!(signature.bytes.len() <= vaelpack_gpg::runner::MAX_SIGNATURE_BYTES);
        assert!(status.bytes.len() <= vaelpack_gpg::MAX_STATUS_BYTES);
    }
}

#[test]
fn dual_stream_descendant_handles_expire_independently() {
    for (held, stdout_complete, stderr_complete) in [
        ("both", false, false),
        ("stdout", false, true),
        ("stderr", true, false),
    ] {
        let descendant = Descendant::new();
        let started = Instant::now();
        let output =
            execute_with_mode(&descendant.mode(held), Duration::from_secs(3), true).unwrap();
        assert!(output.status.success());
        assert_eq!(output.capture().complete, stderr_complete, "{held}");
        assert_eq!(
            output.signature().unwrap().complete,
            stdout_complete,
            "{held}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(descendant.release());
    }
}

fn assert_rejected_by_parser(output: &runner::Output) {
    let pins = vaelpack_gpg::Pins {
        signing: vaelpack_gpg::Fingerprint::parse(&"A".repeat(40)).unwrap(),
        primary: vaelpack_gpg::Fingerprint::parse(&"B".repeat(40)).unwrap(),
    };
    assert!(vaelpack_gpg::validate(output.capture(), output.capture(), &pins).is_err());
}

#[test]
fn failure_status_and_malformed_status_are_preserved() {
    let result = execute("error", Duration::from_secs(3)).unwrap();
    assert_eq!(result.status.code(), Some(7));
    assert!(result.capture().complete);
    assert!(
        result
            .capture()
            .bytes
            .windows(17)
            .any(|v| v == b"not a status line")
    );
    assert_rejected_by_parser(&result);
    let env = execute("environment", Duration::from_secs(3)).unwrap();
    assert!(env.status.success());
    assert!(env.capture().complete);
    assert!(
        env.capture()
            .bytes
            .windows(19)
            .any(|v| v == b"environment-cleared")
    );
}

#[test]
fn isolated_environment_harness() {
    if std::env::var_os("VPACK_TEST_ENV_HARNESS").is_none() {
        return;
    }
    assert_eq!(
        std::env::var("VPACK_SYNTHETIC_SENTINEL").as_deref(),
        Ok("synthetic-test-value")
    );
    let result = execute("environment", Duration::from_secs(3)).unwrap();
    assert!(result.status.success());
    assert!(result.capture().complete);
    assert!(
        result
            .capture()
            .bytes
            .windows(19)
            .any(|v| v == b"environment-cleared")
    );
}

#[test]
fn runner_clears_environment_in_isolated_harness() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "isolated_environment_harness", "--nocapture"])
        .env("VPACK_TEST_ENV_HARNESS", "1")
        .env("VPACK_SYNTHETIC_SENTINEL", "synthetic-test-value")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
}

#[test]
fn invalid_request_fails_before_spawn() {
    let input = File::open("/dev/null").unwrap();
    let result = runner::run(Request {
        executable: std::path::Path::new("relative"),
        arguments: &[],
        input,
        timeout: Duration::ZERO,
    });
    assert!(matches!(result, Err(Error::InvalidRequest)));
}
