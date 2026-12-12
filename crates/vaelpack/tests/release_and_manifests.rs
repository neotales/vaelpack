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
