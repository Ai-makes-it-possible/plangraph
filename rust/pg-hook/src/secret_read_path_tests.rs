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
