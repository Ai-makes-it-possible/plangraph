use super::super::pytest::pytest_value;
use super::*;

/// Playwright consumes artifact and browser settings before pytest locates tests.
#[test]
fn fix4_playwright_option_values_never_select_test_paths() {
    for flag in [
        "--base-url",
        "--browser",
        "--browser-channel",
        "--device",
        "--output",
        "--playwright-debug",
        "--screenshot",
        "--slowmo",
        "--tracing",
        "--video",
    ] {
        assert!(pytest_value(flag), "missing value option {flag}");
    }
    for command in [
        "pytest --output tests/test_example.py",
        "pytest --base-url https://example.invalid/test.py",
        "uv run pytest --output tests/test_example.py",
        "pytest --fixture-plugin-option tests/test_example.py",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    for command in [
        "pytest --headed --output tests/report.py tests/test_example.py",
        "pytest --fixture-plugin-option config -- tests/test_example.py",
        "pytest --browser chromium -k one",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}

fn at_directory(cwd: &Path, command: &str) -> bool {
    let payload = json!({"cwd": cwd, "tool_name": "Bash", "tool_input": {"command": command}});
    refusal(payload.to_string().as_bytes(), "worker-a").is_some()
}

/// An unquoted shell timing prefix preserves the builtin's directory change.
#[test]
fn fix4_shell_time_keeps_cd_in_the_current_shell() {
    let checkout = tempfile::tempdir().unwrap();
    let suite = checkout.path().join("tests");
    let unit = suite.join("unit");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(checkout.path().join(".git"), "").unwrap();

    for command in [
        "time cd .. && pytest .",
        "time -p builtin cd .. && pytest .",
    ] {
        assert!(at_directory(&unit, command), "{command}");
    }
    for command in [
        "command time cd ..; pytest .",
        "command /usr/bin/time cd ..; pytest .",
        "\"time\" cd ..; pytest .",
        "(time cd ..); pytest .",
    ] {
        assert!(!at_directory(&unit, command), "{command}");
    }
}

/// Shell builtins that can move the working directory affect following path checks.
#[test]
fn fix4_directory_builtins_keep_or_invalidate_the_test_directory() {
    let checkout = tempfile::tempdir().unwrap();
    let suite = checkout.path().join("tests");
    let unit = suite.join("unit");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(checkout.path().join(".git"), "").unwrap();
    for (cwd, command, broad) in [
        (&unit, "pushd .. && pytest .", true),
        (&suite, "pushd unit && popd && pytest .", true),
        (&unit, "eval 'cd ..' && pytest .", true),
        (&unit, ". fixture && pytest .", true),
        (&unit, "pushd -n .. && pytest .", false),
        (&unit, "bash -c 'pushd ..'; pytest .", false),
    ] {
        assert_eq!(at_directory(cwd, command), broad, "{command}");
    }
}

/// Separate option operands in wrappers and child shells lead to the real test command.
#[test]
fn fix4_wrapper_values_and_optional_flags_preserve_the_child_command() {
    for command in [
        "uv run --config-settings fixture=value pytest",
        "uv run --tls-ca-store system pytest",
        "uv run --trusted-host example.invalid pytest",
        "sudo --command-timeout 20 pytest",
        "sudo --close-from 8 pytest",
        "sudo --chroot /fixture pytest",
        "xargs --replace pytest",
        "zsh --emulate sh -c 'pytest'",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
}

/// Command lookups do not run their operands, and sh can expose either timing dialect.
#[test]
fn fix4_command_lookup_and_sh_timing_keep_scope() {
    let checkout = tempfile::tempdir().unwrap();
    let suite = checkout.path().join("tests");
    let unit = suite.join("unit");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(checkout.path().join(".git"), "").unwrap();
    assert!(whole_suite("command -pv pytest", 0).is_none());
    assert!(at_directory(&suite, "command -v cd unit; pytest ."));
    assert!(at_directory(&unit, "sh -c 'time cd .. && pytest .'"));
    assert!(at_directory(&suite, "sh -c 'time cd unit; pytest .'"));
}

/// Multiple timing prefixes stay local, while quoted option words end the prefix.
#[test]
fn fix4_timing_keyword_boundaries_respect_shell_quoting() {
    let checkout = tempfile::tempdir().unwrap();
    let suite = checkout.path().join("tests");
    let unit = suite.join("unit");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(checkout.path().join(".git"), "").unwrap();
    assert!(at_directory(&unit, "time -p time -- cd .. && pytest ."));
    assert!(at_directory(&suite, "time \"-p\" cd unit; pytest ."));
    assert!(at_directory(&suite, "time -p -p cd unit; pytest ."));
}
