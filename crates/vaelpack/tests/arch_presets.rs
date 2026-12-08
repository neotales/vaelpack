//! Integration tests for normalized architectures (`amd64`, `arm64`, `x86`, ...),
//! ecosystem naming presets (`go`, `rust`, `dotnet`, `node`, `debian`, `rpm`, `scoop`),
//! per-arch overrides, and alias-aware `--target` filtering.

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
fn default_normalizes_aliases_to_vael_arches_and_supports_target_filter_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    fs::write(
        root.join("vpack.ts"),
        r#"
export default defineConfig({
  project: { name: "norm-cli", version: "1.0.0" },
  dist: "dist",
  targets: [
    { os: "linux", arch: "x86_64" },
    { os: "macos", arch: "aarch64" },
    { os: "windows", arch: "i686" },
  ],
  artifacts: [
    {
      id: "bin",
      path: "build/norm-{os}-{arch}",
      matrix: true,
      build: {
        run(ctx) {
          ctx.writeText(ctx.output, "binary");
        },
      },
    },
  ],
  packages: [
    {
      format: "tar.gz",
      artifacts: ["bin"],
      formatOverrides: [{ os: "windows", format: "zip" }],
    },
  ],
});
"#,
    )
    .unwrap();

    // Alias `--target linux-x86_64` matches normalized `linux-amd64`.
    let filtered = run_vpack(root, &["plan", "--target", "linux-x86_64"]);
    assert!(
        filtered.status.success(),
        "filtered plan failed: {}",
        String::from_utf8_lossy(&filtered.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&filtered.stdout).unwrap();
    assert_eq!(plan["target"].as_array().unwrap().len(), 1);
    assert_eq!(plan["target"][0]["arch"], "amd64");

    // Full build + package uses Vaelpack's normalized default arches: amd64, arm64, x86.
    let pkg = run_vpack(root, &["package"]);
    assert!(
        pkg.status.success(),
        "package failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    assert!(
        root.join("dist/norm-cli-1.0.0-linux-amd64.tar.gz")
            .is_file()
    );
    assert!(
        root.join("dist/norm-cli-1.0.0-macos-arm64.tar.gz")
            .is_file()
    );
    assert!(root.join("dist/norm-cli-1.0.0-windows-x86.zip").is_file());
}

#[test]
#[allow(clippy::too_many_lines)]
fn presets_and_per_arch_overrides_control_emitted_filenames_and_templates() {
    for (preset, amd64, arm64, x86) in [
        ("go", "amd64", "arm64", "386"),
        ("rust", "x86_64", "aarch64", "i686"),
        ("dotnet", "x64", "arm64", "x86"),
        ("node", "x64", "arm64", "ia32"),
        ("scoop", "64bit", "arm64", "32bit"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("vpack.ts"),
            format!(
                r#"
export default defineConfig({{
  project: {{ name: "preset-app", version: "2.0.0" }},
  dist: "dist",
  archPreset: "{preset}",
  targets: [
    {{ os: "linux", arch: "amd64" }},
    {{ os: "macos", arch: "arm64" }},
    {{ os: "windows", arch: "x86" }},
  ],
  artifacts: [
    {{
      id: "app",
      path: "build/app-{{os}}-{{arch}}",
      matrix: true,
      build: {{
        run(ctx) {{
          ctx.writeText(ctx.output, "ok");
        }},
      }},
    }},
  ],
  packages: [
    {{
      format: "tar.gz",
      artifacts: ["app"],
      nameTemplate: "{{{{ .ProjectName }}}}_{{{{ .Os }}}}_{{{{ .Arch }}}}",
      formatOverrides: [{{ os: "windows", format: "zip" }}],
    }},
  ],
}});
"#
            ),
        )
        .unwrap();

        let pkg = run_vpack(root, &["package"]);
        assert!(
            pkg.status.success(),
            "preset {preset} failed: {}",
            String::from_utf8_lossy(&pkg.stderr)
        );
        assert!(
            root.join(format!("dist/preset-app_linux_{amd64}.tar.gz"))
                .is_file(),
            "missing amd64 output for preset {preset}"
        );
        assert!(
            root.join(format!("dist/preset-app_macos_{arm64}.tar.gz"))
                .is_file(),
            "missing arm64 output for preset {preset}"
        );
        assert!(
            root.join(format!("dist/preset-app_windows_{x86}.zip"))
                .is_file(),
            "missing x86 output for preset {preset}"
        );
    }

    // Custom archOverrides layered on top of a preset (supporting both canonical & alias keys).
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("vpack.ts"),
        r#"
export default defineConfig({
  project: { name: "custom-app", version: "1.2.3" },
  dist: "dist",
  archPreset: "go",
  archOverrides: {
    amd64: "x64-v3",
    aarch64: "apple-silicon",
  },
  targets: [
    { os: "linux", arch: "amd64" },
    { os: "macos", arch: "arm64" },
    { os: "windows", arch: "x86" },
  ],
  artifacts: [
    {
      id: "app",
      path: "build/app-{os}-{arch}",
      matrix: true,
      build: {
        run(ctx) {
          ctx.writeText(ctx.output, "ok");
        },
      },
    },
  ],
  packages: [
    { format: "tar.gz", artifacts: ["app"] },
  ],
});
"#,
    )
    .unwrap();

    let pkg = run_vpack(root, &["package"]);
    assert!(
        pkg.status.success(),
        "override test failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    assert!(
        root.join("dist/custom-app-1.2.3-linux-x64-v3.tar.gz")
            .is_file()
    );
    assert!(
        root.join("dist/custom-app-1.2.3-macos-apple-silicon.tar.gz")
            .is_file()
    );
    // Un-overridden x86 falls back to the active `go` preset (`386`).
    assert!(
        root.join("dist/custom-app-1.2.3-windows-386.tar.gz")
            .is_file()
    );
}
