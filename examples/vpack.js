// Example JavaScript configuration (`vpack.js`).
export default defineConfig({
  project: {
    name: "hello",
    version: "0.1.0",
    description: "Minimal Vaelpack JS config",
    homepage: "https://example.org/hello",
    license: "MIT",
  },
  dist: "dist",
  targets: [{ os: "linux", arch: "x86_64" }],
  artifacts: [{ id: "hello", path: "hello" }],
  packages: [
    { format: "tar.gz", artifacts: ["hello"] },
    { format: "zip", artifacts: ["hello"] },
  ],
  checksums: {
    algorithms: ["sha256"],
  },
});
