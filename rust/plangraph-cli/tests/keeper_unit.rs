//! The shipped Keeper unit restarts after unordered exits and limits allocator arenas.
#[test]
fn the_keeper_unit_restarts_after_every_exit() {
    let unit = include_str!("../../../deploy/systemd/plangraph-keeper.service");
    let restart: Vec<_> = unit
        .lines()
        .filter(|line| line.starts_with("Restart="))
        .collect();
    assert_eq!(restart, ["Restart=always"]);
}

/// Require a single arena limit in the shipped Keeper service.
#[test]
fn the_keeper_unit_limits_allocator_arenas() {
    let unit = include_str!("../../../deploy/systemd/plangraph-keeper.service");
    let arena_limits: Vec<_> = unit
        .lines()
        .filter(|line| line.starts_with("Environment=MALLOC_ARENA_MAX="))
        .collect();
    assert_eq!(arena_limits, ["Environment=MALLOC_ARENA_MAX=2"]);
}
