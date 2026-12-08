// Vaelget manifest-only (`kind = "external"`): downloads upstream GitHub release
// archives with mandatory SHA-256 verification and installs `vget` and `vpm`.

export default defineConfig({
  project: {
    name: "vaelget",
    version: "0.2.0",
    description: "Cross-platform universal package manager (vget + vpm)",
    homepage: "https://github.com/neotales/vaelget",
    license: "MIT",
  },
  dist: "dist",
  artifacts: [],
  packages: [
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "vaelget",
        kind: "external",
        outputMode: "manifest",
        tags: ["package-manager", "vael"],
        sources: [
          {
            os: "linux",
            arch: "x86_64",
            github: {
              repo: "neotales/vaelget",
              tag: "v0.2.0",
              asset: "vaelget-0.2.0-linux-x86_64.tar.gz",
            },
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
            format: "tar.gz",
            stripComponents: 1,
            members: ["vget", "vpm"],
            verifyBin: "vget",
          },
          {
            os: "windows",
            arch: "x86_64",
            github: {
              repo: "neotales/vaelget",
              tag: "v0.2.0",
              asset: "vaelget-0.2.0-windows-x86_64.zip",
            },
            sha256: "1111111111111111111111111111111111111111111111111111111111111111",
            format: "zip",
            members: ["vget.exe", "vpm.exe"],
            verifyBin: "vget.exe",
          },
        ],
        install: {
          bins: [
            { src: "vget", name: "vget" },
            { src: "vpm", name: "vpm" },
          ],
        },
      },
    },
  ],
});
