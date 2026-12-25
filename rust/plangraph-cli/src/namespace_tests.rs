use super::{transaction::rename_new, *};
use std::os::unix::fs::symlink;

const TWO: &str = "files=[]
[[namespace]]
name='first'
old='old/first'
new='new/first'
kind='state'
consumers=[]
[[namespace]]
name='second'
old='old/second'
new='new/second'
kind='state'
consumers=[]
";

fn host() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_path_buf();
    fs::create_dir(home.join("old")).unwrap();
    fs::write(home.join("old/first"), "one").unwrap();
    fs::write(home.join("old/second"), "two").unwrap();
    (root, home)
}
fn text(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}
fn linked(path: PathBuf) -> bool {
    fs::symlink_metadata(path).unwrap().file_type().is_symlink()
}

#[test]
fn namespace_transaction_recovers_without_overwrite() {
    // The second link fails: both moves are undone.
    let (_root, home) = host();
    let (code, rows) = run_with(&home, &home, TWO, Mode::Apply, |target, link| {
        if link.ends_with("second") {
            Err(io::Error::other("injected"))
        } else {
            symlink(target, link)
        }
    });
    assert_eq!(code, 3, "{rows:?}");
    for (name, content) in [("first", "one"), ("second", "two")] {
        assert!(!linked(home.join("old").join(name)));
        assert_eq!(text(home.join("old").join(name)), content);
        assert!(!home.join("new").join(name).exists());
    }

    // Another writer takes the old name in between: both copies stay.
    let (_root, home) = host();
    let (code, rows) = run_with(&home, &home, TWO, Mode::Apply, |_, link| {
        fs::write(link, "concurrent")?;
        Err(io::ErrorKind::AlreadyExists.into())
    });
    assert_eq!(code, 3, "{rows:?}");
    assert!(
        rows.iter().any(|row| row.contains("data retained")),
        "{rows:?}"
    );
    assert_eq!(text(home.join("old/first")), "concurrent");
    assert_eq!(text(home.join("new/first")), "one");
    assert_eq!(run(&home, &home, TWO, Mode::Apply).0, 2);
    assert_eq!(text(home.join("old/first")), "concurrent");
    assert_eq!(text(home.join("new/first")), "one");

    // Cut off between the rename and the link: the next run makes the link.
    let (_root, home) = host();
    fs::create_dir(home.join("new")).unwrap();
    rename_new(&home.join("old/first"), &home.join("new/first")).unwrap();
    assert_eq!(run(&home, &home, TWO, Mode::Check).0, 1);
    assert!(!home.join("old/first").exists());
    let (code, rows) = run(&home, &home, TWO, Mode::Apply);
    assert_eq!(code, 0, "{rows:?}");
    assert!(linked(home.join("old/first")));
    assert_eq!(text(home.join("old/first")), "one");
}

#[test]
fn a_move_never_replaces_a_destination() {
    let (_root, home) = host();
    let refused = rename_new(&home.join("old/first"), &home.join("old/second"));
    assert!(refused.is_err());
    assert_eq!(text(home.join("old/second")), "two");
    assert_eq!(text(home.join("old/first")), "one");
}
