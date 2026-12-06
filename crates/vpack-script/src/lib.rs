//! Optional JavaScript release-plan hook.

/// A script-hook failure with its original interpreter error when available.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The binary was compiled without the optional interpreter.
    #[error("script requires the quickjs feature")]
    FeatureRequired,
    /// The interpreter could not complete the indicated operation.
    #[cfg(feature = "quickjs")]
    #[error("QuickJS {operation} failed")]
    Interpreter {
        /// Operation that failed.
        operation: &'static str,
        /// Original interpreter error.
        #[source]
        source: rquickjs::Error,
    },
}

/// Whether this build supports the `QuickJS` hook.
pub const AVAILABLE: bool = cfg!(feature = "quickjs");

/// Runs the script's `plan` function on a JSON string.
///
/// # Errors
/// Returns an error when `QuickJS` is unavailable or the script fails.
#[cfg(feature = "quickjs")]
pub fn run(source: &str, plan: &str) -> Result<String, Error> {
    use rquickjs::{Context, Function, Runtime};
    let runtime = Runtime::new().map_err(|source| Error::Interpreter {
        operation: "initialization",
        source,
    })?;
    let context = Context::full(&runtime).map_err(|source| Error::Interpreter {
        operation: "context initialization",
        source,
    })?;
    context.with(|ctx| {
        ctx.eval::<(), _>(source)
            .map_err(|source| Error::Interpreter {
                operation: "script",
                source,
            })?;
        let function: Function =
            ctx.globals()
                .get("plan")
                .map_err(|source| Error::Interpreter {
                    operation: "plan lookup",
                    source,
                })?;
        function.call((plan,)).map_err(|source| Error::Interpreter {
            operation: "plan function",
            source,
        })
    })
}

/// Rejects scripts when this build does not include `QuickJS`.
///
/// # Errors
/// Always returns an error because the `QuickJS` feature is required.
#[cfg(not(feature = "quickjs"))]
pub fn run(_source: &str, _plan: &str) -> Result<String, Error> {
    Err(Error::FeatureRequired)
}
