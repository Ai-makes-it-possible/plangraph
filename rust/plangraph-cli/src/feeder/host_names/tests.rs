use super::super::{writer_limit, Policy};
use super::*;

const LIMITS: [(&str, usize); 4] = [
    ("coding-vm", 3),
    ("dell-build", 5),
    ("ws-build", 8),
    ("tower-1", 2),
];
const FORMER: [(&str, &str); 4] = [
    ("coding", "coding-vm"),
    ("dell", "dell-build"),
    ("workstation", "ws-build"),
    ("ws", "ws-build"),
];

/// The committed deploy policy and the built-in one name the same four computers.
fn policies() -> [Policy; 2] {
    let deployed = include_str!("../../../../../deploy/feeder/policy.toml");
    [Policy::default(), toml::from_str(deployed).unwrap()]
}

#[test]
fn each_name_and_former_name_finds_its_limit() {
    let default = Policy::default();
    for (id, limit) in LIMITS {
        assert_eq!(writer_limit(id, &default), Some(limit), "{id}");
    }
    for policy in policies() {
        assert_eq!(policy.max_writers.len(), LIMITS.len());
        for (id, _) in LIMITS {
            assert_eq!(
                writer_limit(id, &policy),
                Some(policy.max_writers[id]),
                "{id}"
            );
        }
        for (former, id) in FORMER {
            assert_eq!(canonical_host(former, &policy), id);
            assert_eq!(canonical_host(&former.to_uppercase(), &policy), id);
            assert_eq!(writer_limit(former, &policy), writer_limit(id, &policy));
            assert!(same_host(former, id, &policy), "{former}");
        }
        assert_eq!(
            writer_limit("dell.example", &policy),
            Some(policy.max_writers["dell-build"])
        );
    }
}

#[test]
fn a_name_in_neither_list_has_no_limit_and_stays_itself() {
    for policy in policies() {
        for name in ["delta", "dell-build-2", "tower-9.example"] {
            assert_eq!(host_id(name, &policy.host_aliases), name);
            assert_eq!(canonical_host(name, &policy), name);
            assert_eq!(writer_limit(name, &policy), None, "{name}");
        }
    }
}

#[test]
fn a_policy_file_keyed_by_former_names_still_limits_the_computer() {
    let policy: Policy = toml::from_str("[max_writers]\ndell = 4\nworkstation = 7\n").unwrap();
    assert_eq!(writer_limit("dell-build", &policy), Some(4));
    assert_eq!(writer_limit("ws-build", &policy), Some(7));
    assert_eq!(writer_limit("coding-vm", &policy), None);
}

#[test]
fn a_registry_alias_of_a_former_id_leads_to_the_current_name() {
    let mut policy = Policy::default();
    policy
        .host_aliases
        .insert("box.example".into(), "workstation".into());
    assert_eq!(canonical_host("box.example", &policy), "ws-build");
}

#[test]
fn the_entry_under_the_name_that_came_in_wins_then_the_current_name_then_the_smallest() {
    let limits = |text: &str| -> Policy { toml::from_str(text).unwrap() };
    let exact = limits("[max_writers]\ndell = 5\n\"dell.example\" = 1\n");
    assert_eq!(writer_limit("dell.example", &exact), Some(1));
    assert_eq!(writer_limit("dell", &exact), Some(5));
    let current = limits("[max_writers]\ncoding = 4\ncoding-vm = 2\n");
    assert_eq!(writer_limit("coding", &current), Some(4));
    assert_eq!(writer_limit("coding-vm", &current), Some(2));
    assert_eq!(writer_limit("coding.example", &current), Some(2));
    let former = limits("[max_writers]\nworkstation = 4\nws = 2\n");
    assert_eq!(writer_limit("ws-build", &former), Some(2));
    assert_eq!(writer_limit("workstation", &former), Some(4));
}

#[test]
fn a_name_the_registry_knows_is_not_read_as_a_former_name() {
    let mut policy = Policy::default();
    for id in ["dell", "dell-build"] {
        policy.host_aliases.insert(id.into(), id.into());
    }
    assert_eq!(canonical_host("dell", &policy), "dell");
    assert_eq!(canonical_host("Dell.example", &policy), "dell");
    assert!(!same_host("dell", "dell-build", &policy));
    assert_eq!(names_of("dell-build", &policy.host_aliases), ["dell-build"]);
    // A limit under that computer's name is not the other one's.
    policy.max_writers = [("dell".to_owned(), 1)].into();
    assert_eq!(writer_limit("dell", &policy), Some(1));
    assert_eq!(writer_limit("dell-build", &policy), None);
}

#[test]
fn a_full_dns_name_finds_the_limit_kept_under_a_former_name() {
    let policy: Policy = toml::from_str("[max_writers]\ndell = 4\n").unwrap();
    assert_eq!(writer_limit("dell-build.example", &policy), Some(4));
}

/// An unknown DNS name cannot use another domain's writer limit.
#[test]
fn a_shared_dns_label_does_not_admit_an_unlisted_domain() {
    let policy: Policy = toml::from_str("[max_writers]\n'box.a.example' = 4\n").unwrap();
    assert_eq!(writer_limit("box.a.example", &policy), Some(4));
    assert_eq!(writer_limit("box.b.example", &policy), None);
}

/// A registry that still lists a former name as the id names the computer by its present name.
#[test]
fn a_listed_id_that_is_a_former_name_resolves_to_the_present_name() {
    for aliases in [vec!["box"], vec!["box", "dell-build"]] {
        for mut policy in policies() {
            let registry = serde_json::json!({"hosts":[{"id":"dell","aliases":aliases}]});
            add_names(&registry, &mut policy.host_aliases).unwrap();
            for name in ["dell", "box", "dell-build"] {
                assert_eq!(canonical_host(name, &policy), "dell-build", "{name}");
                assert_eq!(
                    writer_limit(name, &policy),
                    Some(policy.max_writers["dell-build"]),
                    "{name}"
                );
            }
            assert!(names_of("dell-build", &policy.host_aliases).contains(&"dell".to_owned()));
        }
    }
}
