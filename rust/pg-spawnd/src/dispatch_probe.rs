//! Admission for compatibility probes.

use crate::{
    errors::ToolError,
    placement::{boolean, parameter, run, strings, Args},
};
use std::{path::Path, time::Duration};

pub(crate) fn probe(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::leg_ref::check_review_role(args)?;
    let mut argv = vec!["probe".into()];
    strings(args, "leg", "--leg", &mut argv)?;
    boolean(args, "all_writers", "--all-writers", &mut argv)?;
    let mut timeout = 30.0;
    if let Some(value) = args.get("timeout") {
        let n = value
            .as_f64()
            .filter(|n| *n > 0.0)
            .ok_or_else(|| parameter("timeout must be a number > 0"))?;
        timeout = (n + 15.0).clamp(30.0, 600.0);
        argv.extend(["--timeout".into(), value.to_string()]);
    }
    let pins: Vec<_> = argv
        .windows(2)
        .filter(|pair| pair[0] == "--leg")
        .map(|pair| pair[1].as_str())
        .collect();
    crate::dispatch_transport::compatibility_pins(state, &pins)?;
    argv.push("--json".into());
    run(state, argv, Duration::from_secs_f64(timeout), true)
}
