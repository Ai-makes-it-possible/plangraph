//! The shipped Keeper unit starts again after any exit that nobody ordered.
#[test]
fn the_keeper_unit_restarts_after_every_exit() {
    let unit = include_str!("../../../deploy/systemd/plangraph-keeper.service");
    let restart: Vec<_> = unit
        .lines()
        .filter(|line| line.starts_with("Restart="))
        .collect();
    assert_eq!(restart, ["Restart=always"]);
}
