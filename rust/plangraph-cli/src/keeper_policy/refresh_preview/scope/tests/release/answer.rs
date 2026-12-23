//! The native answer around a Store's pair query.
use super::{json, Python};

/// A policy run that fails or times out refuses its item; any other error stays what it is.
pub(super) fn exercise(py: &Python) -> crate::keeper_policy::refresh_preview::Result<()> {
    let builtins = py.module("builtins")?;
    let subprocess = py.module("subprocess")?;
    let query = py.module("unittest.mock")?.attr("Mock")?.call(&[], &[])?;
    let fields = py.dict()?;
    fields.method("__setitem__", &[&py.text("_deploy_pending")?, &query])?;
    let class = builtins.method(
        "type",
        &[&py.text("Fixture")?, &py.arguments(&[])?, &fields],
    )?;
    // Views rebind on every page; the second binding must not wrap the first.
    py.bind_deploy_answer(&class)?;
    py.bind_deploy_answer(&class)?;
    let store = class.call(&[], &[])?;
    let text = py.text("policy")?;
    for (failure, answer) in [
        (
            subprocess.method("CalledProcessError", &[&py.int(1)?, &text])?,
            "evidence_unverified: deploy_policy_failed: CalledProcessError",
        ),
        (
            subprocess.method("TimeoutExpired", &[&text, &py.int(15)?])?,
            "evidence_unverified: deploy_policy_failed: TimeoutExpired",
        ),
        (builtins.method("KeyError", &[&text])?, "KeyError"),
    ] {
        query.set("side_effect", &failure)?;
        let pending = store.attr("_deploy_pending")?;
        assert!(pending
            .call_preserving_error(&[&text], || Ok(()))?
            .is_none());
        assert_eq!(py.exception_summary()?, answer);
    }
    query.set("side_effect", &builtins.attr("None")?)?;
    query.set("return_value", &py.json(&json!(["host:unit"]))?)?;
    let missing = store.method("_deploy_pending", &[&text])?;
    assert_eq!(
        missing.decode_json::<serde_json::Value>()?,
        json!(["host:unit"])
    );
    Ok(())
}
