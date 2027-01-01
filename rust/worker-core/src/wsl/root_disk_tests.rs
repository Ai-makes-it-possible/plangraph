use super::{cached_drive, registry_drive, try_sockets, LXSS};
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

fn distro(key: &str, name: &str, base: &str, file: &str) -> String {
    format!(
        "\r\nHKEY_CURRENT_USER\\{LXSS}\\{key}\r\n    DistributionName    REG_SZ    {name}\r\n\
         \x20   BasePath    REG_SZ    {base}\r\n    VhdFileName    REG_SZ    {file}\r\n"
    )
}

#[test]
fn registry_selects_one_distro_and_handles_extended_paths() {
    let first = distro(
        "{a}",
        "Fixture One",
        r"D:\Distributions\fixture",
        "ext4.vhdx",
    );
    let second = distro("{b}", "Fixture Two", r"\\?\H:\Image Files", "root.vhdx");
    let both = format!("{first}{second}");
    assert_eq!(registry_drive(&both, Some("Fixture One")), Some('D'));
    assert_eq!(registry_drive(&both, Some("Fixture Two")), Some('H'));
    assert_eq!(registry_drive(&both, Some("other")), None);
    assert_eq!(registry_drive(&both, None), None);
    assert_eq!(registry_drive(&second, Some("other")), None);
    assert_eq!(registry_drive(&second, None), Some('H'));
    assert_eq!(
        registry_drive(&distro("{a}", "One", r"\\share\image", "root.vhdx"), None),
        None
    );
    assert_eq!(
        registry_drive(
            &distro("{a}", "One", r"D:\other", r"\\?\G:\disk.vhdx"),
            None
        ),
        Some('G')
    );
}

#[test]
fn hanging_and_failing_calls_leave_room_for_the_next_socket() {
    let sockets = ["1", "2", "3", "4"].map(PathBuf::from);
    let start = Instant::now();
    let mut seen = Vec::new();
    let result = try_sockets(
        sockets.to_vec(),
        start + Duration::from_secs(1),
        |path, until| {
            seen.push(path.to_owned());
            let mut command = match path.to_str().unwrap() {
                "1" => {
                    let mut sleep = Command::new("sleep");
                    sleep.arg("10");
                    sleep
                }
                "2" | "3" => Command::new("false"),
                _ => panic!("a fourth socket was tried"),
            };
            let error = crate::host_command::output_before(
                &mut command,
                Duration::from_secs(2),
                Some(until),
            )
            .unwrap_err();
            if path == Path::new("1") {
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            } else {
                assert_ne!(error.kind(), io::ErrorKind::TimedOut);
            }
            None
        },
    );
    assert_eq!(result, None);
    assert_eq!(seen, sockets[..3]);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(
        try_sockets(sockets.to_vec(), Instant::now(), |_, _| panic!(
            "deadline expired"
        )),
        None
    );
    assert_eq!(
        try_sockets(
            sockets.to_vec(),
            Instant::now() + Duration::from_secs(1),
            |path, _| (path == Path::new("3")).then_some('D')
        ),
        Some('D')
    );
}

#[test]
fn cache_keeps_only_an_answer_for_the_current_boot() {
    let state = tempfile::tempdir().unwrap();
    let path = state.path();
    assert_eq!(cached_drive(path, "boot-one", || None), None);
    assert_eq!(cached_drive(path, "boot-one", || Some('D')), Some('D'));
    assert_eq!(
        cached_drive(path, "boot-one", || panic!("answer was kept")),
        Some('D')
    );
    assert_eq!(cached_drive(path, "boot-two", || None), None);
    assert_eq!(cached_drive(path, "boot-two", || Some('H')), Some('H'));
    assert_eq!(
        cached_drive(path, "boot-two", || panic!("new answer was kept")),
        Some('H')
    );
}
