//! Integration tests for `vpack announce` (bridging to `vpack-notify`) and multi-forge publishing.

use std::{fs, path::Path, process::Command};

fn run_vpack(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("vpack binary must run")
}

#[cfg(feature = "quickjs")]
#[test]
fn announce_renders_payload_from_vpack_ts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig({
    project: { name: "vaelapp", version: "2.0.0" },
    announce: {
        enabled: true,
        titleTemplate: "{{ .ProjectName | upper }} {{ .Tag }} is live!",
        messageTemplate: "Download version {{ .Version }} now.",
        channels: [
            { provider: "slack", webhookUrlEnv: "SLACK_HOOK" },
            { provider: "discord", webhookUrlEnv: "DISCORD_HOOK" },
            { provider: "teams", webhookUrlEnv: "TEAMS_HOOK" },
        ],
    },
});
"#,
    )
    .unwrap();

    let payload_out = dir.path().join("announce-payload.json");
    let out = run_vpack(
        dir.path(),
        &[
            "announce",
            "--out-payload",
            payload_out.to_str().unwrap(),
            "--release-url",
            "https://github.com/neotales/vaelapp/releases/tag/v2.0.0",
        ],
    );
    assert!(
        out.status.success(),
        "announce --out-payload failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&payload_out).unwrap()).unwrap();
    assert_eq!(parsed["title"], "VAELAPP v2.0.0 is live!");
    assert_eq!(parsed["message"], "Download version 2.0.0 now.");
    assert_eq!(parsed["channels"].as_array().unwrap().len(), 3);
}

#[test]
fn forge_dry_run_supports_all_forges_and_custom_api_bases() {
    let dir = tempfile::tempdir().unwrap();
    let asset = dir.path().join("demo.tar.gz");
    fs::write(&asset, b"tarball").unwrap();

    for (forge, expected_host) in [
        ("github", "api.github.com"),
        ("gitlab", "gitlab.com/api/v4"),
        ("gitea", "gitea.com/api/v1"),
        ("forgejo", "codeberg.org/api/v1"),
    ] {
        let out = run_vpack(
            dir.path(),
            &[
                "publish",
                "--to",
                forge,
                "--owner",
                "neotales",
                "--repo",
                "vaelpack",
                "--tag",
                "v1.0.0",
                "--token-env",
                "FORGE_TOKEN",
                "--title",
                "Release title",
                "--notes-file",
                asset.to_str().unwrap(),
                "--asset",
                asset.to_str().unwrap(),
                "--dry-run",
            ],
        );
        assert!(
            out.status.success(),
            "publish --to {forge} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        if forge == "github" {
            assert_eq!(parsed["mode"], "offline-dry-run");
            assert_eq!(
                std::path::Path::new(parsed["assets"][0]["name"].as_str().unwrap())
                    .extension()
                    .and_then(std::ffi::OsStr::to_str),
                Some("gz")
            );
        } else {
            assert_eq!(parsed["forge"], forge);
            assert_eq!(parsed["dry_run"], true);
            assert!(parsed["endpoint"].as_str().unwrap().contains(expected_host));
        }
    }

    let missing_token = run_vpack(
        dir.path(),
        &[
            "publish",
            "--to",
            "forgejo",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "VPACK_TEST_TOKEN_MUST_BE_UNSET",
            "--asset",
            "path-that-must-not-be-reported",
        ],
    );
    let error = String::from_utf8_lossy(&missing_token.stderr);
    assert!(!missing_token.status.success());
    assert!(error.contains("missing API token environment variable"));
    assert!(!error.contains("path-that-must-not-be-reported"));

    let out = run_vpack(
        dir.path(),
        &[
            "publish",
            "--to",
            "forgejo",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--tag",
            "v1",
            "--token-env",
            "UNSET_TOKEN",
            "--asset",
            asset.to_str().unwrap(),
            "--api-base",
            "http://insecure.example/api",
            "--dry-run",
        ],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("must use https://"));
}
