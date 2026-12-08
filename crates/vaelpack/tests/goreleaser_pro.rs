//! Integration tests for `GoReleaser` and `GoReleaser` Pro features in `vpack`.

use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("vpack binary must run")
}

#[cfg(feature = "quickjs")]
fn zip_entry_names(path: &Path) -> Vec<String> {
    let zip_file = fs::File::open(path).unwrap();
    let mut zip_archive = zip::ZipArchive::new(zip_file).unwrap();
    (0..zip_archive.len())
        .map(|i| {
            zip_archive
                .by_index(i)
                .unwrap()
                .name()
                .unwrap()
                .into_owned()
        })
        .collect()
}

#[cfg(feature = "quickjs")]
#[test]
fn pro_features_templates_extra_files_overrides_sbom_split_checksums_hooks_and_sign() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("app-linux-amd64"), b"linux-bin").unwrap();
    fs::write(dir.path().join("app-windows-amd64"), b"win-bin").unwrap();
    fs::write(dir.path().join("README.md"), b"# Hello\n").unwrap();
    fs::write(
        dir.path().join("extra.ts"),
        r#"
export default {
    project: { name: "ignored", version: "0.0.0" },
    hooks: {
        after: ["touch after-hook.marker"],
    },
};
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig({
    project: {
        name: "proapp",
        version: "2.3.4",
        description: "Pro test",
        homepage: "https://example.org",
        license: "MIT",
    },
    includes: ["extra.ts"],
    targets: [
        { os: "linux", arch: "x86_64" },
        { os: "windows", arch: "x86_64" },
    ],
    artifacts: [
        { id: "app", path: "app-{os}-{arch}", matrix: true },
    ],
    packages: [
        {
            format: "tar.gz",
            artifacts: ["app"],
            nameTemplate: "{{ .ProjectName }}_{{ .Version }}_{{ .Os | title }}_{{ .Arch }}",
            wrapInDirectory: true,
            files: [{ src: "README.md", dst: "docs/README.md" }],
            formatOverrides: [{ os: "windows", format: "zip" }],
        },
    ],
    checksums: {
        algorithms: ["sha256"],
        split: true,
    },
    sbom: {
        formats: ["spdx", "cyclonedx"],
        author: "Neotales",
    },
    sign: {
        mode: "command",
        cmd: "cp",
        args: ["{artifact}", "{signature}"],
        artifacts: "checksum",
        signatureExt: ".sig",
    },
    hooks: {
        before: ["touch before-hook.marker"],
    },
});
"#,
    )
    .unwrap();

    let out = run(dir.path(), &["package"]);
    assert!(
        out.status.success(),
        "package failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let linux_tar = dir.path().join("dist/proapp_2.3.4_Linux_amd64.tar.gz");
    let win_zip = dir.path().join("dist/proapp_2.3.4_Windows_amd64.zip");
    assert!(linux_tar.is_file(), "missing templated linux tar.gz");
    assert!(win_zip.is_file(), "missing format-overridden windows zip");

    // Verify wrapInDirectory + extra file inside zip
    let names = zip_entry_names(&win_zip);
    assert!(
        names
            .iter()
            .any(|n| n == "proapp-2.3.4-windows-amd64/docs/README.md"),
        "expected wrapped extra file in zip, got {names:?}"
    );

    // Verify SBOMs
    assert!(dir.path().join("dist/proapp-2.3.4.spdx.json").is_file());
    assert!(dir.path().join("dist/proapp-2.3.4.cdx.json").is_file());

    // Verify split checksums and signing hook output
    assert!(
        dir.path()
            .join("dist/proapp_2.3.4_Linux_amd64.tar.gz.sha256")
            .is_file()
    );
    assert!(dir.path().join("dist/SHA256SUMS.sig").is_file());

    // Verify before & included after hooks ran
    assert!(dir.path().join("before-hook.marker").is_file());
    assert!(dir.path().join("after-hook.marker").is_file());
}

#[cfg(feature = "quickjs")]
#[test]
fn snapshot_nightly_and_partial_target_filtering_work() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig({
    project: { name: "filterapp", version: "1.0.0" },
    targets: [
        { os: "linux", arch: "x86_64" },
        { os: "macos", arch: "aarch64" },
    ],
    artifacts: [{ id: "app", path: "app-{os}-{arch}", matrix: true }],
    packages: [{ format: "binary", artifacts: ["app"] }],
    snapshot: { versionTemplate: "{{ .Version }}-snap" },
    nightly: { versionTemplate: "{{ .Version }}-nightly" },
});
"#,
    )
    .unwrap();

    let snap = run(
        dir.path(),
        &["plan", "--snapshot", "--target", "linux-x86_64"],
    );
    assert!(
        snap.status.success(),
        "snapshot plan failed: {}",
        String::from_utf8_lossy(&snap.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&snap.stdout).unwrap();
    assert_eq!(plan["project"]["version"], "1.0.0-snap");
    assert_eq!(plan["target"].as_array().unwrap().len(), 1);
    assert_eq!(plan["target"][0]["os"], "linux");

    let nightly = run(dir.path(), &["plan", "--nightly"]);
    assert!(nightly.status.success());
    let nplan: serde_json::Value = serde_json::from_slice(&nightly.stdout).unwrap();
    assert_eq!(nplan["project"]["version"], "1.0.0-nightly");
}

#[test]
fn changelog_cli_groups_commits_from_git_repo() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "test@example.org")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "test@example.org")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-b", "dev"]);
    fs::write(dir.path().join("a.txt"), "1").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "feat: add alpha"]);
    fs::write(dir.path().join("b.txt"), "2").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "fix: patch beta"]);
    fs::write(
        dir.path().join("vpack.toml"),
        r#"
schema = 1
[project]
name = "cl-demo"
version = "0.1.0"
[changelog]
sort = "asc"
[[changelog.groups]]
title = "Features"
regexp = "^feat:"
[[changelog.groups]]
title = "Fixes"
regexp = "^fix:"
"#,
    )
    .unwrap();

    let out = run(dir.path(), &["changelog"]);
    assert!(
        out.status.success(),
        "changelog failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let md = String::from_utf8(out.stdout).unwrap();
    assert!(md.contains("### Features"));
    assert!(md.contains("feat: add alpha"));
    assert!(md.contains("### Fixes"));
    assert!(md.contains("fix: patch beta"));
}
