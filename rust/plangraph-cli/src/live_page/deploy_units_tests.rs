//! Text checks of the shipped `plangraph-render` units; see `deploy/README.md`, "Live page".
use regex::Regex;
use std::collections::BTreeMap;

const SERVICE: &str = include_str!("../../../../deploy/systemd/plangraph-render.service");
const TIMER: &str = include_str!("../../../../deploy/systemd/plangraph-render.timer");
const KG: &str =
    include_str!("../../../../deploy/systemd/plangraph-render.service.d/kg.conf.example");
const LIVE_TREE: &str =
    include_str!("../../../../deploy/systemd/plangraph-render.service.d/live-tree.conf.example");
const ENV_EXAMPLE: &str = include_str!("../../../../deploy/systemd/render.env.example");
const UNITS: [(&str, &str); 4] = [
    ("plangraph-render.service", SERVICE),
    ("plangraph-render.timer", TIMER),
    ("kg.conf.example", KG),
    ("live-tree.conf.example", LIVE_TREE),
];
/// The keys whose values name paths or environment variables.
const PATH_KEYS: [&str; 5] = [
    "Environment",
    "EnvironmentFile",
    "ExecStartPre",
    "ExecStart",
    "ExecStopPost",
];

/// The lines as systemd reads them: comment lines dropped, continued lines joined.
fn lines(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut open = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(head) = line.strip_suffix('\\') {
            open = open + head + " ";
        } else {
            found.push(std::mem::take(&mut open) + line);
        }
    }
    found.push(open);
    found
}

/// Every `(section, key, value)` of a unit file, in file order.
fn entries(unit: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    let mut found = Vec::new();
    for line in lines(unit) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.into();
        } else if let Some((key, value)) = line.split_once('=') {
            found.push((section.clone(), key.trim().into(), value.trim().into()));
        }
    }
    found
}

/// All values of one key; systemd adds them up, so a count matters.
fn values(unit: &str, section: &str, key: &str) -> Vec<String> {
    entries(unit)
        .into_iter()
        .filter(|entry| entry.0 == section && entry.1 == key)
        .map(|entry| entry.2)
        .collect()
}

#[test]
fn the_render_service_is_a_oneshot_that_survives_a_failed_follow_and_check() {
    assert_eq!(values(SERVICE, "Service", "Type"), ["oneshot"]);
    assert!(!lines(SERVICE).iter().any(|line| line == "[Install]"));
    assert_eq!(values(SERVICE, "Service", "ExecStart").len(), 1);
    // ExecStartPost is skipped when ExecStart fails: the check hook must be ExecStopPost.
    assert_eq!(values(SERVICE, "Service", "ExecStartPost"), [""; 0]);
    // The `-` keeps a failed follow from blocking the render, and a failed check from the unit.
    for hook in ["ExecStartPre", "ExecStopPost"] {
        let found = values(SERVICE, "Service", hook);
        assert!(
            found.len() == 1 && found[0].starts_with('-'),
            "{hook}: {found:?}"
        );
    }
}

#[test]
fn the_render_timer_ticks_every_five_minutes_from_boot() {
    for (section, key, want) in [
        ("Timer", "OnBootSec", "2min"),
        ("Timer", "OnUnitActiveSec", "5min"),
        ("Timer", "AccuracySec", "15s"),
        ("Install", "WantedBy", "timers.target"),
    ] {
        assert_eq!(values(TIMER, section, key), [want], "{key}");
    }
    // A missed tick is worthless: the next one renders the same head.
    for key in ["OnCalendar", "Persistent"] {
        assert_eq!(values(TIMER, "Timer", key), [""; 0], "{key}");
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
    let files = UNITS.into_iter().chain([
        ("render.env.example", ENV_EXAMPLE),
        ("plan-page.conf.example", super::PLAN_NGINX),
        (
            "deploy/README.md",
            include_str!("../../../../deploy/README.md"),
        ),
        ("publish_tests.rs", include_str!("publish_tests.rs")),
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
        if !PATH_KEYS.contains(&key.as_str()) {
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
                || ["/bin/bash", "/usr/bin/python3"].contains(&token);
            if token.starts_with(['/', '%', '$']) && !portable {
                found.push(format!("{key} {token}"));
            }
        }
    }
    found
}

#[test]
fn the_render_units_use_only_portable_paths() {
    for (name, unit) in UNITS {
        assert_eq!(leaks(unit), [""; 0], "{name}");
    }
}

/// A backslash continues a line, and only a line that begins with `#` or `;` is a comment.
#[test]
fn a_unit_is_read_as_systemd_reads_it() {
    let unit = "[Service]\nEnvironment=A=%h/a \\\n# skipped\n  B=/etc/leak PLANGRAPH_X=1\n\
                ExecStart=%h/bin/x # /etc/after-hash\n";
    let expected = ["Environment /etc/leak", "ExecStart /etc/after-hash"];
    assert_eq!(leaks(unit), expected);
    let environment = values(unit, "Service", "Environment");
    assert!(environment.len() == 1 && environment[0].ends_with("PLANGRAPH_X=1"));
}

#[test]
fn every_variable_of_the_render_units_is_in_the_env_example() {
    let documented = Regex::new(r"(?m)^\s*#?\s*(PLANGRAPH_[A-Z0-9_]+)\s*=").unwrap();
    let documented: Vec<_> = documented
        .captures_iter(ENV_EXAMPLE)
        .map(|found| found.get(1).unwrap().as_str())
        .collect();
    let used = Regex::new(r"PLANGRAPH_[A-Z0-9_]+").unwrap();
    for (name, unit) in UNITS {
        for (_, key, value) in entries(unit) {
            if !PATH_KEYS.contains(&key.as_str()) {
                continue;
            }
            for found in used.find_iter(&value) {
                let variable = found.as_str();
                assert!(documented.contains(&variable), "{name} uses {variable}");
            }
        }
    }
}

/// The drop-in and the env example keep the gate state outside the web-served output.
#[test]
fn the_render_state_path_is_outside_the_output_folder() {
    let assignments = values(LIVE_TREE, "Service", "Environment");
    let example = lines(ENV_EXAMPLE);
    let drop_in: BTreeMap<_, _> = assignments
        .iter()
        .filter_map(|assignment| assignment.split_once('='))
        .collect();
    let env: BTreeMap<_, _> = example
        .iter()
        .filter_map(|line| line.split_once('='))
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
