//! Integration tests for first-class `vpack.ts` / `vpack.js` configs powered by `vaeljs-lite-core`.

use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("vpack binary must run")
}

#[cfg(feature = "quickjs")]
#[test]
fn vpack_ts_auto_discovers_and_packages_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"#!/bin/sh\necho hi\n").unwrap();
    fs::write(
        dir.path().join("shared.ts"),
        r#"
export interface Meta {
    name: string;
    version: string;
}
export const project: Meta = { name: "ts-hello", version: "1.4.2" };
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("vpack.ts"),
        r#"
import { project } from "./shared.ts";

export default defineConfig({
    project,
    dist: "out-dist",
    artifacts: [{ id: "hello", path: "hello" }],
    packages: [{ format: "tar.gz", artifacts: ["hello"] }],
    checksums: { algorithms: ["sha256", "blake3"] },
    hooks: {
        amendPlan(plan: Record<string, unknown>) {
            return plan;
        },
    },
});
"#,
    )
    .unwrap();

    let plan_out = run(dir.path(), &["plan"]);
    assert!(
        plan_out.status.success(),
        "plan failed: {}",
        String::from_utf8_lossy(&plan_out.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&plan_out.stdout).unwrap();
    assert_eq!(plan["project"]["name"], "ts-hello");
    assert_eq!(plan["project"]["version"], "1.4.2");

    let pkg_out = run(dir.path(), &["package"]);
    assert!(
        pkg_out.status.success(),
        "package failed: {}",
        String::from_utf8_lossy(&pkg_out.stderr)
    );
    assert!(dir.path().join("out-dist/ts-hello-1.4.2.tar.gz").is_file());
    assert!(dir.path().join("out-dist/SHA256SUMS").is_file());
    assert!(dir.path().join("out-dist/BLAKE3SUMS").is_file());
}

#[cfg(feature = "quickjs")]
#[test]
fn vpack_js_factory_and_lifecycle_hooks_run() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("bin-app"), b"hello-binary").unwrap();
    fs::write(
        dir.path().join("vpack.js"),
        r#"
import { writeTextFileSync } from "vael:fs";

export default (ctx) => ({
    project: {
        name: "js-factory",
        version: ctx.snapshot ? "0.0.0-snap" : "2.1.0",
    },
    artifacts: [{ id: "app", path: "bin-app" }],
    packages: [{ format: "zip", artifacts: ["app"] }],
    hooks: {
        beforeBuild() {
            writeTextFileSync("before-build.marker", "ran");
        },
        afterPackage() {
            writeTextFileSync("after-package.marker", "ran");
        },
    },
});
"#,
    )
    .unwrap();

    let snap_plan = run(dir.path(), &["plan", "--snapshot"]);
    assert!(
        snap_plan.status.success(),
        "snapshot plan failed: {}",
        String::from_utf8_lossy(&snap_plan.stderr)
    );
    let snap: serde_json::Value = serde_json::from_slice(&snap_plan.stdout).unwrap();
    assert_eq!(snap["project"]["version"], "0.0.0-snap");

    let pkg = run(dir.path(), &["package"]);
    assert!(
        pkg.status.success(),
        "package failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    assert!(dir.path().join("dist/js-factory-2.1.0.zip").is_file());
    assert_eq!(
        fs::read_to_string(dir.path().join("before-build.marker")).unwrap(),
        "ran"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("after-package.marker")).unwrap(),
        "ran"
    );
}

#[test]
fn init_and_schema_commands_work() {
    let dir = tempfile::tempdir().unwrap();

    let init_ts = run(dir.path(), &["init", "--ts", "--name", "demo-cli"]);
    assert!(
        init_ts.status.success(),
        "init --ts failed: {}",
        String::from_utf8_lossy(&init_ts.stderr)
    );
    let ts_src = fs::read_to_string(dir.path().join("vpack.ts")).unwrap();
    assert!(ts_src.contains("defineConfig"));
    assert!(ts_src.contains("demo-cli"));

    // Second init refuses to overwrite.
    let dup = run(dir.path(), &["init", "--ts"]);
    assert!(!dup.status.success());

    let dts = run(dir.path(), &["schema", "--dts"]);
    assert!(dts.status.success());
    assert!(String::from_utf8_lossy(&dts.stdout).contains("export interface VpackConfig"));

    let json_schema = run(dir.path(), &["schema", "--json"]);
    assert!(json_schema.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json_schema.stdout).unwrap();
    assert_eq!(parsed["title"], "Vaelpack Release Configuration");
}

#[cfg(feature = "quickjs")]
#[test]
fn define_config_factory_reads_files_dotenv_and_runs_custom_build_and_package_hooks() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".env"),
        "RELEASE_CHANNEL=canary\nAPP_DISPLAY=Vael-${RELEASE_CHANNEL}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"custom-cli","version":"3.1.4"}"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig((ctx) => {
    const pkg = ctx.readJson("package.json") as { name: string; version: string };
    const channel = ctx.envGet("RELEASE_CHANNEL", "stable");
    return {
        project: {
            name: pkg.name,
            version: `${pkg.version}-${channel}`,
        },
        artifacts: [
            {
                id: "app",
                path: "out/custom-cli.bin",
                build: {
                    run(bctx: { output: string; cwd: string; writeText: (p: string, s: string) => void; project: { version: string } }) {
                        bctx.writeText(bctx.output, `BIN:${bctx.project.version}:${bctx.cwd}`);
                    },
                },
            },
        ],
        packages: [
            {
                format: "custom",
                artifacts: ["app"],
                nameTemplate: "{{ .ProjectName }}-{{ .Version }}.vbundle",
                run(pctx: { dest: string; artifacts: string[]; readText: (p: string) => string; writeText: (p: string, s: string) => void }) {
                    const data = pctx.readText(pctx.artifacts[0]);
                    pctx.writeText(pctx.dest, `VBUNDLE[${data}]`);
                },
            },
        ],
        checksums: { algorithms: ["sha256"] },
    };
});
"#,
    )
    .unwrap();

    let out = run(dir.path(), &["package"]);
    assert!(
        out.status.success(),
        "custom build/package failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let bundle = dir.path().join("dist/custom-cli-3.1.4-canary.vbundle");
    assert!(bundle.is_file(), "missing custom bundle output");
    let contents = fs::read_to_string(&bundle).unwrap();
    assert!(contents.starts_with("VBUNDLE[BIN:3.1.4-canary:"));
    let sums = fs::read_to_string(dir.path().join("dist/SHA256SUMS")).unwrap();
    assert!(sums.contains("custom-cli-3.1.4-canary.vbundle"));
}
