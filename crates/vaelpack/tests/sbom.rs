//! Experimental file-inventory CLI and explicitly selected schema lane.
use std::process::Command;
#[cfg(target_os = "linux")]
use std::{fs, path::Path};

#[cfg(target_os = "linux")]
fn command(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vpack"));
    command.current_dir(dir).args([
        "experimental-sbom",
        "--name",
        "Inventory \"test\"",
        "--namespace",
        "urn:uuid:00000000-0000-4000-8000-000000000001",
        "--author",
        "Example Author",
        "--created",
        "2024-02-29T12:34:56Z",
        "--out",
        "inventory.json",
    ]);
    command
}

#[cfg(target_os = "linux")]
#[test]
fn cargo_lock_inventory_lists_identities_without_sources_or_graph() {
    let dir = tempfile::tempdir().unwrap();
    let lock = r#"version = 4
[[package]]
name = "same"
version = "1.0.0"
source = "secret-source-1"
[[package]]
name = "same"
version = "1.0.0"
source = "secret-source-2"
[[package]]
name = "same"
version = "1.0.0"
[[package]]
name = "same"
version = "2.0.0"
dependencies = ["private-dependency"]
"#;
    fs::write(dir.path().join("Cargo.lock"), lock).unwrap();
    let result = command(dir.path())
        .env("PATH", "")
        .args(["--cargo-lock", "Cargo.lock"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let bytes = fs::read(dir.path().join("inventory.json")).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("secret-source"));
    assert!(!text.contains("private-dependency"));
    let document: serde_json::Value = serde_json::from_str(&text).unwrap();
    let packages = document["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 4);
    assert_eq!(packages[3]["versionInfo"], "2.0.0");
    for (index, package) in packages.iter().enumerate() {
        assert_eq!(package["SPDXID"], format!("SPDXRef-Package-{}", index + 1));
        assert_eq!(package["filesAnalyzed"], false);
        assert_eq!(package["licenseDeclared"], "NOASSERTION");
        assert_eq!(
            document["relationships"][index]["relationshipType"],
            "DESCRIBES"
        );
        assert!(package.get("checksums").is_none());
    }
    assert_eq!(document["relationships"].as_array().unwrap().len(), 4);
    fs::remove_file(dir.path().join("inventory.json")).unwrap();
    assert!(
        command(dir.path())
            .args(["--cargo-lock", "Cargo.lock"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        text,
        fs::read_to_string(dir.path().join("inventory.json")).unwrap()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn cargo_lock_limits_fail_without_output() {
    use std::fmt::Write;
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("Cargo.lock");
    let oversized = fs::File::create(&lock).unwrap();
    oversized.set_len(8 * 1024 * 1024 + 1).unwrap();
    assert!(
        !command(dir.path())
            .args(["--cargo-lock", "Cargo.lock"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!dir.path().join("inventory.json").exists());

    let mut contents = String::from("version = 4\n");
    for index in 0..10_001 {
        write!(
            contents,
            "[[package]]\nname='pkg{index}'\nversion='1.0.0'\n"
        )
        .unwrap();
    }
    fs::write(lock, contents).unwrap();
    assert!(
        !command(dir.path())
            .args(["--cargo-lock", "Cargo.lock"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!dir.path().join("inventory.json").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn cargo_lock_invalid_input_never_writes_or_exposes_source() {
    let dir = tempfile::tempdir().unwrap();
    for lock in [
        "version = 5\n[[package]]\nname='a'\nversion='1.0.0'",
        "version = 4\n[[package]]\nname='a'\nversion='bad'",
        "version = 4\n[[package]]\nname='a'\nversion='1.0.0'\nsource='secret-source'\n[[package]]\nname='a'\nversion='1.0.0'\nsource='secret-source'",
        "version = 4\n[[package]]\nname = 'secret-source",
        "version = 4\n[[package]]\nname='a'\nversion='1.0.0'\nsource=42",
        "version = 4\n[[package]]\nname='a'\nversion='1.0.0'\ndependencies=42",
        "version = 4\n[[package]]\nname='a'\nversion='1.0.0'\nchecksum='bad'",
    ] {
        fs::write(dir.path().join("Cargo.lock"), lock).unwrap();
        let result = command(dir.path())
            .args(["--cargo-lock", "Cargo.lock"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("secret-source"));
        assert!(!dir.path().join("inventory.json").exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn cargo_lock_respects_output_and_selection_guards() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Cargo.lock"),
        "version = 3\n[[package]]\nname='a'\nversion='1.0.0'\n",
    )
    .unwrap();
    symlink("Cargo.lock", dir.path().join("link")).unwrap();
    for args in [
        vec!["--cargo-lock", "link"],
        vec!["--cargo-lock", "../Cargo.lock"],
        vec!["--cargo-lock", "Cargo.lock", "--file", "Cargo.lock"],
    ] {
        assert!(
            !command(dir.path())
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!dir.path().join("inventory.json").exists());
    }
    fs::write(dir.path().join("inventory.json"), b"keep").unwrap();
    assert!(
        !command(dir.path())
            .args(["--cargo-lock", "Cargo.lock"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        fs::read(dir.path().join("inventory.json")).unwrap(),
        b"keep"
    );
}

#[test]
fn help_states_inventory_and_caller_obligations() {
    let help = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .arg("--help")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&help.stdout);
    for statement in [
        "selected file inventory only",
        "no dependency discovery",
        "trusted procfs",
        "temporary directory",
        "single relative filenames",
        "never overwritten",
        "mixed snapshot",
        "--author must name the actual person who created the document, not an organization or project",
        "actual document creation time",
        "globally unique namespace for each changed document",
    ] {
        assert!(
            text.contains(statement),
            "missing help statement: {statement}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn inventory_has_exact_hashes_unique_references_and_no_discovered_licenses() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("b.bin"), b"").unwrap();
    fs::write(dir.path().join("a.bin"), b"abc").unwrap();
    let output = command(dir.path())
        .args(["--file", "b.bin", "--file", "a.bin"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(dir.path().join("inventory.json")).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(document["name"], "Inventory \"test\"");
    assert_eq!(
        document["creationInfo"]["creators"][0],
        "Person: Example Author"
    );
    assert_eq!(
        document["creationInfo"]["creators"][1],
        format!("Tool: vpack-{}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(document["files"][0]["fileName"], "./a.bin");
    assert_eq!(
        document["files"][0]["checksums"][0]["checksumValue"],
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        document["files"][0]["checksums"][1]["checksumValue"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        document["files"][1]["checksums"][0]["checksumValue"],
        "da39a3ee5e6b4b0d3255bfef95601890afd80709"
    );
    assert_eq!(
        document["files"][1]["checksums"][1]["checksumValue"],
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(document["files"][0]["licenseConcluded"], "NOASSERTION");
    assert!(document.get("packages").is_none());
    for index in 0..2 {
        assert_eq!(
            document["relationships"][index]["spdxElementId"],
            "SPDXRef-DOCUMENT"
        );
        assert_eq!(
            document["relationships"][index]["relationshipType"],
            "DESCRIBES"
        );
        assert_eq!(
            document["relationships"][index]["relatedSpdxElement"],
            document["files"][index]["SPDXID"]
        );
    }
    assert_ne!(
        document["files"][0]["SPDXID"],
        document["files"][1]["SPDXID"]
    );
    fs::remove_file(dir.path().join("inventory.json")).unwrap();
    assert!(
        command(dir.path())
            .args(["--file", "a.bin", "--file", "b.bin"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(bytes, fs::read(dir.path().join("inventory.json")).unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn preflight_refuses_missing_aliases_and_existing_output() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), b"abc").unwrap();
    fs::hard_link(dir.path().join("a"), dir.path().join("hard")).unwrap();
    symlink("a", dir.path().join("sym")).unwrap();
    for files in [
        vec!["--file", "a", "--file", "missing"],
        vec!["--file", "a", "--file", "hard"],
        vec!["--file", "sym"],
        vec!["--file", "../outside"],
        vec!["--file", "inventory.json"],
    ] {
        assert!(
            !command(dir.path())
                .args(files)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!dir.path().join("inventory.json").exists());
    }
    fs::write(dir.path().join("inventory.json"), b"keep").unwrap();
    assert!(
        !command(dir.path())
            .args(["--file", "a"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        fs::read(dir.path().join("inventory.json")).unwrap(),
        b"keep"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn input_failures_identify_the_file_and_chain_the_cause_without_output() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), b"secret file content").unwrap();
    let missing = command(dir.path())
        .args(["--file", "a", "--file", "missing"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(
        stderr.contains("cannot inspect input \"missing\""),
        "{stderr}"
    );
    assert!(stderr.contains("caused by:"), "{stderr}");
    assert!(!stderr.contains("secret file content"));
    assert!(!dir.path().join("inventory.json").exists());

    fs::write(dir.path().join("z"), b"secret file content").unwrap();
    fs::set_permissions(dir.path().join("z"), fs::Permissions::from_mode(0o0)).unwrap();
    let unreadable = command(dir.path())
        .args(["--file", "a", "--file", "z"])
        .output()
        .unwrap();
    fs::set_permissions(dir.path().join("z"), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!unreadable.status.success());
    let stderr = String::from_utf8_lossy(&unreadable.stderr);
    assert!(stderr.contains("cannot snapshot input \"z\""), "{stderr}");
    assert!(stderr.contains("caused by: cannot read asset"), "{stderr}");
    assert!(stderr.contains("Permission denied"), "{stderr}");
    assert!(!stderr.contains("secret file content"));
    assert!(!dir.path().join("inventory.json").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn concurrent_creators_never_replace_one_another() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), b"abc").unwrap();
    let mut first = command(dir.path()).args(["--file", "a"]).spawn().unwrap();
    let mut second = command(dir.path()).args(["--file", "a"]).spawn().unwrap();
    let successes =
        u8::from(first.wait().unwrap().success()) + u8::from(second.wait().unwrap().success());
    assert_eq!(successes, 1);
    let bytes = fs::read(dir.path().join("inventory.json")).unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_ok());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires VPACK_TEST_SPDX_PYTHON with jsonschema and VPACK_TEST_SPDX_SCHEMA containing trusted official SPDX 2.3 schema"]
fn spdx_external_schema_validation() {
    let python =
        std::env::var_os("VPACK_TEST_SPDX_PYTHON").expect("VPACK_TEST_SPDX_PYTHON is required");
    let schema =
        std::env::var_os("VPACK_TEST_SPDX_SCHEMA").expect("VPACK_TEST_SPDX_SCHEMA is required");
    assert!(
        Path::new(&python).is_absolute(),
        "validator path must be absolute"
    );
    assert!(
        Path::new(&schema).is_absolute(),
        "schema path must be absolute"
    );
    assert_eq!(
        vaelpack_checksum::hash("sha256", Path::new(&schema)).unwrap(),
        "239208b7ac287b3cf5d9a9af23f9d69863971102a5e1587a27a398b43490b89b",
        "schema must match the official SPDX 2.3 release schema"
    );
    let schema_json: serde_json::Value =
        serde_json::from_slice(&fs::read(&schema).unwrap()).unwrap();
    assert!(
        !contains_ref(&schema_json),
        "schema has external or local references"
    );
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), b"abc").unwrap();
    assert!(
        command(dir.path())
            .args(["--file", "a"])
            .status()
            .unwrap()
            .success()
    );
    let cargo_dir = tempfile::tempdir().unwrap();
    fs::write(
        cargo_dir.path().join("Cargo.lock"),
        "version = 4\n[[package]]\nname = 'example'\nversion = '1.0.0'\n",
    )
    .unwrap();
    assert!(
        command(cargo_dir.path())
            .args(["--cargo-lock", "Cargo.lock"])
            .status()
            .unwrap()
            .success()
    );
    let script = r"
import json, sys
import jsonschema
with open(sys.argv[1], encoding='utf8') as f: schema = json.load(f)
with open(sys.argv[2], encoding='utf8') as f: document = json.load(f)
assert schema.get('title') == 'SPDX 2.3'
jsonschema.Draft7Validator.check_schema(schema)
validator = jsonschema.Draft7Validator(schema)
validator.validate(document)
del document['spdxVersion']
assert not validator.is_valid(document), 'validator did not reject invalid document'
";
    for inventory in [
        dir.path().join("inventory.json"),
        cargo_dir.path().join("inventory.json"),
    ] {
        let status = Command::new(&python)
            .args(["-I", "-c", script])
            .arg(&schema)
            .arg(inventory)
            .status()
            .expect("validator must be executable");
        assert!(status.success(), "external schema validation failed");
    }
}

#[cfg(target_os = "linux")]
fn contains_ref(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            map.contains_key("$ref") || map.values().any(contains_ref)
        }
        serde_json::Value::Array(values) => values.iter().any(contains_ref),
        _ => false,
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
#[ignore = "schema lane requires Linux"]
fn spdx_external_schema_validation() {
    panic!("schema lane requires Linux");
}
