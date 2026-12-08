// Vaelrun: simplest single-binary embedded `.vpkg` + `tar.gz`/`zip` matrix build.

export default defineConfig({
  project: {
    name: "vaelrun",
    version: "0.4.0",
    description: "Fast script and task runner",
    homepage: "https://github.com/neotales/vaelrun",
    license: "MIT",
  },
  dist: "dist",
  targets: [
    { os: "linux", arch: "x86_64" },
    { os: "macos", arch: "aarch64" },
    { os: "windows", arch: "x86_64" },
  ],
  artifacts: [
    {
      id: "vaelrun",
      path: "target/vpack/vaelrun-{os}-{arch}",
      matrix: true,
      build: { tool: "rust" },
    },
  ],
  packages: [
    { format: "vpkg", artifacts: ["vaelrun"] },
    {
      format: "tar.gz",
      artifacts: ["vaelrun"],
      formatOverrides: [{ os: "windows", format: "zip" }],
    },
  ],
  checksums: { algorithms: ["sha256"] },
});
