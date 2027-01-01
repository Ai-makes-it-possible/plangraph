use super::*;

const HOME: &str = "/srv/fixture";
const FILE: &str = "# mine: keep this comment\nhost = \"box\"\n\n[selection]\nbuild = \"ordered\"\n\n# the fast one\n[[drives]]\npath = \"/mnt/a\"\nroles = [\"build\"]\norder = 1\nmin_free_gb = 50\n\n[[drives]]\npath = \"$HOME/.cache\"\nroles = [\"build\", \"tmp\"]\norder = 2\n\n[[drives]]\npath = \"/mnt/c\"\nroles = [\"build\"]\norder = 3\n";

fn order_of(text: &str) -> Vec<(String, u32)> {
    let profile = HostProfile::parse(text).unwrap();
    let mut drives: Vec<_> = profile
        .drives
        .iter()
        .map(|d| (d.path.clone(), d.order))
        .collect();
    drives.sort_by_key(|d| d.1);
    drives
}

fn change(args: &[&str]) -> Change {
    parse_change(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap()
}

#[test]
fn moving_a_drive_renumbers_the_others_and_keeps_every_comment() {
    let home = Path::new(HOME);
    let moved = apply(FILE, home, "/mnt/c", &change(&["--order", "1"])).unwrap();
    let names: Vec<_> = order_of(&moved).into_iter().map(|d| d.0).collect();
    assert_eq!(names, ["/mnt/c", "/mnt/a", "$HOME/.cache"]);
    assert!(moved.contains("# mine: keep this comment") && moved.contains("# the fast one"));
    let last = apply(FILE, home, "/mnt/a", &change(&["--order", "9"])).unwrap();
    assert_eq!(order_of(&last)[2].0, "/mnt/a");
    let same = apply(FILE, home, "/mnt/a", &change(&["--order", "1"])).unwrap();
    assert_eq!(same, FILE);
}

#[test]
fn the_floor_and_the_exclusion_change_only_their_drive_and_a_blank_reason_is_refused() {
    let home = Path::new(HOME);
    let floored = apply(
        FILE,
        home,
        "$HOME/.cache",
        &change(&["--min-free-gb", "120"]),
    )
    .unwrap();
    let profile = HostProfile::parse(&floored).unwrap();
    assert_eq!(profile.drives[1].min_free_gb, 120);
    assert_eq!(profile.drives[0].min_free_gb, 50);
    let out = apply(FILE, home, "/mnt/a", &change(&["--exclude", "SMART warns"])).unwrap();
    assert_eq!(
        HostProfile::parse(&out).unwrap().drives[0]
            .exclude
            .as_deref(),
        Some("SMART warns")
    );
    let back = apply(&out, home, "/mnt/a", &change(&["--include"])).unwrap();
    assert!(HostProfile::parse(&back).unwrap().drives[0]
        .exclude
        .is_none());
    let blank = apply(FILE, home, "/mnt/a", &change(&["--exclude", " "])).unwrap_err();
    assert!(blank.contains("without a reason"), "{blank}");
}

#[test]
fn a_change_against_an_older_reading_is_refused_and_a_current_one_goes_through() {
    let home = Path::new(HOME);
    let read = reading(FILE);
    let edited = format!("{FILE}# someone added a line\n");
    let stale = apply(
        &edited,
        home,
        "/mnt/a",
        &change(&["--order", "2", "--expect", &read]),
    );
    assert!(stale.unwrap_err().starts_with("stale:"));
    assert!(apply(
        FILE,
        home,
        "/mnt/a",
        &change(&["--order", "2", "--expect", &read])
    )
    .is_ok());
    assert_eq!(read.len(), 12);
    assert_ne!(read, reading(&edited));
}

#[test]
fn an_unlisted_drive_and_a_bad_option_are_refused() {
    let home = Path::new(HOME);
    let err = apply(FILE, home, "/mnt/zz", &change(&["--order", "1"])).unwrap_err();
    assert!(err.contains("not a drive of this profile"));
    assert!(parse_change(&["--order".into(), "x".into()]).is_err());
    assert!(parse_change(&["--order".into()]).is_err());
    assert!(parse_change(&["--what".into()]).is_err());
    let both = ["--include", "--exclude", "why"].map(String::from);
    assert!(parse_change(&both).is_err());
}

#[test]
fn a_replaced_file_leaves_the_old_one_beside_it_and_show_prints_the_reading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("box.toml");
    std::fs::write(&path, FILE).unwrap();
    let text = apply(FILE, Path::new(HOME), "/mnt/c", &change(&["--order", "1"])).unwrap();
    replace(&path, FILE, &text).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let backup = dir
        .path()
        .join(format!("box.toml.before-set-{}", reading(FILE)));
    assert_eq!(std::fs::read_to_string(backup).unwrap(), FILE);
    let shown = show(&text, &HostProfile::parse(&text).unwrap());
    assert!(shown.starts_with(&format!("READING {}\n", reading(&text))));
    assert!(shown.contains("1 /mnt/c min_free_gb=5\n"));
}
