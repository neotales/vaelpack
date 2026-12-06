# Provenance

Source: `rs/lib/os/process` in plab, branch `plab-rs-lib`, commit `b5f8d7b8c0937ea4a1377558947246453c79169b`.

The README inclusion was removed to avoid vendoring documentation.

Added `execute_argv_to_file` for direct execution with file-backed stdout;
it shares process execution and cleanup with `execute_argv`.
