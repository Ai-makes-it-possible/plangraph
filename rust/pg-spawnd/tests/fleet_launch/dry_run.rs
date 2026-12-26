use super::sandbox::{Launcher, Sandbox};
use serde::Deserialize;
use serde_json::json;
use std::fs;

pub(super) const ROUTER_CORE_APPEND: &str = "\n\nInvoke the skill router-core at startup (skills/router-core/SKILL.md in the plangraph checkout). Follow its Batch mode procedure for multi-item router work.";

#[derive(Deserialize)]
struct Case {
    name: String,
    role: String,
    session_role: String,
    flags: Vec<String>,
    window: u32,
    /// The window a worker role gets from the Rust launcher: its handoff cap.
    worker_window: Option<u32>,
    caps: String,
    deny_question: bool,
}

pub fn check(launcher: &Launcher) {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../fixtures/fleet-launch/dry-run.json")).unwrap();
    for case in cases {
        eprintln!("checking {} preview", case.name);
        let s = Sandbox::new(launcher);
        let (window, file) = match (case.worker_window, launcher) {
            (Some(window), Launcher::Rust(_)) => (window, "worker"),
            _ => (case.window, "caps"),
        };
        let settings = format!("$ROOT/state/launch-settings/{file}-{}.json", case.caps);
        let expected = include_str!("../fixtures/fleet-launch/dry-run.txt")
            .replace("$WINDOW", &window.to_string())
            .replace("$SETTINGS", &settings)
            .replace("$ROLE", &case.session_role)
            .replace(
                "$DENY_QUESTION",
                if case.deny_question {
                    ",AskUserQuestion"
                } else {
                    ""
                },
            );
        // Only the Rust launcher appends the router-core startup instruction.
        let expected = if case.role == "routing" && matches!(launcher, Launcher::Rust(_)) {
            let style = fs::read_to_string(s.path("router/ops/terse-style.txt")).unwrap();
            let length =
                style.trim_end_matches('\n').chars().count() + ROUTER_CORE_APPEND.chars().count();
            expected.replace("<881 chars>", &format!("<{length} chars>"))
        } else {
            expected
        };
        let stderr = format!(
            "fleet-launch: admission allowed\nfleet-launch: dry run: {settings} is written by the real launch (lean profile + both compact variables = {window})\n"
        );
        let out = s
            .launch(&case.role)
            .args(case.flags)
            .arg("--dry-run")
            .output()
            .unwrap();
        s.expect(&out, 0, &expected, &stderr);
        s.no_launch();
        let text = String::from_utf8_lossy(&out.stdout);
        assert_fixed_permission_mode(case.name.as_str(), text.split_whitespace());
    }
    if matches!(launcher, Launcher::Pinned(_) | Launcher::Rust(_)) {
        check_pinned_profile(launcher);
    }
}

/// Fleet seats are attended operator sessions launched in `bypassPermissions` by decision; the
/// launcher owns that flag, a card cannot widen it, and no wider flag is ever added.
pub(super) fn assert_fixed_permission_mode<'a>(name: &str, args: impl Iterator<Item = &'a str>) {
    let args: Vec<&str> = args.collect();
    let modes: Vec<&&str> = args
        .iter()
        .enumerate()
        .filter(|(_, arg)| arg.starts_with("--permission-mode"))
        .map(|(at, _)| &args[at + 1])
        .collect();
    assert_eq!(
        modes,
        [&"bypassPermissions"],
        "{name}: one pinned permission mode"
    );
    for wider in ["danger-full-access", "--dangerously-skip-permissions"] {
        assert!(
            !args.iter().any(|arg| arg.contains(wider)),
            "{name} launches with {wider}"
        );
    }
}

fn check_pinned_profile(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    let profile = "router/ops/fleet-settings.json";
    let mut settings = s.json(profile);
    settings["env"]["AUTOOS_CTX_HANDOFF"] = json!("110000");
    settings["env"]["AUTOOS_CTX_HARD"] = json!("170000");
    for key in [
        "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
        "CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS",
    ] {
        settings["env"][key] = json!("400000");
    }
    s.write_json(profile, settings);
    let out = s
        .launch("review")
        .args(["--ctx-guard", "110000,170000", "--dry-run"])
        .output()
        .unwrap();
    let expected = include_str!("../fixtures/fleet-launch/dry-run.txt")
        .replace("$WINDOW", "400000")
        .replace("$SETTINGS", "$ROOT/router/ops/fleet-settings.json")
        .replace("$ROLE", "review")
        .replace("$DENY_QUESTION", ",AskUserQuestion");
    s.expect(&out, 0, &expected, "fleet-launch: admission allowed\n");
    s.no_launch();
}

/// Read the profile Claude actually receives for shared and generated settings.
pub(super) fn fleet_launch_preserves_sendmessage_route_profile() {
    let project: serde_json::Value =
        serde_json::from_str(include_str!("../../../../.claude/settings.json")).unwrap();
    let route = project["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["matcher"] == "SendMessage")
        .unwrap();
    let unrelated = json!({"matcher":"Read", "hooks":[{"type":"command", "command":"fixture"}]});
    let profile = "router/ops/fleet-settings.json";
    let generated = "state/launch-settings/caps-110000-170000.json";

    for pinned in [true, false] {
        let s = Sandbox::new(&Launcher::Rust(None));
        let mut doc = s.json(profile);
        // An absent hook in the tracked input must fail the launch assertion below.
        let hooks = doc["hooks"]["PreToolUse"].take();
        let mut groups = hooks.as_array().cloned().unwrap_or_default();
        groups.push(unrelated.clone());
        doc["hooks"]["PreToolUse"] = json!(groups);
        if pinned {
            doc["env"]["AUTOOS_CTX_HANDOFF"] = json!("110000");
            doc["env"]["AUTOOS_CTX_HARD"] = json!("170000");
            doc["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"] = json!("400000");
            doc["env"]["CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS"] = json!("400000");
        }
        s.write_json(profile, doc);
        let launch = || {
            let mut command = s.launch("review");
            command
                .env("FLEET_COMPACT_WINDOW", "400000")
                .args(["--ctx-guard", "110000,170000"]);
            command
        };
        if !pinned {
            let preview = launch().arg("--dry-run").output().unwrap();
            assert!(preview.status.success(), "{preview:?}");
            s.no_launch();
            assert!(!s.path(generated).exists());
        }
        let output = launch().output().unwrap();
        assert!(output.status.success(), "{}", s.normalize(&output.stderr));
        let child = s.json("child.json");
        let args = child["argv"].as_array().unwrap();
        let settings = args
            .windows(2)
            .find(|pair| pair[0] == "--settings")
            .unwrap();
        let expected = if pinned { profile } else { generated };
        assert_eq!(
            settings[1].as_str().unwrap(),
            s.path(expected).to_str().unwrap()
        );
        let selected = s.json(expected);
        assert_eq!(selected["hooks"]["PreToolUse"], json!([route, unrelated]));
    }
}
