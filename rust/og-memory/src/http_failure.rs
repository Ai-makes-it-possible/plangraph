//! Server answers and the class of each failed one. A reason keeps step names,
//! status numbers and our own field names, never a body.
use super::Http;
use crate::io::Error;
use serde_json::Value;
use std::fmt::Display;

impl Http {
    /// Keep each failed step for the reason of the error they lead to.
    pub(super) fn note(&self, step: &str, class: impl Display) {
        let new = format!("{step}: {class}");
        let mut failure = self.failure.borrow_mut();
        match failure.as_mut() {
            None => *failure = Some(new),
            Some(seen) if !seen.contains(&new) => *seen = format!("{seen}, {new}"),
            Some(_) => {}
        }
    }

    /// Record only an explicit compatibility error, leaving successful bodies unread.
    pub(super) fn observe_contract(&self, response: &mut ureq::http::Response<ureq::Body>) {
        if response.status() == 400
            && response_json(response).is_ok_and(|body| body["code"] == "api_contract_mismatch")
        {
            self.contract_mismatch.set(true);
        }
    }
}

/// The class of a failed exchange.
pub(super) fn class(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(status) => format!("http-{status}"),
        ureq::Error::Timeout(_) => "timeout".into(),
        ureq::Error::BodyExceedsLimit(_) => "too-large".into(),
        ureq::Error::Json(_) => "not-json".into(),
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => "unreachable".into(),
        _ => "no-answer".into(),
    }
}

/// Read one JSON answer. A recall carries every record of a project, so the bound
/// is that of the outage copy.
pub(super) fn response_json(
    response: &mut ureq::http::Response<ureq::Body>,
) -> Result<Value, ureq::Error> {
    let body = response
        .body_mut()
        .with_config()
        .limit(crate::local_copy::MAX_BYTES)
        .read_to_vec()?;
    Ok(serde_json::from_slice(&body)?)
}

/// Reads fail closed on refusals while connectivity and service failures can fall back.
pub(super) fn read_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::StatusCode(500..=599)
        | ureq::Error::ConnectionFailed
        | ureq::Error::HostNotFound
        | ureq::Error::Timeout(_) => Error::Outage,
        ureq::Error::Io(error) if error.kind() != std::io::ErrorKind::InvalidData => Error::Outage,
        _ => Error::Unavailable,
    }
}
