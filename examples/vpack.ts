// Example full-featured Vaelpack TypeScript configuration (`vpack.ts`).
// Run `vpack schema --dts > vpack.d.ts` for IDE autocomplete and type checking.
// Supports `vael:*` built-in modules, relative `.ts` imports, and async config factories.

export default defineConfig((ctx) => {
  const version = ctx.snapshot
    ? `0.0.0-snapshot-${ctx.git.shortCommit || "dev"}`
    : (ctx.envGet("APP_VERSION") || ctx.git.tag.replace(/^v/, "") || "1.0.0");

  // You can also read dynamic metadata directly from disk using `ctx`:
  // const pkg = ctx.readJson<{ name: string; version: string }>("package.json");
  // const cwd = ctx.cwd;

  return {
    project: {
      name: "demo-cli",
      version,
      description: "Example cross-platform CLI packaged with Vaelpack",
      homepage: "https://example.org/demo-cli",
      license: "MIT",
      maintainer: "Neotales <release@example.org>",
    },
    dist: "dist",
    // Normalized default arches: amd64, arm64, x86, arm, riscv64.
    // Optionally pick a preset ("vael" | "go" | "rust" | "dotnet" | "node" | "debian" | "rpm" | "pacman" | "winget" | "scoop")
    // or override specific arches via `archOverrides: { amd64: "x64" }`.
    targets: [
      { os: "linux", arch: "amd64" },
      { os: "linux", arch: "arm64" },
      { os: "macos", arch: "arm64" },
      { os: "windows", arch: "amd64" },
    ],
    artifacts: [
      {
        id: "demo-cli",
        path: "target/vpack/demo-cli-{os}-{arch}",
        matrix: true,
        build: {
          tool: "rust",
        },
      },
    ],
    packages: [
      {
        format: "tar.gz",
        artifacts: ["demo-cli"],
        wrapInDirectory: true,
      },
      {
        format: "zip",
        artifacts: ["demo-cli"],
      },
    ],
    checksums: {
      algorithms: ["sha256", "blake3"],
      split: false,
    },
    sbom: {
      formats: ["spdx", "cyclonedx"],
      author: "Neotales Release Automation",
    },
    changelog: {
      sort: "asc",
      groups: [
        { title: "Features", regexp: "^feat" },
        { title: "Bug Fixes", regexp: "^fix" },
        { title: "Documentation", regexp: "^docs" },
      ],
      exclude: ["^chore\\(deps\\):", "^Merge "],
    },
    hooks: {
      amendPlan(plan) {
        return plan;
      },
    },
  };
});
