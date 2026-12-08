// Vaelget (vget + vpm): embedded cross-platform `.vpkg` archives, traditional
// archives, and a standalone `kind = "meta"` routing manifest.

export default defineConfig((ctx) => {
  const version = ctx.git.tag.replace(/^v/, "") || "0.2.0";
  return {
    project: {
      name: "vaelget",
      version,
      description: "Cross-platform universal package manager (vget + vpm)",
      homepage: "https://github.com/neotales/vaelget",
      license: "MIT",
      maintainer: "Neotales <ops@neotales.dev>",
    },
    dist: "dist",
    targets: [
      { os: "linux", arch: "x86_64" },
      { os: "linux", arch: "aarch64" },
      { os: "macos", arch: "aarch64" },
      { os: "windows", arch: "x86_64" },
    ],
    artifacts: [
      {
        id: "vget",
        path: "target/vpack/vget-{os}-{arch}",
        matrix: true,
        build: { tool: "rust", package: "vget" },
      },
      {
        id: "vpm",
        path: "target/vpack/vpm-{os}-{arch}",
        matrix: true,
        build: { tool: "rust", package: "vpm" },
      },
    ],
    packages: [
      {
        format: "vpkg",
        artifacts: ["vget", "vpm"],
        vpkg: {
          tags: ["package-manager", "cli", "vael"],
        },
      },
      {
        format: "tar.gz",
        artifacts: ["vget", "vpm"],
        wrapInDirectory: true,
        formatOverrides: [{ os: "windows", format: "zip" }],
      },
      {
        format: "vpkg",
        artifacts: [],
        vpkg: {
          id: "vaelget",
          kind: "meta",
          outputMode: "manifest",
          targets: [
            { os: "linux", arch: "x86_64", package: "vaelget-linux-x86_64" },
            { os: "linux", arch: "aarch64", package: "vaelget-linux-aarch64" },
            { os: "macos", arch: "aarch64", package: "vaelget-macos-aarch64" },
            { os: "windows", arch: "x86_64", package: "vaelget-windows-x86_64" },
          ],
        },
      },
    ],
    checksums: { algorithms: ["sha256", "blake3"] },
    sbom: { formats: ["spdx", "cyclonedx"] },
  };
});
