// cliamp manifest-only (`kind = "external"`): pulls upstream GitHub release
// archives and registers a terminal menu launcher plus `.mp3`/`.flac` associations.

export default defineConfig({
  project: {
    name: "cliamp",
    version: "1.0.0",
    description: "Winamp-inspired terminal music player",
    homepage: "https://github.com/bjarneo/cliamp",
    license: "MIT",
  },
  dist: "dist",
  artifacts: [],
  packages: [
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "cliamp",
        kind: "external",
        outputMode: "manifest",
        tags: ["audio", "tui", "music"],
        sources: [
          {
            os: "linux",
            arch: "x86_64",
            github: {
              repo: "bjarneo/cliamp",
              tag: "v1.0.0",
              asset: "cliamp_1.0.0_linux_amd64.tar.gz",
            },
            sha256: "7777777777777777777777777777777777777777777777777777777777777777",
            format: "tar.gz",
            members: ["cliamp"],
            verifyBin: "cliamp",
          },
          {
            os: "macos",
            arch: "arm64",
            github: {
              repo: "bjarneo/cliamp",
              tag: "v1.0.0",
              asset: "cliamp_1.0.0_darwin_arm64.tar.gz",
            },
            sha256: "8888888888888888888888888888888888888888888888888888888888888888",
            format: "tar.gz",
            members: ["cliamp"],
            verifyBin: "cliamp",
          },
          {
            os: "windows",
            arch: "x86_64",
            github: {
              repo: "bjarneo/cliamp",
              tag: "v1.0.0",
              asset: "cliamp_1.0.0_windows_amd64.zip",
            },
            sha256: "9999999999999999999999999999999999999999999999999999999999999999",
            format: "zip",
            members: ["cliamp.exe"],
            verifyBin: "cliamp.exe",
          },
        ],
        install: {
          bins: [{ src: "cliamp", name: "cliamp" }],
          menuEntries: [
            {
              name: "Cliamp",
              exec: "cliamp",
              comment: "Terminal music player",
              categories: ["AudioVideo", "Audio", "Player"],
              terminal: true,
            },
          ],
          fileExtensions: [
            {
              extension: ".mp3",
              mimeType: "audio/mpeg",
              appName: "Cliamp",
              exec: "cliamp",
              description: "MP3 Audio",
            },
            {
              extension: ".flac",
              mimeType: "audio/flac",
              appName: "Cliamp",
              exec: "cliamp",
              description: "FLAC Audio",
            },
          ],
        },
      },
    },
  ],
});
