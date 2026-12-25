//! Live-facts decisions: the RAM budget, PSI pacing and unknown-host refusal.
use super::*;

fn live_facts(host: &str, running: usize, free_ram: u64) -> HostFacts {
    serde_json::from_value(json!({
        "host":host, "free_ram_bytes":free_ram,
        "free_disk_bytes":20000000000u64, "quota_remaining_percent":80,
        "observed_at":1000, "now":1000, "running_writers":running
    }))
    .unwrap()
}
fn cpu(cpus: usize, load1: Option<f64>, psi: bool) -> capacity::Cpu {
    capacity::Cpu { cpus, load1, psi }
}
#[test]
fn live_slots_follow_free_ram_above_the_floor_not_load() {
    let mut policy = Policy::default();
    policy.max_writers.insert("fixture-worker".into(), 7);
    // 7 GB free - 3 GB floor = 4 GB = one 4 GB writer on top of the 5 running.
    let mut facts = live_facts("fixture-worker", 5, 7_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(12, Some(0.5), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!((b.slots_by_ram, b.limit, b.load_paced), (1, Some(6), false));
    assert_eq!(facts.free_ram_bytes, 4_000_000_000);
    assert_eq!(admit(&facts, &policy), Admission::Admit);
    facts.running_writers = 6;
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("max_writers".into())
    );
    // Load 11.5 on 12 cpus changes nothing: only RAM sets the slots.
    let mut facts = live_facts("fixture-worker", 5, 7_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(12, Some(11.5), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!(b.limit, Some(6));
    assert_eq!(admit(&facts, &policy), Admission::Admit);
}
#[test]
fn without_a_psi_file_load_falls_back_to_one_new_writer_per_tick_and_says_so() {
    // The workstation of 2026-11-24: 32 cpus, load1 ~100, 86 GB free, no writer.
    let mut policy = Policy::default();
    policy.max_writers.insert("workstation".into(), 8);
    let mut facts = live_facts("workstation", 0, 86_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(100.0), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!(b.slots_by_ram, 20);
    assert_eq!(
        (b.new_writers_allowed, b.load_paced, b.limit),
        (1, true, Some(1))
    );
    assert_eq!(admit(&facts, &policy), Admission::Admit);
    facts.running_writers = 1;
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("max_writers".into())
    );
    // With a PSI file the same load does not pace.
    policy.max_writers.insert("workstation".into(), 8);
    let mut facts = live_facts("workstation", 0, 86_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(100.0), true),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!((b.new_writers_allowed, b.load_paced), (8, false));
}
#[test]
fn a_host_the_policy_does_not_list_refuses_by_name_even_with_free_ram() {
    let mut policy = Policy::default();
    let mut facts = live_facts("mystery", 0, 86_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(1.0), false),
        capacity::Limits {
            writer_ceiling: Some(9),
            ..capacity::Limits::default()
        },
    )
    .unwrap();
    assert_eq!(
        (b.slots_by_ram, b.new_writers_allowed, b.limit),
        (20, 0, None)
    );
    assert!(!policy.max_writers.contains_key("mystery"));
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("unknown_host:mystery".into())
    );
}

#[test]
fn no_free_ram_above_the_floor_gives_no_slot_whatever_the_load() {
    let mut policy = Policy::default();
    let mut facts = live_facts("dell", 0, 3_500_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(0.0), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!((b.slots_by_ram, b.limit), (0, Some(0)));
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("max_writers".into())
    );
}

/// Fixtures that drive `decide` with private proc counters and a fixed tick.
#[cfg(target_os = "linux")]
mod proc_fixture;
