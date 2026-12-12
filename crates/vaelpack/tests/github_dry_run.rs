//! Offline GitHub publish CLI behaviour.
use std::{fs, process::Command};

#[test]
fn duplicate_publish_targets_fail_before_side_effects_in_both_orders() {
    for (first, second) in [
        ("dir", "github"),
        ("github", "dir"),
        ("dir", "dir"),
        ("github", "github"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("SYNTHETIC_TOKEN", "synthetic-secret-not-a-credential")
            .args([
                "publish",
                "--to",
                first,
                "--to",
                second,
                "--out",
                "output",
                "--owner",
                "owner",
                "--repo",
                "repo",
                "--tag",
                "v1",
                "--token-env",
                "SYNTHETIC_TOKEN",
                "--asset",
                "missing-asset",
                "--dry-run",
            ])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate --to option"));
        assert_eq!(output.stdout, [] as [u8; 0]);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn dry_run_hashes_only_selected_assets_and_never_needs_token() {
    let dir = tempfile::tempdir().unwrap();
    let asset = dir.path().join("asset.bin");
    fs::write(&asset, b"abc").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .args([
            "publish",
            "--to",
            "github",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "UNSET_TOKEN_FOR_TEST",
            "--asset",
        ])
        .arg(&asset)
        .arg("--dry-run")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["mode"], "offline-dry-run");
    assert_eq!(plan["assets"][0]["size"], 3);
    assert_eq!(
        plan["assets"][0]["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("UNSET_TOKEN_FOR_TEST"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn missing_token_fails_before_reading_assets_without_echoing_asset_path() {
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .args([
            "publish",
            "--to",
            "github",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "TOKEN_NAME",
            "--asset",
            "nonexistent-secret-path",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("required API token is not set"));
    assert!(!error.contains("nonexistent-secret-path"));
    assert!(!error.contains("TOKEN_NAME"));
}

#[cfg(target_os = "linux")]
fn github_command(asset: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vpack"));
    command
        .args([
            "publish",
            "--to",
            "github",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "SYNTHETIC_TOKEN",
            "--asset",
        ])
        .arg(asset)
        .arg("--dry-run");
    command
}

#[cfg(target_os = "linux")]
#[test]
fn large_asset_streams_without_disclosing_present_token() {
    let dir = tempfile::tempdir().unwrap();
    let asset = dir.path().join("asset");
    fs::write(&asset, vec![b'a'; 20_000]).unwrap();
    let output = github_command(&asset)
        .env("SYNTHETIC_TOKEN", "synthetic-secret-not-a-credential")
        .output()
        .unwrap();
    assert!(output.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["assets"][0]["size"], 20_000);
    assert_eq!(
        plan["assets"][0]["sha256"],
        "cc17faaad36649c4603dda4d8ff97cb149722af0bcac0746305a2134ad2d0b97"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-secret-not-a-credential"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-secret-not-a-credential"));
}

#[test]
fn rejects_option_values_and_invalid_environment_names() {
    for args in [
        vec![
            "--owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "TOKEN",
            "--asset",
            "file",
            "--dry-run",
        ],
        vec![
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "INVALID=NAME",
            "--asset",
            "file",
            "--dry-run",
        ],
        vec![
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "1TOKEN",
            "--asset",
            "file",
            "--dry-run",
        ],
        vec![
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "TOKEN",
            "--asset",
            "--dry-run",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .args(["publish", "--to", "github"])
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("cannot read asset"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn fifo_fails_without_blocking_and_symlink_is_rejected() {
    use std::{
        os::unix::fs::symlink,
        time::{Duration, Instant},
    };
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let mut child = github_command(&fifo).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("FIFO open blocked");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let target = dir.path().join("target");
    fs::write(&target, b"do not follow").unwrap();
    let link = dir.path().join("link");
    symlink(&target, &link).unwrap();
    let output = github_command(&link).output().unwrap();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("do not follow"));
}

#[cfg(target_os = "linux")]
#[test]
fn replaced_asset_symlink_cannot_redirect_open() {
    use std::{
        os::unix::fs::symlink,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let asset = dir.path().join("asset");
    let replacement = dir.path().join("replacement");
    let target = dir.path().join("target");
    fs::write(&asset, b"safe").unwrap();
    fs::write(&target, b"forbidden").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let running = stop.clone();
    let worker_asset = asset.clone();
    let worker = std::thread::spawn(move || {
        while !running.load(Ordering::Relaxed) {
            symlink(&target, &replacement).unwrap();
            fs::rename(&replacement, &worker_asset).unwrap();
            fs::write(&replacement, b"safe").unwrap();
            fs::rename(&replacement, &worker_asset).unwrap();
        }
    });
    for _ in 0..30 {
        let output = github_command(&asset).output().unwrap();
        if output.status.success() {
            let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(plan["assets"][0]["size"], 4);
        }
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap();
}

#[test]
fn help_explains_offline_safety_boundaries() {
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "Linux only",
        "procfs",
        "Parent symlinks",
        "Concurrent file mutation",
        "not an upload snapshot",
        "Other platforms fail closed",
        "publish --to github|gitlab|gitea|forgejo",
    ] {
        assert!(help.contains(text), "missing help text: {text}");
    }
}
