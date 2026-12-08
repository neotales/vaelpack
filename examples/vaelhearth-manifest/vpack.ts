// Vaelhearth manifest-only `.vpkg` container (`kind = "external"`, `outputMode = "archive"`):
// ships a tiny checksum-verified `.vpkg` without embedding upstream binaries.

export default defineConfig({
  project: {
    name: "vaelhearth",
    version: "0.3.0",
    description: "Multi-version runtime and environment manager",
    homepage: "https://github.com/neotales/vaelhearth",
    license: "MIT",
  },
  dist: "dist",
  artifacts: [],
  packages: [
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "vaelhearth",
        kind: "external",
        outputMode: "archive",
        tags: ["toolchains", "env", "versions"],
        sources: [
          {
            os: "linux",
            arch: "x86_64",
            url: "https://github.com/neotales/vaelhearth/releases/download/v0.3.0/vaelhearth-0.3.0-linux-x86_64.tar.zst",
            sha256: "2222222222222222222222222222222222222222222222222222222222222222",
            format: "tar.zst",
            verifyBin: "vhearth",
          },
          {
            os: "macos",
            arch: "aarch64",
            url: "https://github.com/neotales/vaelhearth/releases/download/v0.3.0/vaelhearth-0.3.0-macos-aarch64.tar.gz",
            sha256: "3333333333333333333333333333333333333333333333333333333333333333",
            format: "tar.gz",
            verifyBin: "vhearth",
          },
        ],
        install: {
          bins: [{ src: "vhearth", name: "vhearth" }],
        },
      },
    },
  ],
});
