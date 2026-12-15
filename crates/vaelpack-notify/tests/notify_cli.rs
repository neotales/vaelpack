//! CLI integration tests for standalone `vpack-notify`.

use std::{fs, process::Command};

#[test]
fn version_flag_prints_name_and_version() {
    for flag in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_vpack-notify"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            format!("vpack-notify {}", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn lists_providers_and_runs_dry_run_for_single_and_batch_payloads() {
    let list = Command::new(env!("CARGO_BIN_EXE_vpack-notify"))
        .arg("providers")
        .output()
        .unwrap();
    assert!(list.status.success());
    let providers = String::from_utf8(list.stdout).unwrap();
    for expected in [
        "slack",
        "discord",
        "teams",
        "mattermost",
        "mastodon",
        "bluesky",
        "telegram",
        "webhook",
    ] {
        assert!(providers.contains(expected), "missing provider {expected}");
    }

    let single = Command::new(env!("CARGO_BIN_EXE_vpack-notify"))
        .args([
            "send",
            "--provider",
            "discord",
            "--title",
            "vpack v1.0.0",
            "--message",
            "First release!",
            "--webhook-url-env",
            "DISCORD_RELEASE_WEBHOOK",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(
        single.status.success(),
        "single dry-run failed: {}",
        String::from_utf8_lossy(&single.stderr)
    );
    let reports: serde_json::Value = serde_json::from_slice(&single.stdout).unwrap();
    assert_eq!(reports[0]["provider"], "discord");
    assert_eq!(reports[0]["dry_run"], true);
    assert_eq!(reports[0]["payload"]["embeds"][0]["title"], "vpack v1.0.0");

    let dir = tempfile::tempdir().unwrap();
    let payload_file = dir.path().join("announce.json");
    fs::write(
        &payload_file,
        r#"{
            "project": "demo",
            "version": "1.2.3",
            "tag": "v1.2.3",
            "title": "demo v1.2.3",
            "message": "Shipped!",
            "channels": [
                { "provider": "slack", "webhookUrlEnv": "SLACK_URL" },
                { "provider": "teams", "webhookUrlEnv": "TEAMS_URL" }
            ]
        }"#,
    )
    .unwrap();
    let batch = Command::new(env!("CARGO_BIN_EXE_vpack-notify"))
        .args([
            "send",
            "--payload",
            payload_file.to_str().unwrap(),
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(batch.status.success());
    let batch_reports: serde_json::Value = serde_json::from_slice(&batch.stdout).unwrap();
    assert_eq!(batch_reports.as_array().unwrap().len(), 2);
    assert_eq!(batch_reports[0]["provider"], "slack");
    assert_eq!(batch_reports[1]["provider"], "teams");
}
