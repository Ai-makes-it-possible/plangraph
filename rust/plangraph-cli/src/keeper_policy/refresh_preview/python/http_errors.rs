//! A client that hangs up costs the journal one counted line; every other failure of a
//! connection keeps its Traceback.
use super::{
    batch::{invoke, method},
    MethodDef, Python, Raw, Result,
};
use std::sync::atomic::{AtomicU64, Ordering};

static HANDLE_ERROR: MethodDef = method(c"native_keeper_handle_error", handle_error);
static HANGUPS: AtomicU64 = AtomicU64::new(0);

/// Bind on the server class, so that it holds before the HTTP thread takes a connection.
pub(super) fn install(py: &Python) -> Result<()> {
    let server = py
        .module("plangraph.keeper.api")?
        .attr("KeeperHTTPServer")?;
    py.bind_method(&server, "handle_error", &HANDLE_ERROR)
}

/// Arguments: server, request, client address. `socketserver` calls it while it handles the
/// exception. The line holds no address and no request text.
unsafe extern "C" fn handle_error(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let builtins = py.module("builtins")?;
        let error = py.module("sys")?.method("exc_info", &[])?.tuple_at(1)?;
        let if_reset = [
            builtins.attr("ConnectionResetError")?,
            builtins.attr("BrokenPipeError")?,
        ];
        let kinds = py.arguments(&[&if_reset[0], &if_reset[1]])?;
        if !builtins.method("isinstance", &[&error, &kinds])?.truth()? {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let count = HANGUPS.fetch_add(1, Ordering::Relaxed) + 1;
        let line = py.text(&format!("keeper: client_hangup count={count}"))?;
        let stderr = py.module("sys")?.attr("stderr")?;
        builtins.attr("print")?.call(
            &[&line],
            &[("file", &stderr), ("flush", &builtins.attr("True")?)],
        )?;
        builtins.attr("None").map(Some)
    })
}

#[cfg(test)]
mod tests;
