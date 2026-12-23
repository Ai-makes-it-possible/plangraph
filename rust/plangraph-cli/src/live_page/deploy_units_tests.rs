//! Text checks of the shipped `plangraph-render` units; see `deploy/README.md`, "Live page".
use super::simple_form;
use regex::Regex;
use std::collections::BTreeMap;

const SERVICE: &str = "systemd/plangraph-render.service";
const TIMER: &str = "systemd/plangraph-render.timer";
const LIVE_TREE: &str = "systemd/plangraph-render.service.d/live-tree.conf.example";
const ENV_EXAMPLE: &str = "systemd/render.env.example";
const UNITS: [&str; 4] = [
    SERVICE,
    TIMER,
    "systemd/plangraph-render.service.d/kg.conf.example",
    LIVE_TREE,
];
/// The keys whose values name paths or environment variables.
const PATH_KEYS: [&str; 5] = [
    "Environment",
    "EnvironmentFile",
    "ExecStartPre",
    "ExecStart",
    "ExecStopPost",
];

/// Every `(section, key, value)` of a unit file, in file order.
fn entries(unit: &str) -> Vec<(&str, &str, &str)> {
    let mut section = "";
    let mut found = Vec::new();
    for line in unit.lines().map(str::trim) {
        if line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some((key, value)) = line.split_once('=') {
            found.push((section, key.trim(), value.trim()));
        }
    }
    found
}

/// All values of one key; systemd adds them up, so a count matters.
fn values<'a>(unit: &'a str, section: &str, key: &str) -> Vec<&'a str> {
    entries(unit)
        .into_iter()
        .filter(|entry| entry.0 == section && entry.1 == key)
        .map(|entry| entry.2)
        .collect()
}

#[test]
fn the_render_service_is_a_oneshot_that_survives_a_failed_follow_and_check() {
    let service = simple_form(SERVICE);
    assert_eq!(values(service, "Service", "Type"), ["oneshot"]);
    assert!(!service.lines().any(|line| line.trim() == "[Install]"));
    assert_eq!(values(service, "Service", "ExecStart").len(), 1);
    // ExecStartPost is skipped when ExecStart fails: the check hook must be ExecStopPost.
    assert_eq!(values(service, "Service", "ExecStartPost"), [""; 0]);
    // The `-` keeps a failed follow from blocking the render, and a failed check from the unit.
    for hook in ["ExecStartPre", "ExecStopPost"] {
        let found = values(service, "Service", hook);
        assert!(
            found.len() == 1 && found[0].starts_with('-'),
            "{hook}: {found:?}"
        );
    }
}

#[test]
fn the_render_timer_ticks_every_five_minutes_from_boot() {
    let timer = simple_form(TIMER);
    for (section, key, want) in [
        ("Timer", "OnBootSec", "2min"),
        ("Timer", "OnUnitActiveSec", "5min"),
        ("Timer", "AccuracySec", "15s"),
        ("Install", "WantedBy", "timers.target"),
    ] {
        assert_eq!(values(timer, section, key), [want], "{key}");
    }
    // A missed tick is worthless: the next one renders the same head.
    for key in ["OnCalendar", "Persistent"] {
        assert_eq!(values(timer, "Timer", key), [""; 0], "{key}");
    }
}

#[test]
fn the_shipped_render_files_name_no_host_home_or_token() {
    let refused = [
        ("a home directory", r"/(?:home|Users)/"),
        ("a Windows path", r"(?:^|[^A-Za-z0-9])[A-Za-z]:[\\/]"),
        ("a .local host", r"[A-Za-z0-9_-]\.local\b"),
        ("a token literal", concat!(r"gh[a-z]{1,3}_|github", "_pat_")),
        (
            "a token assignment",
            r"(?i)\b\w*(?:token|secret|password|passwd)\w*\s*=\s*\S[A-Za-z0-9_\-]{20,}",
        ),
    ]
    .map(|(what, pattern)| (what, Regex::new(pattern).unwrap()));
    let address = Regex::new(r"\b\d{1,3}(?:\.\d{1,3}){3}\b").unwrap();
    let read = UNITS
        .into_iter()
        .chain([ENV_EXAMPLE, "nginx/plan-page.conf.example"])
        .map(|path| (path, simple_form(path)));
    let files = read.chain([
        (
            "deploy/README.md",
            include_str!("../../../../deploy/README.md"),
        ),
        ("publish_tests.rs", include_str!("publish_tests.rs")),
        ("deploy_form_tests.rs", include_str!("deploy_form_tests.rs")),
        (
            "deploy_nginx_tests.rs",
            include_str!("deploy_nginx_tests.rs"),
        ),
        (
            "deploy_units_tests.rs",
            include_str!("deploy_units_tests.rs"),
        ),
    ]);
    for (name, text) in files {
        for (number, line) in text.lines().enumerate() {
            let at = format!("{name}:{}", number + 1);
            for (what, pattern) in &refused {
                assert!(!pattern.is_match(line), "{at} has {what}");
            }
            for ip in address.find_iter(line) {
                assert_eq!(ip.as_str(), "127.0.0.1", "{at}");
            }
        }
    }
}

/// Every `key token` of a unit whose path only one host has.
fn leaks(unit: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (_, key, value) in entries(unit) {
        if !PATH_KEYS.contains(&key) {
            continue;
        }
        // `shlex` would end the line at a `#`, which systemd reads as part of the value.
        let value = value.trim_start_matches('-').replace('#', "_");
        for token in shlex::split(&value).unwrap_or_else(|| panic!("{key}: {value}")) {
            // Every assignment of an `Environment=` list names its own value.
            let token = match token.split_once('=') {
                Some((_, assigned)) if key == "Environment" => assigned,
                _ => &token,
            };
            let portable = token.starts_with("%h")
                || token.starts_with("$PLANGRAPH_")
                || token == "/bin/bash"
                || token.strip_prefix("/usr/bin/") == Some("python3");
            if token.starts_with(['/', '%', '$']) && !portable {
                found.push(format!("{key} {token}"));
            }
        }
    }
    found
}

#[test]
fn the_render_units_use_only_portable_paths() {
    for name in UNITS {
        assert_eq!(leaks(simple_form(name)), [""; 0], "{name}");
    }
}

/// Only a line that begins with `#` or `;` is a comment; a `#` further on is part of the value.
#[test]
fn a_hash_inside_a_value_hides_no_path() {
    let unit = "[Service]\n# /etc/comment\nExecStart=%h/bin/x # /etc/after-hash\n";
    assert_eq!(leaks(unit), ["ExecStart /etc/after-hash"]);
}

#[test]
fn every_variable_of_the_render_units_is_in_the_env_example() {
    let documented = Regex::new(r"(?m)^\s*#?\s*(PLANGRAPH_[A-Z0-9_]+)\s*=").unwrap();
    let documented: Vec<_> = documented
        .captures_iter(simple_form(ENV_EXAMPLE))
        .map(|found| found.get(1).unwrap().as_str())
        .collect();
    let used = Regex::new(r"PLANGRAPH_[A-Z0-9_]+").unwrap();
    for name in UNITS {
        for (_, key, value) in entries(simple_form(name)) {
            if !PATH_KEYS.contains(&key) {
                continue;
            }
            for found in used.find_iter(value) {
                let variable = found.as_str();
                assert!(documented.contains(&variable), "{name} uses {variable}");
            }
        }
    }
}

/// The drop-in and the env example keep the gate state outside the web-served output.
#[test]
fn the_render_state_path_is_outside_the_output_folder() {
    let drop_in: BTreeMap<_, _> = values(simple_form(LIVE_TREE), "Service", "Environment")
        .into_iter()
        .filter_map(|assignment| assignment.split_once('='))
        .collect();
    let env: BTreeMap<_, _> = simple_form(ENV_EXAMPLE)
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .collect();
    for (name, set) in [
        ("live-tree.conf.example", drop_in),
        ("render.env.example", env),
    ] {
        let state = set.get("PLANGRAPH_STATE").copied().unwrap_or_default();
        let out = format!("{}/", set["PLANGRAPH_OUT"].trim_end_matches('/'));
        assert!(
            !state.is_empty() && !state.starts_with(&out),
            "{name}: {state:?}"
        );
    }
}
