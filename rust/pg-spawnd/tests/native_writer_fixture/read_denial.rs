//! Emulate only the private read boundary while running the real probe child.
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap())
}

fn log(path: &Path) {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(b"x")
        .unwrap();
}

/// Count each real denial attempt and optionally hide its same marker until the child exits.
pub(super) fn before_probe(args: &[&str], child: usize) -> Option<PathBuf> {
    let [_, "--child-read-denial", _, denied] = &args[child..] else {
        return None;
    };
    let home = home();
    assert!(home.join("expect-read-denial").is_file());
    assert_read_rule(args, &home.join(".config/plangraph/reader.json"));
    let denied = Path::new(denied);
    assert_read_rule(args, denied);
    log(&home.join("read-denial-proofs"));
    if home.join("ineffective-read-denial").exists() {
        return None;
    }
    fs::rename(denied, denied.with_extension("hidden")).unwrap();
    Some(denied.to_owned())
}

/// Record entry before checking that the opted-in model received the probed profile.
pub(super) fn model_start(args: &[&str]) {
    let home = home();
    if home.join("expect-read-denial").is_file() {
        log(&home.join("model-starts"));
        assert_read_rule(args, &home.join(".config/plangraph/reader.json"));
        let expected = if args.contains(&"resume") {
            b"xx".as_slice()
        } else {
            b"x".as_slice()
        };
        assert_eq!(fs::read(home.join("read-denial-proofs")).unwrap(), expected);
    }
}

/// Verify the selected profile and the exact private rule in the fixture argv.
fn assert_read_rule(args: &[&str], path: &Path) {
    let deny = format!("{}=\"none\"", serde_json::to_string(path).unwrap());
    assert!(args.contains(&"default_permissions=\"writer\""));
    assert!(!args.iter().any(|arg| arg.starts_with("sandbox_mode=")));
    assert!(args
        .iter()
        .any(|arg| arg.starts_with("permissions.writer.filesystem=") && arg.contains(&deny)));
}
