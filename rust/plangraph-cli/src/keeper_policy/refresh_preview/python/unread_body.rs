//! Close a connection whose request body was not read, so it cannot become the next request.
use super::{
    batch::{invoke, method},
    delivery::refused,
    Object, Python, Raw, Result,
};
use std::os::raw::c_long;

static READ_BODY: super::MethodDef = method(c"native_keeper_read_body", read_body);
static RESPOND: super::MethodDef = method(c"native_keeper_send_response", send_response);
/// Set on the request's own header object, so a reused connection starts unmarked.
const TAKEN: &str = "_keeper_body_taken";

/// Bind the body reader and the status line that every final answer starts with.
pub(super) fn install(py: &Python) -> Result<()> {
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    py.bind_method(&handler, "_read_body", &READ_BODY)?;
    py.bind_method(&handler, "send_response", &RESPOND)
}

/// The one plain `Content-Length`; an absent, repeated or unreadable value is none.
fn declared_length(py: &Python, headers: &Object<'_>) -> Result<Option<u64>> {
    let values: Option<Vec<String>> = headers
        .method("get_all", &[&py.text("Content-Length")?])?
        .decode_json()?;
    Ok(match values.as_deref() {
        Some([value]) => value.trim().parse().ok(),
        _ => None,
    })
}

/// Whether the request frames its body with `Transfer-Encoding`, which Keeper does not decode.
fn chunked(py: &Python, headers: &Object<'_>) -> Result<bool> {
    headers
        .method("__contains__", &[&py.text("Transfer-Encoding")?])?
        .truth()
}

/// Take the declared bytes off the socket, then let Keeper parse exactly those.
unsafe extern "C" fn read_body(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let handler = args.tuple_at(0)?;
        let headers = handler.attr("headers")?;
        // The frozen reader would wait for a `Content-Length` that does not frame this body.
        if chunked(py, &headers)? {
            return refused(py, "validation", "body is not valid JSON");
        }
        let limit: u64 = py
            .module("plangraph.keeper.api")?
            .attr("MAX_BODY")?
            .decode_json()?;
        // Keeper drains and closes an oversized body itself.
        let Some(length) = declared_length(py, &headers)?.filter(|length| *length <= limit) else {
            return original.forward_preserving_error(&args, || Ok(()));
        };
        let socket = handler.attr("rfile")?;
        let size = py.int(length as c_long)?;
        let Some(body) = socket
            .attr("read")?
            .call_preserving_error(&[&size], || Ok(()))?
        else {
            return Ok(None);
        };
        if body.method("__len__", &[])?.decode_json::<u64>()? == length {
            headers.set(TAKEN, &py.module("builtins")?.attr("True")?)?;
        }
        handler.set("rfile", &py.module("io")?.method("BytesIO", &[&body])?)?;
        original.forward_preserving_error(&args, || handler.set("rfile", &socket))
    })
}

/// Add `Connection: close` to any answer that leaves request bytes on the connection.
unsafe extern "C" fn send_response(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let handler = args.tuple_at(0)?;
        let Some(sent) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let headers = handler.attr_or_none("headers")?;
        // A request line that never parsed has no headers; `http.server` closes it itself.
        if headers.value == py.module("builtins")?.attr("None")?.value {
            return Ok(Some(sent));
        }
        let post = handler.attr("command")?.decode_json::<Option<String>>()?;
        if chunked(py, &headers)?
            || (post.as_deref() == Some("POST") && !headers.attr_or_none(TAKEN)?.truth()?)
        {
            handler.method(
                "send_header",
                &[&py.text("Connection")?, &py.text("close")?],
            )?;
        }
        Ok(Some(sent))
    })
}
