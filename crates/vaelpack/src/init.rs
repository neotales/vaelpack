//! `vpack init` and `vpack schema` CLI subcommands.

use std::path::Path;

const VPACK_DTS: &str = include_str!("../../../types/vpack.d.ts");

pub(crate) fn run_schema(
    args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut format = "dts";
    for arg in args {
        match arg.as_str() {
            "--dts" => format = "dts",
            "--json" => format = "json",
            _ => return Err(format!("unknown schema option {arg}").into()),
        }
    }
    if format == "dts" {
        print!("{VPACK_DTS}");
    } else {
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "Vaelpack Release Configuration",
            "type": "object",
            "required": ["project"],
            "properties": {
                "schema": { "type": "integer", "const": 1 },
                "dist": { "type": "string", "default": "dist" },
                "project": {
                    "type": "object",
                    "required": ["name", "version"],
                    "properties": {
                        "name": { "type": "string" },
                        "version": { "type": "string" }
                    }
                },
                "targets": { "type": "array" },
                "arch_preset": { "type": "string", "enum": ["vael", "go", "rust", "dotnet", "node", "debian", "rpm", "pacman", "winget", "scoop"] },
                "arch_overrides": { "type": "object" },
                "artifacts": { "type": "array" },
                "packages": { "type": "array" },
                "checksums": { "type": "object" },
                "sbom": { "type": "object" },
                "changelog": { "type": "object" },
                "sign": { "type": "object" },
                "hooks": { "type": "object" },
                "announce": { "type": "object" }
            }
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&schema).map_err(|_| "cannot serialize JSON schema")?
        );
    }
    Ok(())
}

pub(crate) fn run_init(
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut format = "ts";
    let mut name = "my-app".to_owned();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ts" => format = "ts",
            "--js" => format = "js",
            "--toml" => format = "toml",
            "--yaml" | "--yml" => format = "yaml",
            "--name" => name = args.next().ok_or("missing --name value")?,
            _ => return Err(format!("unknown init option {arg}").into()),
        }
    }
    let (filename, contents) = template_for(format, &name);
    let path = Path::new(filename);
    if path.exists() {
        return Err(format!("{filename} already exists").into());
    }
    std::fs::write(path, contents)?;
    println!("created {filename}");
    Ok(())
}

fn template_for(format: &str, name: &str) -> (&'static str, String) {
    match format {
        "ts" => (
            "vpack.ts",
            format!(
                "// Run `vpack schema --dts > vpack.d.ts` for full TypeScript autocomplete.\n\
                 export default defineConfig({{\n\
                 \x20 project: {{\n\
                 \x20   name: \"{name}\",\n\
                 \x20   version: \"0.1.0\",\n\
                 \x20 }},\n\
                 \x20 dist: \"dist\",\n\
                 \x20 targets: [\n\
                 \x20   {{ os: \"linux\", arch: \"amd64\" }},\n\
                 \x20   {{ os: \"linux\", arch: \"arm64\" }},\n\
                 \x20   {{ os: \"macos\", arch: \"arm64\" }},\n\
                 \x20   {{ os: \"windows\", arch: \"amd64\" }},\n\
                 \x20 ],\n\
                 \x20 artifacts: [\n\
                 \x20   {{\n\
                 \x20     id: \"{name}\",\n\
                 \x20     path: \"target/vpack/{name}-{{os}}-{{arch}}\",\n\
                 \x20     matrix: true,\n\
                 \x20     build: {{ tool: \"cargo\" }},\n\
                 \x20   }},\n\
                 \x20 ],\n\
                 \x20 packages: [\n\
                 \x20   {{ format: \"tar.gz\", artifacts: [\"{name}\"] }},\n\
                 \x20   {{ format: \"zip\", artifacts: [\"{name}\"] }},\n\
                 \x20 ],\n\
                 \x20 checksums: {{ algorithms: [\"sha256\", \"blake3\"] }},\n\
                 }});\n"
            ),
        ),
        "js" => (
            "vpack.js",
            format!(
                "export default defineConfig({{\n\
                 \x20 project: {{ name: \"{name}\", version: \"0.1.0\" }},\n\
                 \x20 dist: \"dist\",\n\
                 \x20 targets: [{{ os: \"linux\", arch: \"amd64\" }}],\n\
                 \x20 artifacts: [{{ id: \"{name}\", path: \"{name}\" }}],\n\
                 \x20 packages: [{{ format: \"tar.gz\", artifacts: [\"{name}\"] }}],\n\
                 \x20 checksums: {{ algorithms: [\"sha256\"] }},\n\
                 }});\n"
            ),
        ),
        "toml" => (
            "vpack.toml",
            format!(
                "schema = 1\ndist = \"dist\"\n\n[project]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                 [checksum]\nalgorithms = [\"sha256\"]\n\n[[artifact]]\nid = \"{name}\"\npath = \"{name}\"\n\n\
                 [[package]]\nformat = \"tar.gz\"\nartifacts = [\"{name}\"]\n"
            ),
        ),
        "yaml" => (
            "vpack.yaml",
            format!(
                "schema: 1\ndist: dist\nproject:\n  name: {name}\n  version: 0.1.0\n\
                 checksum:\n  algorithms:\n    - sha256\n\
                 artifact:\n  - id: {name}\n    path: {name}\n\
                 package:\n  - format: tar.gz\n    artifacts:\n      - {name}\n"
            ),
        ),
        _ => unreachable!(),
    }
}
