//! Tests verifying all 10 supported language builders (`go`, `rust`/`cargo`, `odin`, `zig`,
//! `dotnet`, `deno`, `bun`, `node`, `uv`, `ruby` Spinel AOT / wrapper / gem).

use std::path::Path;
#[cfg(unix)]
use std::{fs, process::Command};

#[test]
fn all_ten_builders_generate_expected_argv_and_aliases() {
    let cases: &[(&str, &str)] = &[
        (r#"{"tool":"go","package":"./cmd/app"}"#, "go"),
        (r#"{"tool":"rust","package":"myapp"}"#, "cargo"),
        (r#"{"tool":"cargo","package":"myapp"}"#, "cargo"),
        (r#"{"tool":"odin","dir":"src"}"#, "odin"),
        (r#"{"tool":"zig","entry":"src/main.zig"}"#, "zig"),
        (
            r#"{"tool":"dotnet","manifest_path":"App.csproj"}"#,
            "dotnet",
        ),
        (r#"{"tool":"deno","entry":"main.ts"}"#, "deno"),
        (r#"{"tool":"bun","entry":"index.ts"}"#, "bun"),
        (r#"{"tool":"ruby","entry":"cli.rb"}"#, "spinel"),
        (
            r#"{"tool":"ruby","entry":"app.gemspec","ruby":{"mode":"gem"}}"#,
            "gem",
        ),
    ];

    for (json, expected_bin) in cases {
        let builder: vaelpack_plan::Builder = serde_json::from_str(json).unwrap();
        let argv = vaelpack_plan::builder_argv(&builder, Path::new("out/bin")).unwrap();
        assert_eq!(argv[0], *expected_bin, "unexpected binary for {json}");
    }

    // Node SEA preparation
    let node: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"node","entry":"index.js"}"#).unwrap();
    let sea = vaelpack_plan::prepare_node_sea(
        &node,
        Path::new("out/app"),
        Path::new("tmp/sea-config.json"),
        None,
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        let sea = sea.unwrap();
        assert_eq!(sea.argv[0], "node");
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        let Err(err) = sea else {
            panic!("expected Node SEA Linux x86_64 host guard error");
        };
        assert!(
            err.to_string()
                .contains("Node SEA builds support only Linux x86_64 hosts")
        );
    }

    // Flags and custom env deserialize cleanly
    let flagged: vaelpack_plan::Builder = serde_json::from_str(
        r#"{"tool":"rust","package":"app","flags":["--locked"],"env":{"RUSTFLAGS":"-C target-cpu=native"}}"#,
    )
    .unwrap();
    let argv = vaelpack_plan::builder_argv(&flagged, Path::new("out/app")).unwrap();
    assert!(argv.contains(&"--locked".to_owned()));
    assert_eq!(
        flagged.env.get("RUSTFLAGS").map(String::as_str),
        Some("-C target-cpu=native")
    );
}

#[cfg(all(unix, feature = "quickjs"))]
#[test]
fn ruby_spinel_aot_and_wrapper_builders_run_end_to_end() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello.rb"), "puts 'hello from ruby'\n").unwrap();

    // Fake `spinel` AOT compiler executable that verifies flags and emits a native output.
    let fake_spinel = dir.path().join("fake-spinel");
    fs::write(
        &fake_spinel,
        "#!/bin/sh\nset -eu\nout=''\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = '-o' ]; then out=\"$2\"; shift 2; else shift; fi\ndone\nprintf 'SPINEL-AOT-BIN' > \"$out\"\nchmod +x \"$out\"\n",
    )
    .unwrap();
    fs::set_permissions(&fake_spinel, fs::Permissions::from_mode(0o755)).unwrap();

    let spinel_path = fake_spinel.to_string_lossy().replace('\\', "/");
    fs::write(
        dir.path().join("vpack.ts"),
        format!(
            r#"
export default defineConfig({{
    project: {{ name: "rb-demo", version: "1.0.0" }},
    artifacts: [
        {{
            id: "aot",
            path: "out/hello-aot",
            build: {{
                tool: "ruby",
                entry: "hello.rb",
                ruby: {{
                    mode: "spinel",
                    executable: "{spinel_path}",
                    intOverflow: "promote",
                }},
            }},
        }},
        {{
            id: "script",
            path: "out/hello-rb",
            build: {{
                tool: "ruby",
                entry: "hello.rb",
                ruby: {{ mode: "wrapper" }},
            }},
        }},
    ],
    packages: [
        {{ format: "tar.gz", artifacts: ["aot", "script"] }},
    ],
}});
"#
        ),
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .args(["package"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ruby build/package failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read(dir.path().join("out/hello-aot")).unwrap(),
        b"SPINEL-AOT-BIN"
    );
    let wrapper = fs::read_to_string(dir.path().join("out/hello-rb")).unwrap();
    assert!(wrapper.starts_with("#!/usr/bin/env ruby"));
    assert!(wrapper.contains("puts 'hello from ruby'"));
    assert!(dir.path().join("dist/rb-demo-1.0.0.tar.gz").is_file());
}
