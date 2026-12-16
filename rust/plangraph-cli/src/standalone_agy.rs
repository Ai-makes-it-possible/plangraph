use serde_json::{json, Value};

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
    let mut argv = vec!["agy".to_owned()];
    let lower = model.to_ascii_lowercase();
    let bare = lower.strip_prefix("agy/").unwrap_or(&lower);
    if role == "review" && PLAN_REVIEW_MODELS.iter().any(|name| bare.starts_with(name)) {
        argv.extend(["--mode".to_owned(), "plan".to_owned()]);
    }
    let settings = if role == "review" || role == "research" {
        read_settings.clone()
    } else {
        let mut settings: Value =
            serde_json::from_str(read_settings).map_err(|error| error.to_string())?;
        let allow = settings["permissions"]["allow"]
            .as_array_mut()
            .ok_or("review settings have no permission list")?;
        allow.extend([
            json!("write_to_file(*)"),
            json!("replace_file_content(*)"),
            json!("multi_replace_file_content(*)"),
        ]);
        settings.to_string()
    };
    argv.extend(["--settings".to_owned(), settings]);
    if !model.is_empty() {
        argv.extend(["--model".to_owned(), model.clone()]);
    }
    argv.extend(
        [
            "-p",
            "",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
        ]
        .map(String::from),
    );
    Ok(argv)
}
