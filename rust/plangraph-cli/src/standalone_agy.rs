use plangraph_cli::routing_policy;

const PLAN_REVIEW_MODELS: &[&str] = &[
    "gemini-4-hydrogen-",
    "gemini-4-neon-",
    "gemini-4-argon-low",
    "gemini-4-argon-medium",
    "claude-sonnet-5-5-high",
];

/// Return headless agy argv for a role and model, using the existing review settings.
pub(crate) fn run(args: &[String]) -> Result<Vec<String>, String> {
    let [role, model, read_settings] = args else {
        return Err("expected role, model and review settings".to_owned());
    };
    let lower = model.to_ascii_lowercase();
    let bare = lower.strip_prefix("agy/").unwrap_or(&lower);
    routing_policy::standalone_argv(
        role,
        model,
        PLAN_REVIEW_MODELS.iter().any(|name| bare.starts_with(name)),
        read_settings,
    )
}
