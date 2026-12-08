// duff: compile from source via custom JS/TS build hook and embed the binary
// and man page directly inside a deterministic `.vpkg` archive.

export default defineConfig({
  project: {
    name: "duff",
    version: "0.5.2",
    description: "Quickly find duplicate files",
    homepage: "https://github.com/elmindreda/duff",
    license: "Zlib",
  },
  dist: "dist",
  artifacts: [
    {
      id: "duff",
      path: "build/duff",
      build: {
        run(ctx) {
          ctx.exec("sh", ["-c", "./configure && make && cp src/duff build/duff"]);
        },
      },
    },
  ],
  packages: [
    {
      format: "vpkg",
      artifacts: ["duff"],
      files: [{ src: "man/duff.1", dst: "share/man/man1/duff.1" }],
      vpkg: {
        id: "duff",
        tags: ["cli", "files", "dedupe"],
        install: {
          bins: [{ src: "bin/duff", name: "duff" }],
          files: [{ src: "share/man/man1/duff.1", root: "data", dest: "man/man1/duff.1" }],
        },
      },
    },
  ],
});
