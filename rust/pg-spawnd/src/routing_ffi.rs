//! Keep checkout planning on the Rust policy without starting a process per projection.

use pg_worker_core::routing_policy::review::{required_seats, weak_pair, ReviewRequest, WeakPair};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{c_char, CStr, CString},
};

thread_local! {
    static REPLY: RefCell<CString> = RefCell::new(CString::default());
}

#[derive(Deserialize)]
struct RequiredSeats {
    families: Vec<String>,
    writers: Vec<String>,
    canonical: HashMap<String, String>,
}

/// Return a UTF-8 JSON reply that the caller copies before the next call on this thread.
///
/// # Safety
/// Each argument must point to a readable NUL-terminated string or be null.
#[no_mangle]
pub unsafe extern "C" fn pg_routing_projection(
    operation: *const c_char,
    input: *const c_char,
) -> *const c_char {
    let result = std::panic::catch_unwind(|| {
        if operation.is_null() || input.is_null() {
            return Err("missing routing projection input".into());
        }
        // SAFETY: both pointers were checked for null and satisfy the caller's contract.
        let operation = unsafe { CStr::from_ptr(operation) }
            .to_str()
            .map_err(|error| error.to_string())?;
        let input = unsafe { CStr::from_ptr(input) }.to_bytes();
        project(operation, input)
    })
    .unwrap_or_else(|_| Err("routing projection panicked".into()));
    let reply = match result {
        Ok(value) => json!({"result":value}),
        Err(error) => json!({"error":error}),
    };
    REPLY.with(|storage| {
        // A serialized JSON document escapes every embedded NUL byte.
        let bytes = CString::new(reply.to_string()).unwrap_or_default();
        *storage.borrow_mut() = bytes;
        storage.borrow().as_ptr()
    })
}

/// Call the same planning functions that back the standalone commands.
fn project(operation: &str, input: &[u8]) -> Result<Value, String> {
    let decode_error = |error: serde_json::Error| error.to_string();
    match operation {
        "review-seats" => serde_json::from_slice::<ReviewRequest>(input)
            .map_err(decode_error)?
            .select()
            .map(|selection| json!(selection)),
        "review-weak-pair" => {
            let pair: WeakPair = serde_json::from_slice(input).map_err(decode_error)?;
            Ok(json!(weak_pair(&pair.legs, &pair.weak_slots)))
        }
        "required-seats" => {
            let request: RequiredSeats = serde_json::from_slice(input).map_err(decode_error)?;
            required_seats(&request.families, &request.writers, &request.canonical)
                .map(|seats| json!(seats))
        }
        _ => crate::dispatch_catalog_input::project(operation, input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_calls_share_catalog_and_seat_projection() {
        let rows = c"[{\"id\":\"provider/registered\",\"provider_id\":\"provider\",\"upstream_id\":\"harness-name\",\"tier\":\"paid\"}]";
        let seats = c"{\"families\":[\"writer-alias\",\"independent\",\"independent-alias\",\"separate\"],\"writers\":[\"writer\"],\"canonical\":{\"writer\":\"writer\",\"writer-alias\":\"writer\",\"independent\":\"independent\",\"independent-alias\":\"independent\",\"separate\":\"separate\"}}";
        let call = |mode: &CStr, input: &CStr| {
            // SAFETY: these C strings outlive the call, and the response is copied here.
            let reply =
                unsafe { CStr::from_ptr(pg_routing_projection(mode.as_ptr(), input.as_ptr())) };
            serde_json::from_slice::<Value>(reply.to_bytes()).unwrap()
        };
        assert_eq!(
            call(c"tiers", rows)["result"]["provider/harness-name"],
            "paid"
        );
        assert_eq!(call(c"required-seats", seats)["result"], json!([1, 3]));
        assert!(call(c"tiers", c"{")["error"].is_string());
    }
}
