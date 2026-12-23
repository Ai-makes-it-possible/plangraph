//! Refuse write requests while a release holds the Keeper quiet for its restart.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::host_sync::release::keeper_quiet;
use serde_json::json;
use std::path::Path;

static REQUEST: MethodDef = method(c"native_quiet_request", request);

/// Guard the server's request entry, then publish the guard with the live database form.
pub(in super::super) fn install(py: &Python, server: &Object<'_>, directory: &Path) -> Result<()> {
    let handler = server.attr("RequestHandlerClass")?;
    let directory_text = py.text(&directory.to_string_lossy())?;
    let data = py.arguments(&[&handler.attr("_request")?, &directory_text])?;
    let wrapped = py.scoped_callable(&REQUEST, &data)?;
    let descriptor = py.object(
        unsafe { (py.0.instance_method)(wrapped.value) },
        "request method",
    )?;
    handler.set("_request", &descriptor)?;
    keeper_quiet::publish(directory, live_schema(py, server).ok().flatten())
        .map_err(|error| format!("write the guard: {error}"))
}

/// The migration the live database is at, read from the server's own connection.
fn live_schema(py: &Python, server: &Object<'_>) -> Result<Option<u32>> {
    let lock = server.attr("lock")?;
    py.with(&lock, |_| {
        let connection = server.attr("store")?.attr("conn")?;
        let raw = connection.attr_or_none("_raw")?;
        if raw.value == py.module("builtins")?.attr("None")?.value {
            return Ok(None);
        }
        py.module("plangraph.keeper.db_pg")?
            .method("_installed", &[&raw])?
            .decode_json()
            .map(Some)
    })
}

/// Hold a shared place for each write; answer "try again" while the restart fence is held.
unsafe extern "C" fn request(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let original = data.tuple_at(0)?;
        let handler = args.tuple_at(0)?;
        let verb = args.tuple_at(1)?;
        let forward = || original.call_preserving_error(&[&handler, &verb], || Ok(()));
        if py.decode(&verb)? != "POST" {
            return forward();
        }
        let directory = py.decode(&data.tuple_at(1)?)?;
        if let Ok(Some(_place)) = keeper_quiet::admit(Path::new(&directory)) {
            return forward();
        }
        let builtins = py.module("builtins")?;
        handler.set("_logged", &builtins.attr("False")?)?;
        handler.set("_sent", &builtins.attr("False")?)?;
        // The body stays unread, so this connection cannot carry another request.
        handler.set("close_connection", &builtins.attr("True")?)?;
        let body = py.json(&json!({
            "error": "unavailable",
            "msg": "the Keeper is about to restart; try again in a moment",
        }))?;
        handler.method("_json", &[&py.int(503)?, &body])?;
        Ok(Some(builtins.attr("None")?))
    })
}
