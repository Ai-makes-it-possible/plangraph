//! Close a POST connection whose body was not read, so it cannot become the next request.
use super::{
    batch::{invoke, method},
    Python, Raw, Result,
};
use serde_json::json;

static READ_BODY: super::MethodDef = method(c"native_keeper_read_body", read_body);
static SEND: super::MethodDef = method(c"native_keeper_send", send);
/// Set on the request's own header object, so a reused connection starts unmarked.
const TAKEN: &str = "_keeper_body_taken";

/// Bind both ends of the Keeper request: reading its body and answering it.
pub(super) fn install(py: &Python) -> Result<()> {
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    py.bind_method(&handler, "_read_body", &READ_BODY)?;
    py.bind_method(&handler, "_send", &SEND)
}

/// Record that this request's body is being consumed.
unsafe extern "C" fn read_body(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let headers = args.tuple_at(0)?.attr("headers")?;
        headers.set(TAKEN, &py.module("builtins")?.attr("True")?)?;
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Answer an early refusal or health probe with `Connection: close` when a POST body remains.
unsafe extern "C" fn send(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let handler = args.tuple_at(0)?;
        if py.decode(&handler.attr("command")?)? != "POST"
            || handler.attr("headers")?.attr_or_none(TAKEN)?.truth()?
        {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let (status, body, content_type) =
            (args.tuple_at(1)?, args.tuple_at(2)?, args.tuple_at(3)?);
        let close = py.json(&json!([["Connection", "close"]]))?;
        let answer = py.arguments(&[&handler, &status, &body, &content_type, &close])?;
        original.forward_preserving_error(&answer, || Ok(()))
    })
}
