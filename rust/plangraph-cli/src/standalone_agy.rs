use plangraph_cli::routing_policy;

/// Return headless agy argv for a role and model, using the existing review settings.
pub(crate) fn run(args: &[String]) -> Result<Vec<String>, String> {
    let [role, model, read_settings] = args else {
        return Err("expected role, model and review settings".to_owned());
    };
    routing_policy::standalone_argv(role, model, read_settings)
}
