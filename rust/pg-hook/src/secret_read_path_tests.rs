use super::{bash, check_tool, fixture, Context};
use serde_json::json;

#[test]
fn a_directory_change_back_restores_the_previous_directory() {
    let f = fixture();
    assert!(bash(
        &f,
        "cd ~/.config/plangraph; cd ~/work; cd -; cat client.key"
    )
    .is_some());
    assert!(bash(&f, "cd ~/.config/plangraph; cd -; cat notes.txt").is_none());
}

#[test]
fn shell_brace_alternatives_are_checked_as_paths() {
    let f = fixture();
    for command in [
        "cat ~/.config/{other,plangraph}/{client.key,feeder.token}",
        "cat ~/{work/notes.txt,.config/plangraph/client.key}",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    assert!(bash(&f, "cat ~/work/{notes.txt,other.txt}").is_none());
}

#[test]
fn shell_brace_ranges_are_checked_as_paths() {
    let f = fixture();
    assert!(bash(&f, "cat ~/.config/plangrap{g..i}/client.key").is_some());
    assert!(bash(&f, "cat ~/work/notes{01..03}.txt").is_none());
}

#[test]
fn word_initial_expansions_are_checked() {
    let f = fixture();
    for command in [
        "cat {$HOME/.config/plangraph/client.key,$HOME/work/notes.txt}",
        "cat {~,work}/.config/plangraph/client.key",
        "{ cat ~/.config/plangraph/client.key; }",
        "cat $\"$HOME/.config/plangraph/client.key\"",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    assert!(bash(&f, &format!("cat $'{}/\\x63lient.key'", f.config.display())).is_some());
    assert!(bash(&f, "cat {~,work}/notes.txt").is_none());
}

#[test]
fn recursive_grep_checks_ancestors_of_credential_directories() {
    let f = fixture();
    let ctx = Context::new(&f.home, None, &f.home.join("work"));
    for path in ["~", "~/.config"] {
        assert!(check_tool("Grep", &json!({"path": path}), &ctx).is_some());
    }
    let ctx = Context::new(&f.home, None, &f.home);
    assert!(check_tool("Grep", &json!({}), &ctx).is_some());
    assert!(check_tool("Grep", &json!({"path": "work"}), &ctx).is_none());
}

#[cfg(unix)]
#[test]
fn symlink_parent_components_resolve_before_credential_checks() {
    let f = fixture();
    let directory = f.config.join("fleet-bus");
    std::fs::create_dir_all(&directory).unwrap();
    std::os::unix::fs::symlink(directory, f.home.join("work/alias")).unwrap();
    for command in ["cat alias/../client.key", "cd -P alias/..; cat client.key"] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    assert!(bash(&f, "cd alias/..; cat notes.txt").is_none());
}

/// Directory-changing builtins and the timing keyword preserve their shell scope.
#[test]
fn fix4_timing_and_directory_builtins_resolve_read_operands() {
    let f = fixture();
    for command in [
        "time -p cd ../.config/plangraph && cat client.key",
        "builtin pushd ../.config/plangraph && cat client.key",
        "eval 'cd ../.config/plangraph' && cat client.key",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    for command in [
        "(time cd ../.config/plangraph); cat client.key",
        "command time cd ../.config/plangraph; cat client.key",
        "pushd ../.config/plangraph && popd && cat client.key",
    ] {
        assert_eq!(bash(&f, command), None, "{command}");
    }
}

/// A search command receives exceptions only for its documented output modes.
#[test]
fn fix4_search_flags_use_the_executables_output_semantics() {
    let f = fixture();
    for command in [
        "ag --silent fixture ~/.config/plangraph/client.key",
        "ag -G -c fixture ~/.config/plangraph/client.key",
        "ag --pager --count fixture ~/.config/plangraph/client.key",
        "rg -L fixture ~/.config/plangraph/client.key",
        "fixture-grep --silent fixture ~/.config/plangraph/client.key",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    for command in [
        "grep --silent fixture ~/.config/plangraph/client.key",
        "rg --quiet fixture ~/.config/plangraph/client.key",
        "rg --files ~/.config/plangraph",
        "ag -f -c fixture ~/.config/plangraph/client.key",
        "ag --files-without-matches fixture ~/.config/plangraph",
        "ag --stats-only fixture ~/.config/plangraph",
        "ag --filename-pattern fixture ~/.config/plangraph",
    ] {
        assert_eq!(bash(&f, command), None, "{command}");
    }
}

/// A failed logical directory change leaves relative reads in the original directory.
#[test]
fn review_failed_logical_change_retains_directory() {
    let f = fixture();
    let command = "cd ../.config/plangraph; cd missing/../../../work; cat client.key";
    assert!(bash(&f, command).is_some());
}

/// Stack edits and rotations can change where the shell resolves a relative read.
#[test]
fn review_directory_stack_affects_relative_reads() {
    let f = fixture();
    for command in [
        "pushd -n ../.config/plangraph && popd && cat client.key",
        "pushd ../.config/plangraph; pushd ~/work; pushd +1; cat client.key",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    assert!(bash(&f, "pushd -n ../.config/plangraph; cat notes.txt").is_none());
}

/// Abbreviated value options cannot confer an output-mode exception through their value.
#[test]
fn review_search_value_abbreviations() {
    let f = fixture();
    for options in ["--lab --quiet", "--lab -l", "--exclude-d -l", "--lab=-l"] {
        let command = format!("grep {options} fixture ~/.config/plangraph/client.key");
        assert!(bash(&f, &command).is_some(), "{command}");
    }
    let command = "grep --lab fixture -l pattern ~/.config/plangraph/client.key";
    assert!(bash(&f, command).is_none());
    let command = "ag --pag -c fixture ~/.config/plangraph/client.key";
    assert!(bash(&f, command).is_some());
}

/// Ripgrep's output mode follows overrides even if JSON is later disabled.
#[test]
fn review_ripgrep_json_overrides_output_mode() {
    let f = fixture();
    for options in [
        "--count --json",
        "-l --json",
        "--files --json",
        "--type-list --json",
        "--count --json --no-json",
    ] {
        let command = format!("rg {options} fixture ~/.config/plangraph/client.key");
        assert!(bash(&f, &command).is_some(), "{command}");
    }
    for options in [
        "--json --no-json -c",
        "-q --json",
        "--quiet --json --no-json",
    ] {
        let command = format!("rg {options} fixture ~/.config/plangraph/client.key");
        assert!(bash(&f, &command).is_none(), "{command}");
    }
}

/// Ripgrep consumes a separate value before reading the next output flag.
#[test]
fn review_ripgrep_value_options() {
    let f = fixture();
    for flag in ["--glob-not", "-G", "--in", "--in0", "--max-bytes"] {
        let command = format!("rg {flag} -q fixture ~/.config/plangraph/client.key");
        assert!(bash(&f, &command).is_some(), "{command}");
    }
    let command = "rg --glob-not fixture -q pattern ~/.config/plangraph/client.key";
    assert!(bash(&f, command).is_none());
}

/// Rotating to the current stack entry makes it the previous directory as well.
#[test]
fn review_current_stack_entry_updates_previous() {
    let f = fixture();
    for command in [
        "cd ~/.config/plangraph; pushd +0; cd -; cat client.key",
        "pushd ~/.config/plangraph; pushd -1; cd -; cat client.key",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
}

/// The option terminator distinguishes literal paths and an unindexed pop.
#[test]
fn review_stack_option_terminator() {
    let f = fixture();
    for name in ["+1", "-1"] {
        std::fs::create_dir(f.config.join(name)).unwrap();
    }
    for command in [
        "pushd ~/.config/plangraph; pushd -- +1; cat ../client.key",
        "pushd ~/.config/plangraph; pushd -- -1; cat ../client.key",
        "cd ~/.config/plangraph; pushd ~/work; popd -- +1; cat client.key",
        "cd ~/.config/plangraph; cd ~/work; pushd -- -; cat client.key",
        "pushd ~/.config/plangraph; pushd -n -- +1; popd; cat ../client.key",
    ] {
        let reason = bash(&f, command).unwrap_or_else(|| panic!("{command}"));
        assert!(reason.contains("which holds keys"), "{reason}");
    }
}

/// An inherited previous directory cannot be resolved from the tool's current directory.
#[test]
fn review_unknown_previous_invalidates_directory() {
    let f = fixture();
    let reason = bash(&f, "cd -; cat .config/plangraph/client.key").unwrap();
    assert!(reason.contains("unresolved directory change"), "{reason}");
    assert!(bash(&f, "cd -; cat ~/work/notes.txt").is_none());
    assert!(bash(&f, "cd -; cd ~/work; cat notes.txt").is_none());
}
