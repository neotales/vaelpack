// duff manifest-only (`kind = "external"`): wraps upstream tarballs with
// mandatory SHA-256 verification without storing binaries inside `.vpkg`.

export default defineConfig({
  project: {
    name: "duff",
    version: "0.5.2",
    description: "Quickly find duplicate files",
    homepage: "https://github.com/elmindreda/duff",
    license: "Zlib",
  },
  dist: "dist",
  artifacts: [],
  packages: [
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "duff",
        kind: "external",
        outputMode: "manifest",
        tags: ["cli", "files", "dedupe"],
        sources: [
          {
            os: "linux",
            arch: "x86_64",
            url: "https://example.org/releases/duff/duff-0.5.2-linux-x86_64.tar.gz",
            sha256: "5555555555555555555555555555555555555555555555555555555555555555",
            format: "tar.gz",
            stripComponents: 1,
            members: ["bin/duff"],
            verifyBin: "bin/duff",
          },
          {
            os: "macos",
            arch: "arm64",
            url: "https://example.org/releases/duff/duff-0.5.2-macos-arm64.tar.gz",
            sha256: "6666666666666666666666666666666666666666666666666666666666666666",
            format: "tar.gz",
            stripComponents: 1,
            members: ["bin/duff"],
            verifyBin: "bin/duff",
          },
        ],
        install: {
          bins: [{ src: "bin/duff", name: "duff" }],
        },
      },
    },
  ],
});
