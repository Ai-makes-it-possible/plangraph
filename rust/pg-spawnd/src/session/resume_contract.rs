use serde_json::Value;

pub(super) use pg_session_resume::agent::CLAUDE_FLEET_PERMISSION_MODE as PERMISSION_MODE;

/// Check the command that will actually resume the session against the saved launch settings.
pub(super) fn check(argv: &[&str], saved: &Value, caps: &Value) -> Result<(), String> {
    let flags = &argv[..argv
        .iter()
        .position(|arg| *arg == "--")
        .unwrap_or(argv.len())];
    for (flag, key) in [
        ("--permission-mode", "permission_mode"),
        ("--model", "model"),
        ("--effort", "effort"),
        ("--mcp-config", "mcp"),
        ("--settings", "settings_path"),
    ] {
        let mut values = flags.iter().enumerate().filter_map(|(index, argument)| {
            if *argument == flag {
                Some(flags.get(index + 1).copied().unwrap_or_default())
            } else {
                argument.strip_prefix(flag)?.strip_prefix('=')
            }
        });
        let sent = values
            .next()
            .ok_or_else(|| format!("resume command missing {flag}"))?;
        if values.next().is_some() {
            return Err(format!("resume command repeats {flag}"));
        }
        if sent.is_empty() || sent.starts_with("--") {
            return Err(format!("resume command missing {flag}"));
        }
        // Old records omitted fields that the Rust launcher still supplied.
        let expected = match saved.get(key) {
            Some(value) => value
                .as_str()
                .ok_or_else(|| format!("launch record has invalid {key}"))?,
            None if key == "permission_mode" => PERMISSION_MODE,
            None => continue,
        };
        if sent != expected {
            return Err(format!("resume {flag} differs from the launch record"));
        }
    }
    if saved
        .get("launched_caps")
        .is_some_and(|previous| previous != caps)
    {
        return Err("resume context caps differ from the launch record".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;
    use serde_json::json;

    #[test]
    fn batch_fix_repeated_resume_setting_is_refused() {
        let argv = [
            "claude",
            "--permission-mode",
            "bypassPermissions",
            "--model",
            "fixture",
            "--effort",
            "high",
            "--mcp-config",
            "mcp.json",
            "--settings",
            "settings.json",
            "--model",
            "different",
        ];
        assert!(check(&argv, &json!({"model":"fixture"}), &json!({})).is_err());
    }

    #[test]
    fn resume_without_saved_permission_mode_is_refused_by_flag_name() {
        let saved = json!({"permission_mode": "bypassPermissions", "model": "fixture"});
        let caps = json!({"hard": 5000});
        let argv = [
            "claude",
            "--resume",
            "fixture",
            "--model",
            "fixture",
            "--effort",
            "high",
            "--mcp-config",
            "mcp.json",
            "--settings",
            "settings.json",
        ];
        assert_eq!(
            check(&argv, &saved, &caps).unwrap_err(),
            "resume command missing --permission-mode"
        );
        let mut argv = argv.to_vec();
        argv.extend(["--permission-mode", "different"]);
        assert_eq!(
            check(&argv, &saved, &caps).unwrap_err(),
            "resume --permission-mode differs from the launch record"
        );
        *argv.last_mut().unwrap() = "bypassPermissions";
        assert!(check(&argv, &saved, &caps).is_ok());
    }
}
