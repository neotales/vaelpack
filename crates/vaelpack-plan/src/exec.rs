//! Literal-argv subprocess execution backed by published `neotales-exec`.

use std::{
    collections::BTreeMap,
    fs::File,
    path::Path,
    process::{ExitStatus, Stdio},
};

/// Execution options for a literal-argv external command.
pub struct ExecutionOptions<'a> {
    /// Working directory for the subprocess.
    pub working_directory: &'a Path,
    /// Explicit environment passed to the child (parent env is cleared first).
    pub environment: &'a BTreeMap<String, String>,
}

/// Executes `program` with literal `args` (zero shell evaluation) via `neotales-exec`.
///
/// # Errors
/// Returns `neotales_exec::Error` if the process cannot be spawned or waited on.
pub fn execute_argv(
    program: &str,
    args: &[String],
    options: &ExecutionOptions<'_>,
) -> Result<ExitStatus, neotales_exec::Error> {
    neotales_exec::Command::new(program)
        .args(args)
        .current_dir(options.working_directory)
        .env_clear()
        .envs(options.environment)
        .status()
}

/// Executes `program` with literal `args`, redirecting stdout to `stdout_file` via `neotales-exec`.
///
/// # Errors
/// Returns `neotales_exec::Error` if the process cannot be spawned or waited on.
pub fn execute_argv_to_file(
    program: &str,
    args: &[String],
    options: &ExecutionOptions<'_>,
    stdout_file: File,
) -> Result<ExitStatus, neotales_exec::Error> {
    neotales_exec::Command::new(program)
        .args(args)
        .current_dir(options.working_directory)
        .env_clear()
        .envs(options.environment)
        .stdout(Stdio::from(stdout_file))
        .status()
}
