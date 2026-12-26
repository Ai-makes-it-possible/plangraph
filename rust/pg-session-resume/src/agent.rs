//! Per-harness lifecycle command lines, passed directly as argv.

use crate::record::{Agent, Record};

/// Permission mode used by fleet-launch, including launches before the field was saved.
pub const CLAUDE_FLEET_PERMISSION_MODE: &str = "bypassPermissions";

/// Fleet tool restrictions for a new launch or a legacy record without a saved list.
pub fn claude_fleet_disallowed_tools(name: &str) -> &'static str {
    let routing = name == "routing"
        || name
            .strip_prefix("routing-")
            .is_some_and(|seq| seq.len() >= 4 && seq.bytes().all(|byte| byte.is_ascii_digit()));
    if routing {
        "Artifact,SendFeedback,Workflow,ReportFindings"
    } else {
        "Artifact,SendFeedback,Workflow,ReportFindings,AskUserQuestion"
    }
}

/// The stop command for a Claude job: `claude stop` takes the 8-char job id.
pub fn claude_stop(rec: &Record) -> Option<Vec<String>> {
    let job = rec.job_id()?;
    Some(vec!["claude".into(), "stop".into(), job])
}

/// Resume the existing harness handle with the complete prompt as one positional argument.
pub fn resume_cmd(rec: &Record, prompt: &str) -> Result<Vec<String>, &'static str> {
    let handle = rec.handle().ok_or("invalid-launch-claim")?;
    let agent = rec.agent();
    let command = match agent {
        Agent::Claude => ["claude", "--bg", "--resume"],
        Agent::Codex => ["codex", "exec", "resume"],
        Agent::OpenCode => ["opencode", "run", "--session"],
    };
    let mut argv: Vec<_> = command
        .into_iter()
        .chain([handle])
        .map(str::to_owned)
        .collect();
    match agent {
        Agent::Claude => {
            let permission = match rec.value.get("permission_mode") {
                None => CLAUDE_FLEET_PERMISSION_MODE,
                Some(_) => {
                    launch_setting(rec, "permission_mode")?.ok_or("invalid-launch-settings")?
                }
            };
            argv.extend(["--permission-mode".into(), permission.to_owned()]);
            for (key, flag) in [
                ("model", "--model"),
                ("effort", "--effort"),
                ("mcp", "--mcp-config"),
                ("settings_path", "--settings"),
            ] {
                if let Some(value) = launch_setting(rec, key)? {
                    if key == "mcp" {
                        argv.push("--strict-mcp-config".into());
                        // Claude's MCP flag is variadic. Keep the following prompt positional.
                        argv.push(format!("{flag}={value}"));
                    } else {
                        argv.extend([flag.to_owned(), value.to_owned()]);
                    }
                }
            }
            let deny = launch_setting(rec, "disallowed_tools")?
                .unwrap_or_else(|| claude_fleet_disallowed_tools(&rec.label()));
            argv.push(format!("--disallowed-tools={deny}"));
            if let Some(style) = rec.value.get("append_system_prompt") {
                let style = style
                    .as_str()
                    .filter(|s| !s.contains('\0'))
                    .ok_or("invalid-launch-settings")?;
                argv.push(format!("--append-system-prompt={style}"));
            }
        }
        Agent::Codex => {
            if let Some(model) = launch_setting(rec, "model")? {
                argv.extend(["--model".into(), model.to_owned()]);
            }
            for (key, option) in [
                ("effort", "model_reasoning_effort"),
                ("sandbox_mode", "sandbox_mode"),
                ("approval_policy", "approval_policy"),
            ] {
                if let Some(value) = launch_setting(rec, key)? {
                    if !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    {
                        return Err("invalid-launch-settings");
                    }
                    argv.extend(["-c".into(), format!("{option}=\"{value}\"")]);
                }
            }
            // A Claude settings file or a Claude permission mode has no Codex translation.
            if [
                "permission_mode",
                "mcp",
                "settings_path",
                "disallowed_tools",
                "append_system_prompt",
            ]
            .iter()
            .any(|key| !rec.value[*key].is_null())
            {
                return Err("unsupported-resume-settings");
            }
        }
        Agent::OpenCode => {}
    }
    argv.extend(["--".to_owned(), prompt.to_owned()]);
    Ok(argv)
}

/// Missing fields are valid in older records. A malformed saved setting must not use defaults.
fn launch_setting<'a>(rec: &'a Record, key: &str) -> Result<Option<&'a str>, &'static str> {
    if rec.value[key].is_null() {
        return Ok(None);
    }
    rec.str(key)
        .filter(|s| !s.starts_with('-') && !s.contains('\0'))
        .map(Some)
        .ok_or("invalid-launch-settings")
}
