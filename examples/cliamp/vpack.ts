// cliamp: cross-compile Go binary matrix and embed binaries + terminal menu
// entry directly inside per-platform `.vpkg` archives.

export default defineConfig({
  project: {
    name: "cliamp",
    version: "1.0.0",
    description: "Winamp-inspired terminal music player",
    homepage: "https://github.com/bjarneo/cliamp",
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
      id: "cliamp",
      path: "build/cliamp-{os}-{arch}",
      matrix: true,
      build: { tool: "go", package: "./cmd/cliamp" },
    },
  ],
  packages: [
    {
      format: "vpkg",
      artifacts: ["cliamp"],
      vpkg: {
        tags: ["audio", "tui", "music"],
        install: {
          bins: [{ src: "bin/cliamp", name: "cliamp" }],
          menuEntries: [
            {
              name: "Cliamp",
              exec: "cliamp",
              comment: "Terminal music player",
              categories: ["AudioVideo", "Audio", "Player"],
              terminal: true,
            },
          ],
        },
      },
    },
  ],
  checksums: { algorithms: ["sha256"] },
});
