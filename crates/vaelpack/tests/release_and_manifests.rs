//! Integration tests for `macos-pkg`, multi-platform Homebrew / `WinGet` 1.10 / Scoop
//! manifests, the unified `vpack release` pipeline, and `vpack publish --to git-repo`.

#![cfg(feature = "quickjs")]

use std::{fs, path::Path, process::Command};

fn run_vpack(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn vpack")
}

#[test]
fn custom_packager_cannot_reuse_stale_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("app.bin"), "input").unwrap();
    fs::write(root.join("dist/bundle.bin"), "stale").unwrap();
    fs::write(
        root.join("vpack.js"),
        r#"
export default defineConfig({
  project: { name: "example", version: "1.0.0" },
  dist: "dist",
  artifacts: [{ id: "app", path: "app.bin" }],
  packages: [{ format: "custom", artifacts: ["app"], nameTemplate: "bundle.bin", run(ctx) {} }],
  checksums: { algorithms: ["sha256"] },
});
"#,
    )
    .unwrap();
    let output = run_vpack(root, &["release", "--skip-build"]);
    assert!(!output.status.success(), "stale custom output was accepted");
    assert_eq!(fs::read(root.join("dist/bundle.bin")).unwrap(), b"stale");
}

#[test]
fn signing_repeat_requires_a_new_signature() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.bin"), "input").unwrap();
    let config = |command: &str, args: &str| {
        format!(
            r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
[sign]
mode = 'command'
cmd = '{command}'
args = {args}
artifacts = 'checksum'
"
        )
    };
    fs::write(
        root.join("vpack.toml"),
        config("cp", "['{artifact}', '{signature}']"),
    )
    .unwrap();
    for _ in 0..2 {
        let out = run_vpack(root, &["release", "--skip-build"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fs::write(root.join("vpack.toml"), config("true", "[]")).unwrap();
    let signature = root.join("dist/SHA256SUMS.sig");
    let previous = fs::read(&signature).unwrap();
    let out = run_vpack(root, &["release", "--skip-build"]);
    assert!(!out.status.success(), "stale signature was accepted");
    assert_eq!(fs::read(&signature).unwrap(), previous);
    #[cfg(unix)]
    {
        fs::write(
            root.join("vpack.toml"),
            config("ln", "['-s', '{artifact}', '{signature}']"),
        )
        .unwrap();
        let out = run_vpack(root, &["release", "--skip-build"]);
        assert!(!out.status.success(), "signature symlink was accepted");
        assert_eq!(fs::read(signature).unwrap(), previous);
    }
}

#[test]
fn shared_installer_payload_is_listed_once_with_split_checksums_and_signatures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.bin"), "input").unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'install.sh'
artifacts = ['app']
[[package]]
format = 'install.ps1'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
split = true
[sign]
mode = 'command'
cmd = 'cp'
args = ['{artifact}', '{signature}']
artifacts = 'all'
",
    )
    .unwrap();
    for args in [
        &["release", "--skip-build", "--dry-run"][..],
        &["release", "--skip-build"][..],
    ] {
        let out = run_vpack(root, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let outputs = summary["outputs"].as_array().unwrap();
        for suffix in [
            "app.bin",
            "app.bin.sha256",
            "app.bin.sig",
            "app.bin.sha256.sig",
        ] {
            assert_eq!(
                outputs
                    .iter()
                    .filter(|p| p.as_str().unwrap().ends_with(suffix))
                    .count(),
                1,
                "{suffix}"
            );
        }
    }
}

#[cfg(feature = "quickjs")]
#[test]
fn installer_source_does_not_hide_unrelated_same_basename_built_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("input")).unwrap();
    fs::write(root.join("input/app.bin"), "installer payload").unwrap();
    fs::write(
        root.join("vpack.js"),
        r#"
export default defineConfig({
  dist: "dist",
  project: { name: "example", version: "1.0.0" },
  artifacts: [
    { id: "installer-app", path: "input/app.bin" },
    {
      id: "other-app",
      path: "dist/sub/app.bin",
      rebuild: true,
      build: { run(ctx) { ctx.writeText(ctx.output, "other payload"); } },
    },
  ],
  packages: [{ format: "install.sh", artifacts: ["installer-app"] }],
});
"#,
    )
    .unwrap();

    let mut observed = Vec::new();
    for args in [&["release", "--dry-run"][..], &["release"][..]] {
        let out = run_vpack(root, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let outputs = summary["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        for required in ["dist/app.bin", "dist/sub/app.bin"] {
            assert!(
                outputs
                    .iter()
                    .any(|path| path.replace('\\', "/").ends_with(required)),
                "{outputs:?}"
            );
        }
        observed.push(outputs);
    }
    assert_eq!(observed[0], observed[1]);
}

#[test]
fn renamed_checksum_does_not_reserve_default_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/SHA256SUMS"), "input").unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'dist/SHA256SUMS'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
name_template = 'custom.sum'
",
    )
    .unwrap();
    let out = run_vpack(root, &["release", "--skip-build"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(root.join("dist/SHA256SUMS")).unwrap(), b"input");
    assert!(root.join("dist/custom.sum").is_file());
}

#[test]
fn local_publish_rejects_source_destination_alias_before_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.bin"), "input").unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
",
    )
    .unwrap();
    let out = run_vpack(root, &["release", "--skip-build", "--publish-dir", "dist"]);
    assert!(!out.status.success(), "source/destination alias accepted");
    assert!(
        !root.join("dist").exists(),
        "packaging ran before alias rejection"
    );
}

#[cfg(unix)]
#[test]
fn local_publish_rejects_linked_destination_in_live_and_dry_run() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.bin"), "input").unwrap();
    fs::write(root.join("protected"), "unchanged").unwrap();
    fs::create_dir(root.join("published")).unwrap();
    symlink("../protected", root.join("published/SHA256SUMS")).unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
",
    )
    .unwrap();
    for dry in [true, false] {
        let mut args = vec!["release", "--skip-build", "--publish-dir", "published"];
        if dry {
            args.push("--dry-run");
        }
        assert!(!run_vpack(root, &args).status.success());
        assert_eq!(fs::read(root.join("protected")).unwrap(), b"unchanged");
        assert!(!root.join("dist").exists());
    }
}

#[test]
fn unsafe_rendered_checksum_name_is_rejected_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.bin"), "input").unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
name_template = '../escape'
",
    )
    .unwrap();
    for dry in [true, false] {
        let mut args = vec!["release", "--skip-build"];
        if dry {
            args.push("--dry-run");
        }
        assert!(!run_vpack(root, &args).status.success());
        assert!(!root.join("escape").exists());
        assert!(!root.join("dist").exists());
    }
}

#[test]
fn sbom_package_name_collision_fails_during_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.bin"), "input").unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'binary'
artifacts = ['app']
name_template = 'example-1.0.0.spdx.json'
[sbom]
formats = ['spdx']
",
    )
    .unwrap();
    assert!(!run_vpack(root, &["release", "--dry-run"]).status.success());
    assert!(!root.join("dist").exists());
}

#[test]
fn changelog_is_hashed_after_its_final_write_and_dry_run_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.org"][..],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::write(root.join("app.bin"), "input").unwrap();
    assert!(
        Command::new("git")
            .args(["add", "app.bin"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-qm", "feat: first"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'binary'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
[changelog]
",
    )
    .unwrap();
    let dry = run_vpack(root, &["release", "--skip-build", "--dry-run"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!root.join("dist").exists());
    let out = run_vpack(root, &["release", "--skip-build"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let changelog = root.join("dist/CHANGELOG.md");
    let digest = vaelpack_checksum::hash("sha256", &changelog).unwrap();
    let sums = fs::read_to_string(root.join("dist/SHA256SUMS")).unwrap();
    assert!(sums.contains(&format!("{digest}  CHANGELOG.md\n")));
}

#[test]
fn reused_installer_payload_is_not_reported_as_a_new_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/app.bin"), "input").unwrap();
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'dist/app.bin'
[[package]]
format = 'install.sh'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
split = true
",
    )
    .unwrap();
    let dry = run_vpack(root, &["release", "--skip-build", "--dry-run"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let live = run_vpack(root, &["release", "--skip-build"]);
    assert!(
        live.status.success(),
        "{}",
        String::from_utf8_lossy(&live.stderr)
    );
    let dry: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    let live: serde_json::Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(dry["outputs"], live["outputs"]);
    assert!(
        !live["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item.as_str().unwrap().ends_with("app.bin"))
    );
    assert!(!root.join("dist/app.bin.sha256").exists());
}

#[cfg(feature = "quickjs")]
#[test]
fn rebuilt_installer_payload_inside_dist_is_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/app.bin"), "old").unwrap();
    fs::write(
        root.join("vpack.js"),
        r#"
export default defineConfig({
  project: { name: "example", version: "1.0.0" },
  dist: "dist",
  artifacts: [{ id: "app", path: "dist/app.bin", rebuild: true, build: {
    run(ctx) { ctx.writeText(ctx.output, "new"); }
  } }],
  packages: [{ format: "install.sh", artifacts: ["app"] }],
  checksums: { algorithms: ["sha256"], split: true },
  sbom: { formats: ["spdx"] },
  sign: {
    mode: "command", cmd: "cp", args: ["{artifact}", "{signature}"],
    artifacts: "package", signatureExt: ".sig",
  },
});
"#,
    )
    .unwrap();
    let dry = run_vpack(root, &["release", "--dry-run"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let live = run_vpack(root, &["release"]);
    assert!(
        live.status.success(),
        "{}",
        String::from_utf8_lossy(&live.stderr)
    );
    let dry: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    let live: serde_json::Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(dry["outputs"], live["outputs"]);
    assert_eq!(
        live["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p.as_str().unwrap().ends_with("app.bin"))
            .count(),
        1
    );
    assert_eq!(fs::read(root.join("dist/app.bin")).unwrap(), b"new");
    assert!(root.join("dist/app.bin.sha256").is_file());
    assert!(root.join("dist/app.bin.sig").is_file());
    let sbom: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("dist/example-1.0.0.spdx.json")).unwrap())
            .unwrap();
    assert!(
        sbom["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| { file["fileName"] == "./app.bin" }),
        "{sbom}"
    );
    let sums = fs::read_to_string(root.join("dist/SHA256SUMS")).unwrap();
    assert!(sums.contains("app.bin"), "{sums}");
    assert!(sums.contains("install.sh"), "{sums}");
}

#[cfg(feature = "quickjs")]
#[test]
fn rebuilt_nested_installer_payload_is_copied_and_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("dist/sub")).unwrap();
    fs::write(
        root.join("vpack.js"),
        r#"
export default defineConfig({
  project: { name: "example", version: "1.0.0" },
  dist: "dist",
  artifacts: [{ id: "app", path: "dist/sub/app.bin", rebuild: true, build: {
    run(ctx) { ctx.writeText(ctx.output, "new"); }
  } }],
  packages: [{ format: "install.sh", artifacts: ["app"] }],
  checksums: { algorithms: ["sha256"], split: true },
  sbom: { formats: ["spdx"] },
});
"#,
    )
    .unwrap();
    let dry = run_vpack(root, &["release", "--dry-run"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let live = run_vpack(root, &["release"]);
    assert!(
        live.status.success(),
        "{}",
        String::from_utf8_lossy(&live.stderr)
    );
    let dry: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    let live: serde_json::Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(dry["outputs"], live["outputs"]);
    let app_outputs = live["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|path| path.as_str().unwrap().ends_with("app.bin"))
        .count();
    assert_eq!(app_outputs, 1);
    assert_eq!(fs::read(root.join("dist/app.bin")).unwrap(), b"new");
    assert!(root.join("dist/app.bin.sha256").is_file());
    assert!(!root.join("dist/sub/app.bin.sha256").exists());
    let sums = fs::read_to_string(root.join("dist/SHA256SUMS")).unwrap();
    assert!(sums.contains("app.bin"), "{sums}");
    let sbom: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("dist/example-1.0.0.spdx.json")).unwrap())
            .unwrap();
    let app_entries = sbom["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["fileName"] == "./app.bin")
        .count();
    assert_eq!(app_entries, 1, "{sbom}");
}

#[test]
fn explicit_changelog_without_git_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("vpack.toml"),
        "schema = 1\ndist = 'dist'\n[project]\nname = 'example'\nversion = '1.0.0'\n[changelog]\n",
    )
    .unwrap();
    let output = run_vpack(root, &["release", "--skip-build"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("git"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(unix, feature = "quickjs"))]
#[test]
fn after_package_symlink_swap_is_rejected_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("app.bin"), "payload").unwrap();
    fs::write(
        root.join("vpack.js"),
        r#"
export default defineConfig({
  project: { name: "example", version: "1.0.0" },
  dist: "dist",
  artifacts: [{ id: "app", path: "app.bin" }],
  packages: [{ format: "tar.gz", artifacts: ["app"] }],
  hooks: { afterPackage: [{
    run(ctx) {
      ctx.exec("sh", ["-c", "rm -rf dist && ln -s outside dist"]);
    }
  }] },
});
"#,
    )
    .unwrap();
    let output = run_vpack(root, &["release", "--publish-dir", "published"]);
    assert!(!output.status.success());
    assert!(!root.join("published").exists());
}

#[test]
fn explicit_changelog_is_checksummed_signed_and_planned() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.org"][..],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::write(root.join("app.bin"), "input").unwrap();
    assert!(
        Command::new("git")
            .args(["add", "app.bin"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-qm", "feat: first"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
split = true
[sign]
mode = 'command'
cmd = 'cp'
args = ['{artifact}', '{signature}']
artifacts = 'all'
",
    )
    .unwrap();
    let dry = run_vpack(
        root,
        &[
            "release",
            "--skip-build",
            "--changelog-out",
            "notes.md",
            "--dry-run",
        ],
    );
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let live = run_vpack(
        root,
        &["release", "--skip-build", "--changelog-out", "notes.md"],
    );
    assert!(
        live.status.success(),
        "{}",
        String::from_utf8_lossy(&live.stderr)
    );
    let dry: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    let live: serde_json::Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(dry["outputs"], live["outputs"]);
    let digest = vaelpack_checksum::hash("sha256", &root.join("notes.md")).unwrap();
    assert!(
        fs::read_to_string(root.join("dist/SHA256SUMS"))
            .unwrap()
            .contains(&format!("{digest}  notes.md\n"))
    );
    assert!(root.join("notes.md.sha256").exists());
    assert!(root.join("notes.md.sig").exists());
    assert!(root.join("notes.md.sha256.sig").exists());
}

#[test]
fn changelog_sidecar_collision_is_rejected_before_packaging() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.org"][..],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::write(root.join("app.bin"), "input").unwrap();
    assert!(
        Command::new("git")
            .args(["add", "app.bin"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-qm", "first"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join("vpack.toml"),
        r"
schema = 1
dist = 'dist'
[project]
name = 'example'
version = '1.0.0'
[[artifact]]
id = 'app'
path = 'app.bin'
[[package]]
format = 'tar.gz'
artifacts = ['app']
[checksum]
algorithms = ['sha256']
[sign]
mode = 'command'
cmd = 'cp'
args = ['{artifact}', '{signature}']
",
    )
    .unwrap();
    for dry in [true, false] {
        let mut args = vec![
            "release",
            "--skip-build",
            "--changelog-out",
            "dist/SHA256SUMS.sig",
        ];
        if dry {
            args.push("--dry-run");
        }
        assert!(!run_vpack(root, &args).status.success());
        assert!(!root.join("dist").exists());
        assert_eq!(fs::read(root.join("app.bin")).unwrap(), b"input");
    }
}

#[test]
fn all_formats_are_implemented_and_macos_pkg_works_from_vpack_ts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let formats = run_vpack(root, &["formats"]);
    assert!(formats.status.success());
    let stdout = String::from_utf8(formats.stdout).unwrap();
    assert!(stdout.contains("macos-pkg: implemented"));
    assert!(
        !stdout.contains("not implemented"),
        "expected every format in vpack formats to be implemented:\n{stdout}"
    );

    fs::write(root.join("postinstall.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    fs::write(
        root.join("vpack.ts"),
        r##"
export default defineConfig({
  project: { name: "mac-cli", version: "2.1.0" },
  dist: "dist",
  artifacts: [
    {
      id: "mac-bin",
      path: "build/mac-cli",
      build: {
        run(ctx) {
          ctx.writeText(ctx.output, "#!/bin/sh\necho mac-cli 2.1.0\n");
        },
      },
    },
  ],
  packages: [
    {
      format: "macos-pkg",
      artifacts: ["mac-bin"],
      macosPkg: {
        identifier: "dev.neotales.maccli",
        installLocation: "/usr/local/bin",
        minOsVersion: "13.0",
        hostArchitectures: ["arm64", "x86_64"],
        postinstall: "postinstall.sh",
      },
    },
  ],
});
"##,
    )
    .unwrap();

    let out = run_vpack(root, &["release", "--publish-dir", "published"]);
    assert!(
        out.status.success(),
        "vpack release failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(summary["project"], "mac-cli");
    assert_eq!(summary["version"], "2.1.0");
    assert!(root.join("dist/mac-cli-2.1.0.pkg.tar.gz").is_file());
    assert!(root.join("published/mac-cli-2.1.0.pkg.tar.gz").is_file());
}

#[test]
#[allow(clippy::too_many_lines)]
fn multi_platform_brew_winget_scoop_and_git_repo_publisher() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let sha_c = "c".repeat(64);

    // 1. Multi-platform Homebrew formula
    let brew_dir = root.join("brew-app");
    fs::create_dir_all(&brew_dir).unwrap();
    fs::write(
        brew_dir.join("vpack.ts"),
        format!(
            r#"
export default defineConfig({{
  project: {{ name: "multi-tool", version: "3.0.0" }},
  dist: "dist",
  artifacts: [],
  packages: [{{
    format: "brew",
    artifacts: [],
    brew: {{
      bin: "multi-tool",
      description: "Multi-platform CLI",
      homepage: "https://example.org/multi-tool",
      license: "MIT",
      platforms: [
        {{ os: "macos", arch: "arm64", url: "https://example.org/multi-tool-darwin-arm64.tar.gz", sha256: "{sha_a}" }},
        {{ os: "macos", arch: "x86_64", url: "https://example.org/multi-tool-darwin-x64.tar.gz", sha256: "{sha_b}" }},
        {{ os: "linux", arch: "x86_64", url: "https://example.org/multi-tool-linux-x64.tar.gz", sha256: "{sha_c}" }},
      ],
    }},
  }}],
}});
"#
        ),
    )
    .unwrap();
    let res = run_vpack(&brew_dir, &["package"]);
    assert!(
        res.status.success(),
        "brew package failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let formula_path = brew_dir.join("dist/multi-tool.rb");
    let formula = fs::read_to_string(&formula_path).unwrap();
    assert!(formula.contains("on_macos do"));
    assert!(formula.contains("on_linux do"));
    assert!(formula.contains("on_arm do"));
    assert!(formula.contains("on_intel do"));

    // 2. Multi-file WinGet 1.10 manifests
    let winget_dir = root.join("winget-app");
    fs::create_dir_all(&winget_dir).unwrap();
    fs::write(
        winget_dir.join("vpack.ts"),
        format!(
            r#"
export default defineConfig({{
  project: {{ name: "multi-tool", version: "3.0.0" }},
  dist: "dist",
  artifacts: [],
  packages: [{{
    format: "winget",
    artifacts: [],
    winget: {{
      identifier: "Neotales.MultiTool",
      locale: "en-US",
      publisher: "Neotales",
      name: "MultiTool",
      license: "MIT",
      description: "Multi-platform CLI",
      homepage: "https://example.org/multi-tool",
      publisherUrl: "https://example.org",
      tags: ["cli", "packaging"],
      installers: [
        {{
          architecture: "x64",
          installerType: "zip",
          url: "https://example.org/multi-tool-x64.zip",
          sha256: "{sha_a}",
          nestedInstallerRelativeFilePath: "multi-tool.exe",
          portableCommandAlias: "multi-tool",
        }},
        {{
          architecture: "arm64",
          installerType: "msi",
          url: "https://example.org/multi-tool-arm64.msi",
          sha256: "{sha_b}",
        }},
      ],
    }},
  }}],
}});
"#
        ),
    )
    .unwrap();
    let res = run_vpack(&winget_dir, &["package"]);
    assert!(
        res.status.success(),
        "winget package failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let ver_yaml = fs::read_to_string(winget_dir.join("dist/Neotales.MultiTool.yaml")).unwrap();
    let inst_yaml =
        fs::read_to_string(winget_dir.join("dist/Neotales.MultiTool.installer.yaml")).unwrap();
    let loc_yaml =
        fs::read_to_string(winget_dir.join("dist/Neotales.MultiTool.locale.en-US.yaml")).unwrap();
    assert!(ver_yaml.contains("ManifestType: version"));
    assert!(inst_yaml.contains("NestedInstallerFiles:"));
    assert!(inst_yaml.contains("PortableCommandAlias: multi-tool"));
    assert!(loc_yaml.contains("ManifestType: defaultLocale"));
    assert!(loc_yaml.contains("PackageUrl: https://example.org/multi-tool"));

    // 3. Multi-arch Scoop bucket manifest with checkver + autoupdate
    let scoop_dir = root.join("scoop-app");
    fs::create_dir_all(&scoop_dir).unwrap();
    fs::write(
        scoop_dir.join("vpack.ts"),
        format!(
            r#"
export default defineConfig({{
  project: {{ name: "multi-tool", version: "3.0.0" }},
  dist: "dist",
  artifacts: [],
  packages: [{{
    format: "scoop",
    artifacts: [],
    scoop: {{
      bin: "multi-tool.exe",
      description: "Multi-platform CLI",
      homepage: "https://example.org/multi-tool",
      license: "MIT",
      checkverUrl: "https://example.org/releases",
      autoupdateUrl: "https://example.org/multi-tool-$version.zip",
      architectures: {{
        "64bit": {{ url: "https://example.org/multi-tool-x64.zip", sha256: "{sha_a}" }},
        "arm64": {{ url: "https://example.org/multi-tool-arm64.zip", sha256: "{sha_b}" }},
      }},
    }},
  }}],
}});
"#
        ),
    )
    .unwrap();
    let res = run_vpack(&scoop_dir, &["package"]);
    assert!(
        res.status.success(),
        "scoop package failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let scoop_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(scoop_dir.join("dist/multi-tool.json")).unwrap())
            .unwrap();
    assert_eq!(scoop_json["architecture"]["64bit"]["hash"], sha_a);
    assert_eq!(scoop_json["architecture"]["arm64"]["hash"], sha_b);
    assert_eq!(
        scoop_json["checkver"]["url"],
        "https://example.org/releases"
    );
    assert_eq!(
        scoop_json["autoupdate"]["url"],
        "https://example.org/multi-tool-$version.zip"
    );

    // 4. Publish Homebrew formula to a local tap git repo via `vpack publish --to git-repo`
    let tap_repo = root.join("homebrew-tap");
    fs::create_dir_all(&tap_repo).unwrap();
    assert!(
        Command::new("git")
            .args(["init"])
            .current_dir(&tap_repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.email", "ci@neotales.dev"])
            .current_dir(&tap_repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.name", "Neotales CI"])
            .current_dir(&tap_repo)
            .status()
            .unwrap()
            .success()
    );

    let pub_dry = run_vpack(
        root,
        &[
            "publish",
            "--to",
            "git-repo",
            "--repo-dir",
            tap_repo.to_str().unwrap(),
            "--dest",
            "Formula",
            "--file",
            formula_path.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(pub_dry.status.success());
    assert!(!tap_repo.join("Formula/multi-tool.rb").exists());

    let pub_real = run_vpack(
        root,
        &[
            "publish",
            "--to",
            "git-repo",
            "--repo-dir",
            tap_repo.to_str().unwrap(),
            "--dest",
            "Formula",
            "--file",
            formula_path.to_str().unwrap(),
            "--commit-message",
            "chore(brew): multi-tool 3.0.0",
        ],
    );
    assert!(
        pub_real.status.success(),
        "git-repo publish failed: {}",
        String::from_utf8_lossy(&pub_real.stderr)
    );
    let pub_json: serde_json::Value = serde_json::from_slice(&pub_real.stdout).unwrap();
    assert_eq!(pub_json["committed"], true);
    assert!(tap_repo.join("Formula/multi-tool.rb").is_file());
    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(&tap_repo)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&log.stdout).trim(),
        "chore(brew): multi-tool 3.0.0"
    );
}

#[test]
fn git_repo_publisher_pushes_a_new_commit_to_local_bare_remote() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = root.join("repo");
    let bare = root.join("remote.git");
    let asset = root.join("manifest.txt");
    fs::create_dir(&repo).unwrap();
    fs::write(&asset, "published\n").unwrap();
    assert!(
        Command::new("git")
            .args(["init", "--bare"])
            .arg(&bare)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["init"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    for args in [
        ["config", "user.name", "Test"],
        ["config", "user.email", "test@example.invalid"],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::write(repo.join("seed"), "seed\n").unwrap();
    assert!(
        Command::new("git")
            .args(["add", "seed"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-m", "seed"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["remote", "add", "origin"])
            .arg(&bare)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["push", "-u", "origin", "HEAD"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let output = run_vpack(
        root,
        &[
            "publish",
            "--to",
            "git-repo",
            "--repo-dir",
            repo.to_str().unwrap(),
            "--file",
            asset.to_str().unwrap(),
            "--push",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["committed"], true);
    assert_eq!(result["pushed"], true);
    let pushed = Command::new("git")
        .args(["--git-dir"])
        .arg(&bare)
        .args(["show", "HEAD:manifest.txt"])
        .output()
        .unwrap();
    assert!(pushed.status.success());
    assert_eq!(String::from_utf8_lossy(&pushed.stdout), "published\n");
}

#[test]
#[allow(clippy::too_many_lines)]
fn git_repo_publisher_pushes_existing_unpushed_commit_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = root.join("repo");
    let bare = root.join("remote.git");
    fs::create_dir(&repo).unwrap();
    assert!(
        Command::new("git")
            .args(["init", "--bare"])
            .arg(&bare)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["init"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    for args in [
        ["config", "user.name", "Test"],
        ["config", "user.email", "test@example.invalid"],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let asset = root.join("manifest.txt");
    fs::write(&asset, "ready\n").unwrap();
    fs::copy(&asset, repo.join("manifest.txt")).unwrap();
    assert!(
        Command::new("git")
            .args(["add", "manifest.txt"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-m", "already committed"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["remote", "add", "origin"])
            .arg(&bare)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["push", "-u", "origin", "HEAD"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    fs::write(&asset, "updated locally\n").unwrap();
    fs::copy(&asset, repo.join("manifest.txt")).unwrap();
    assert!(
        Command::new("git")
            .args(["add", "manifest.txt"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-m", "pending push"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let output = run_vpack(
        root,
        &[
            "publish",
            "--to",
            "git-repo",
            "--repo-dir",
            repo.to_str().unwrap(),
            "--file",
            asset.to_str().unwrap(),
            "--push",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["committed"], false);
    assert_eq!(result["pushed"], true);
    let pushed = Command::new("git")
        .args(["--git-dir"])
        .arg(&bare)
        .args(["show", "HEAD:manifest.txt"])
        .output()
        .unwrap();
    assert!(pushed.status.success());
    assert_eq!(String::from_utf8_lossy(&pushed.stdout), "updated locally\n");
}

#[test]
fn release_dry_run_plans_forge_vaelget_and_git_repo_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = root.join("vpack.toml");
    fs::write(
        &config,
        "schema = 1\ndist = 'dist'\n[project]\nname = 'release-test'\nversion = '1.2.3'\n",
    )
    .unwrap();
    let artifact = root.join("release.txt");
    fs::write(&artifact, "release\n").unwrap();
    let registry = root.join("not-created-registry");
    let git_repo = root.join("not-created-git-repo");
    fs::create_dir(&git_repo).unwrap();
    let output = run_vpack(
        root,
        &[
            "release",
            "--config",
            config.to_str().unwrap(),
            "--dry-run",
            "--publish-forge",
            "github",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--token-env",
            "UNSET_RELEASE_TOKEN",
            "--publish-vaelget",
            registry.to_str().unwrap(),
            "--publish-git-repo",
            git_repo.to_str().unwrap(),
            "--file",
            artifact.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["published"]["forge"]["dry_run"], true);
    assert_eq!(summary["published"]["forge"]["forge"], "github");
    assert_eq!(summary["published"]["vaelget"]["dry_run"], true);
    assert_eq!(summary["published"]["git_repo"]["dry_run"], true);
    assert!(!registry.exists());
    assert!(!git_repo.join("release.txt").exists());
}

#[test]
fn release_publishers_use_only_planned_regular_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = root.join("vpack.toml");
    fs::write(
        &config,
        "schema = 1\ndist = 'dist'\n[project]\nname = 'release-test'\nversion = '1.2.3'\n[[artifact]]\nid = 'app'\npath = 'app.bin'\n[[package]]\nformat = 'tar.gz'\nartifacts = ['app']\n",
    ).unwrap();
    fs::write(root.join("app.bin"), "release payload").unwrap();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(
        root.join("dist/release-test-1.2.3.tar.gz"),
        "planned package",
    )
    .unwrap();
    fs::write(root.join("dist/stale-secret.txt"), "not a release").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        root.join("dist/stale-secret.txt"),
        root.join("dist/linked.tar.gz"),
    )
    .unwrap();
    let registry = root.join("registry");
    let git_repo = root.join("git-repo");
    fs::create_dir(&git_repo).unwrap();
    let output = run_vpack(
        root,
        &[
            "release",
            "--config",
            config.to_str().unwrap(),
            "--dry-run",
            "--publish-forge",
            "github",
            "--owner",
            "owner",
            "--repo",
            "repo",
            "--token-env",
            "UNSET_RELEASE_TOKEN",
            "--publish-vaelget",
            registry.to_str().unwrap(),
            "--publish-git-repo",
            git_repo.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    for section in ["forge", "vaelget", "git_repo"] {
        let key = if section == "forge" {
            "assets"
        } else {
            "files"
        };
        let assets = &summary["published"][section][key];
        let serialized = assets.to_string();
        assert!(serialized.contains("release-test-1.2.3.tar.gz"), "{assets}");
        assert!(!serialized.contains("stale-secret"), "{assets}");
        assert!(!serialized.contains("linked.tar.gz"), "{assets}");
    }
}

#[cfg(unix)]
#[test]
fn release_dry_run_rejects_symlinked_distribution_without_touching_target() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("release-test-1.2.3.tar.gz"), "stale").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("dist")).unwrap();
    let config = root.join("vpack.toml");
    fs::write(
        &config,
        "schema = 1\ndist = 'dist'\n[project]\nname = 'release-test'\nversion = '1.2.3'\n[[package]]\nformat = 'tar.gz'\n",
    )
    .unwrap();

    let output = run_vpack(
        root,
        &["release", "--config", config.to_str().unwrap(), "--dry-run"],
    );
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(outside.join("release-test-1.2.3.tar.gz")).unwrap(),
        "stale"
    );
}

#[cfg(unix)]
#[test]
fn release_dry_run_rejects_symlinked_parent_and_output_file() {
    for symlink_at in ["parent", "file"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("release-test-1.2.3.tar.gz"), "stale").unwrap();
        let dist = root.join("dist");
        if symlink_at == "parent" {
            std::os::unix::fs::symlink(&outside, root.join("parent")).unwrap();
        } else {
            fs::create_dir(&dist).unwrap();
            std::os::unix::fs::symlink(
                outside.join("release-test-1.2.3.tar.gz"),
                dist.join("release-test-1.2.3.tar.gz"),
            )
            .unwrap();
        }
        let dist_config = if symlink_at == "parent" {
            "parent/dist"
        } else {
            "dist"
        };
        let config = root.join("vpack.toml");
        fs::write(
            &config,
            format!("schema = 1\ndist = '{dist_config}'\n[project]\nname = 'release-test'\nversion = '1.2.3'\n[[package]]\nformat = 'tar.gz'\n"),
        )
        .unwrap();
        let output = run_vpack(
            root,
            &["release", "--config", config.to_str().unwrap(), "--dry-run"],
        );
        assert!(
            !output.status.success(),
            "symlink type {symlink_at} accepted"
        );
        assert_eq!(
            fs::read_to_string(outside.join("release-test-1.2.3.tar.gz")).unwrap(),
            "stale"
        );
    }
}

#[test]
fn release_publish_dir_copies_generated_auxiliary_files_not_stale_dist_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = root.join("vpack.toml");
    fs::write(
        &config,
        "schema = 1\ndist = 'dist'\n[project]\nname = 'release-test'\nversion = '1.2.3'\n[[artifact]]\nid = 'app'\npath = 'app.bin'\n[[package]]\nformat = 'tar.gz'\nartifacts = ['app']\n[checksum]\nalgorithms = ['sha256']\nsplit = true\nname_template = 'combined.custom'\n[sbom]\nformats = ['spdx', 'cyclonedx']\n[changelog]\n",
    )
    .unwrap();
    fs::write(root.join("app.bin"), "payload").unwrap();
    let git = Command::new("git")
        .current_dir(root)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(git.success());
    Command::new("git")
        .current_dir(root)
        .args(["config", "user.email", "test@example.invalid"])
        .status()
        .unwrap();
    Command::new("git")
        .current_dir(root)
        .args(["config", "user.name", "Test"])
        .status()
        .unwrap();
    Command::new("git")
        .current_dir(root)
        .args(["add", "app.bin"])
        .status()
        .unwrap();
    Command::new("git")
        .current_dir(root)
        .args(["commit", "-qm", "feat: initial"])
        .status()
        .unwrap();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/stale.txt"), "not a release").unwrap();
    let publish_dir = root.join("published");
    let output = run_vpack(
        root,
        &[
            "release",
            "--config",
            config.to_str().unwrap(),
            "--publish-dir",
            publish_dir.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for name in [
        "release-test-1.2.3.tar.gz",
        "release-test-1.2.3.spdx.json",
        "release-test-1.2.3.cdx.json",
        "combined.custom",
        "release-test-1.2.3.tar.gz.sha256",
        "CHANGELOG.md",
    ] {
        assert!(publish_dir.join(name).is_file(), "missing {name}");
    }
    assert!(!publish_dir.join("stale.txt").exists());
}
