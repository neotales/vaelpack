/// <reference path="../../types/vpack.d.ts" />

// OCI Image Layout example: pure-Rust tarball, no daemon required.
// Place one prebuilt binary per matrix target at build/demo-{os}-{arch},
// then run `vpack package`. Matrix `os`/`arch` are inherited by Docker
// metadata when `os`/`arch`/`variant` are unset (arm32 -> arm/v7, amd32 -> 386).
// Load with: podman load -i dist/demo-1.0.0-linux-arm64.oci.tar
// Inspect with: skopeo inspect oci-archive:dist/demo-1.0.0-linux-amd64.oci.tar

export default defineConfig({
  project: { name: "demo", version: "1.0.0" },
  targets: [
    { os: "linux", arch: "amd64" },
    { os: "linux", arch: "arm64" },
    { os: "linux", arch: "arm32" },
    { os: "linux", arch: "amd32" },
  ],
  artifacts: [
    {
      id: "demo",
      path: "build/demo-{os}-{arch}",
      matrix: true,
    },
    { id: "demo-host", path: "build/demo-linux-amd64" },
  ],
  packages: [
    {
      format: "oci",
      artifacts: ["demo"],
      docker: {
        image: "ghcr.io/neotales/demo",
        tags: ["1.0.0"],
        mode: "oci",
        entrypoint: ["/usr/local/bin/demo"],
        env: { APP_ENV: "prod" },
        labels: { "org.opencontainers.image.vendor": "Neotales" },
      },
    },
    {
      format: "docker",
      artifacts: ["demo-host"],
      nameTemplate: "demo-Dockerfile",
      docker: {
        image: "ghcr.io/neotales/demo",
        mode: "dockerfile",
        baseImage: "scratch",
      },
    },
  ],
  checksums: { algorithms: ["sha256"] },
});
