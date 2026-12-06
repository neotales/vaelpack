//! End-to-end integration tests for Vaelget `.vpkg` packaging, inspection,
//! and static registry publishing via the `vendor/vaelget` submodule crates.

#![cfg(all(feature = "quickjs", feature = "vaelget"))]

use std::{fs, path::Path, process::Command};

fn run_vpack(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn vpack")
}

#[test]
#[allow(clippy::too_many_lines)]
fn vpkg_package_meta_inspect_and_publish_to_vaelget_registry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(
        root.join("scripts/install.js"),
        "export default function install(ctx) { ctx.installBin('bin/vtool', 'vtool'); }\n",
    )
    .unwrap();
    fs::write(root.join("README.txt"), "hello vaelget\n").unwrap();

    fs::write(
        root.join("vpack.ts"),
        r##"
export default defineConfig((ctx) => ({
  project: {
    name: "vtool",
    version: "1.4.0",
    description: "Vaelget packaged tool",
    homepage: "https://example.org/vtool",
    license: "MIT",
    maintainer: "Neotales <ops@neotales.dev>",
  },
  dist: "dist",
  targets: [
    { os: "linux", arch: "x86_64" },
    { os: "windows", arch: "x86_64" },
  ],
  artifacts: [
    {
      id: "vtool-linux",
      path: "build/vtool",
      target: { os: "linux", arch: "x86_64" },
      build: {
        run(bctx) {
          bctx.writeText(bctx.output, "#!/bin/sh\necho vtool 1.4.0\n");
        },
      },
    },
    {
      id: "vtool-win",
      path: "build/vtool.exe",
      target: { os: "windows", arch: "x86_64" },
      build: {
        run(bctx) {
          bctx.writeText(bctx.output, "MZ-vtool-1.4.0");
        },
      },
    },
  ],
  packages: [
    {
      format: "vpkg",
      target: { os: "linux", arch: "x86_64" },
      artifacts: ["vtool-linux"],
      files: [{ src: "README.txt", dst: "share/README.txt" }],
      vpkg: {
        id: "vtool-linux-x86_64",
        installScript: "scripts/install.js",
        tags: ["cli", "vael"],
      },
    },
    {
      format: "ngp",
      target: { os: "windows", arch: "x86_64" },
      artifacts: ["vtool-win"],
      vpkg: {
        id: "vtool-windows-x86_64",
        tags: ["cli", "windows"],
      },
    },
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "vtool",
        kind: "meta",
        outputMode: "manifest",
        targets: [
          { os: "linux", arch: "x86_64", package: "vtool-linux-x86_64" },
          { os: "windows", arch: "x86_64", package: "vtool-windows-x86_64" },
          {
            os: "macos",
            arch: "any",
            ospm: { provider: "brew", package: "vtool" },
          },
        ],
      },
    },
  ],
}));
"##,
    )
    .unwrap();

    let pkg = run_vpack(root, &["package"]);
    assert!(
        pkg.status.success(),
        "vpack package failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pkg.stdout),
        String::from_utf8_lossy(&pkg.stderr)
    );

    let linux_vpkg = root.join("dist/vtool-linux-x86_64-1.4.0-linux-x86_64.vpkg");
    let win_vpkg = root.join("dist/vtool-windows-x86_64-1.4.0-windows-x86_64.vpkg");
    let meta_toml = root.join("dist/vtool-1.4.0.toml");
    assert!(linux_vpkg.is_file(), "missing {}", linux_vpkg.display());
    assert!(win_vpkg.is_file(), "missing {}", win_vpkg.display());
    assert!(meta_toml.is_file(), "missing {}", meta_toml.display());

    // Inspect via `vpack vpkg inspect`.
    let inspect = run_vpack(root, &["vpkg", "inspect", linux_vpkg.to_str().unwrap()]);
    assert!(
        inspect.status.success(),
        "vpack vpkg inspect failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let info: serde_json::Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(info["manifest"]["package"]["id"], "vtool-linux-x86_64");
    assert_eq!(info["manifest"]["package"]["version"], "1.4.0");
    assert_eq!(info["manifest_only"], false);
    let entries: Vec<&str> = info["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(entries.contains(&"files/bin/vtool"));
    assert!(entries.contains(&"files/share/README.txt"));
    assert!(entries.contains(&"scripts/install.js"));
    assert!(entries.contains(&"CHECKSUMS.sha256"));

    // Publish everything into a local Vaelget static registry.
    let reg_dir = root.join("registry");
    let pub_out = run_vpack(
        root,
        &[
            "publish",
            "--to",
            "vaelget",
            "--registry",
            reg_dir.to_str().unwrap(),
            "--init",
            "--name",
            "smoke-registry",
            "--base-url",
            "https://pkg.neotales.dev",
        ],
    );
    assert!(
        pub_out.status.success(),
        "vpack publish --to vaelget failed: {}",
        String::from_utf8_lossy(&pub_out.stderr)
    );
    let records: serde_json::Value = serde_json::from_slice(&pub_out.stdout).unwrap();
    assert_eq!(records.as_array().unwrap().len(), 3);
    assert!(reg_dir.join("registry.toml").is_file());

    // Resolve metapackage directly through vaelget-registry!
    let target = vaelpack_plan::vaelget_core::TargetTriple::new(
        vaelpack_plan::vaelget_core::TargetOs::Linux,
        vaelpack_plan::vaelget_core::TargetArch::X86_64,
        None,
    )
    .unwrap();
    let id = vaelpack_plan::vaelget_core::PackageId::new("vtool").unwrap();
    let client =
        vaelpack_plan::vaelget_registry::RegistryClient::open(reg_dir.to_str().unwrap()).unwrap();
    let resolved = client
        .resolve(&id, None, &target)
        .expect("resolve metapackage from local vaelget registry");
    match resolved {
        vaelpack_plan::vaelget_registry::ResolvedArtifact::Vpkg { id, version, .. } => {
            assert_eq!(id.as_str(), "vtool-linux-x86_64");
            assert_eq!(version, "1.4.0");
        }
        other => panic!("expected concrete Vpkg resolution, got {other:?}"),
    }
}
