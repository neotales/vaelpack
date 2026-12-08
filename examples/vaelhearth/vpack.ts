// Vaelhearth: embedded binary `.vpkg` with `[demands]` for private toolchain
// extraction/permissions and default config seeding.

export default defineConfig({
  project: {
    name: "vaelhearth",
    version: "0.3.0",
    description: "Multi-version runtime and environment manager",
    homepage: "https://github.com/neotales/vaelhearth",
    license: "MIT",
  },
  dist: "dist",
  artifacts: [
    {
      id: "vhearth",
      path: "target/release/vhearth",
      build: { tool: "rust" },
    },
  ],
  packages: [
    {
      format: "vpkg",
      artifacts: ["vhearth"],
      files: [{ src: "assets/default.toml", dst: "config/default.toml" }],
      vpkg: {
        id: "vaelhearth",
        tags: ["toolchains", "env", "versions"],
        demands: {
          folders: [
            { root: "data", path: "toolchains", allowExtract: true, allowChmod: true },
          ],
        },
        install: {
          dirs: [
            { root: "data", path: "toolchains" },
            { root: "data", path: "shims" },
            { root: "config", path: "." },
          ],
          bins: [{ src: "bin/vhearth", name: "vhearth" }],
          files: [
            { src: "config/default.toml", root: "config", dest: "hearth.toml", overwrite: false },
          ],
        },
      },
    },
  ],
});
