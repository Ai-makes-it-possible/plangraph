//! Send one exact-key request and render only validated dispositions.
use super::{Env, SlowKeeper, Transport};
use pg_worker_core::run::record::valid_item_key;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub keys: Vec<String>,
    pub apply: bool,
    pub decision: Option<String>,
    pub require_seats: Option<bool>,
}

impl Request {
    /// Keep the canonical Keeper keys and their first-appearance order.
    pub(crate) fn validate(mut self) -> Result<Self, String> {
        if self.keys.is_empty() || self.keys.iter().any(|key| !qualified(key)) {
            return Err("named close requires qualified project:ITEM keys".into());
        }
        let mut seen = BTreeSet::new();
        self.keys.retain(|key| seen.insert(key.clone()));
        if self.decision.as_deref().is_some_and(|id| !decision_id(id)) {
            return Err("named close decision must match D-[0-9]+".into());
        }
        Ok(self)
    }
}

/// Match the Keeper's single project separator and the shared run-record boundary.
pub(crate) fn qualified(key: &str) -> bool {
    valid_item_key(key) && key.bytes().filter(|byte| *byte == b':').count() == 1
}

/// Match the Keeper decision reference syntax used by protected writes.
pub(crate) fn decision_id(id: &str) -> bool {
    id.strip_prefix("D-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Require one explicit mode and pass only named options to Keeper.
pub(super) fn run(env: &Env, args: &[String]) -> i32 {
    let request = parse(env, args);
    let request = match request {
        Ok(request) => request,
        Err(error) => {
            eprintln!("merge-close: {error}");
            return super::usage();
        }
    };
    let keeper = SlowKeeper {
        env,
        max_time_secs: 360,
    };
    match request_with(&keeper, &request) {
        Ok(output) => {
            print!("{output}");
            0
        }
        Err(error) => {
            eprintln!("merge-close: {error}");
            1
        }
    }
}

/// Call the named endpoint once and validate the entire reply before rendering.
fn request_with(keeper: &dyn Transport, request: &Request) -> Result<String, String> {
    let reply = keeper.call("close_merged_auto", Some(json!({"refresh": request})))?;
    render(reply, request)
}

/// Parse the named options before opening the transport.
fn parse(env: &Env, args: &[String]) -> Result<Request, String> {
    let mut args = args.iter();
    let (mut keys, mut apply, mut decision) = (Vec::new(), None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" | "--apply" if apply.is_none() => apply = Some(arg == "--apply"),
            "--key" => keys.push(args.next().ok_or("--key requires a value")?.clone()),
            "--decision" if decision.is_none() => {
                decision = Some(args.next().ok_or("--decision requires a value")?.clone());
            }
            _ => return Err(format!("incompatible or repeated named close option {arg}")),
        }
    }
    Request {
        keys,
        apply: apply.ok_or("named close requires exactly one of --dry-run or --apply")?,
        decision,
        require_seats: super::require_seats(env)?,
    }
    .validate()
}

#[derive(Deserialize)]
struct Row {
    key: String,
    action: String,
    reason: Option<String>,
}

/// Validate the complete response before printing any key.
fn render(reply: serde_json::Value, request: &Request) -> Result<String, String> {
    if reply["scan"] != "ready" {
        return Err(super::refresh::refresh_error("named", &reply));
    }
    let rows: Vec<Row> = serde_json::from_value(reply["rows"].clone())
        .map_err(|_| "invalid named close dispositions")?;
    let mut by_key = BTreeMap::new();
    let success = if request.apply {
        "closed"
    } else {
        "would-close"
    };
    for row in rows {
        if (row.action != success && row.action != "refused")
            || (row.action == "refused" && row.reason.as_deref().is_none_or(str::is_empty))
            || !request.keys.contains(&row.key)
            || by_key.insert(row.key.clone(), row).is_some()
        {
            return Err("invalid named close dispositions".into());
        }
    }
    if by_key.len() != request.keys.len() {
        return Err("incomplete named close dispositions".into());
    }
    let mut output = String::new();
    for key in &request.keys {
        let row = &by_key[key];
        let _ = write!(output, "{}\t{key}", row.action);
        if let Some(reason) = &row.reason {
            let _ = write!(output, "\t{}", reason.replace(char::is_control, " "));
        }
        output.push('\n');
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::cell::RefCell;

    struct Recorder(RefCell<Vec<Value>>, Value);

    impl Transport for Recorder {
        /// Verify named pass behavior using its transport contract.
        fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
            assert_eq!(verb, "close_merged_auto");
            self.0.borrow_mut().push(body.unwrap());
            Ok(self.1.clone())
        }
    }

    /// Exercise input order, the single wire call, and refusal of off-scope replies.
    #[test]
    fn named_transport_requires_exact_scope() {
        for (mode, apply, action) in [
            ("--dry-run", false, "would-close"),
            ("--apply", true, "closed"),
        ] {
            let args = [
                mode, "--key", "demo:B", "--key", "demo:A", "--key", "demo:B",
            ]
            .map(String::from);
            let request = parse(&Env::new(), &args).unwrap();
            let mut keeper = Recorder(
                RefCell::default(),
                json!({"scan":"ready","rows":[
                    {"key":"demo:A","action":"refused","reason":"missing"},
                    {"key":"demo:B","action":action}
                ]}),
            );
            assert_eq!(
                request_with(&keeper, &request).unwrap(),
                format!("{action}\tdemo:B\nrefused\tdemo:A\tmissing\n")
            );
            assert_eq!(
                *keeper.0.borrow(),
                [json!({"refresh":{
                    "apply":apply, "keys":["demo:B","demo:A"], "decision":null, "require_seats":null
                }})]
            );
            keeper.0.borrow_mut().clear();
            keeper.1["rows"][1]["key"] = json!("demo:OTHER");
            assert!(request_with(&keeper, &request).is_err());
            assert_eq!(keeper.0.borrow().len(), 1);
        }
    }
}
