// Vaelrun manifest-only (`kind = "meta"`): routes Linux to `.vpkg` and
// macOS/Windows to native OS package manager (`ospm`) fallbacks.

export default defineConfig({
  project: {
    name: "vaelrun",
    version: "0.4.0",
    description: "Fast script and task runner",
    homepage: "https://github.com/neotales/vaelrun",
    license: "MIT",
  },
  dist: "dist",
  artifacts: [],
  packages: [
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "vaelrun",
        kind: "meta",
        outputMode: "manifest",
        tags: ["cli", "runner"],
        targets: [
          { os: "linux", arch: "x86_64", package: "vaelrun-linux-x86_64", version: "^0.4.0" },
          { os: "macos", arch: "any", ospm: { provider: "brew", package: "neotales/tap/vaelrun" } },
          { os: "windows", arch: "x86_64", ospm: { provider: "winget", package: "Neotales.Vaelrun" } },
        ],
      },
    },
  ],
});
