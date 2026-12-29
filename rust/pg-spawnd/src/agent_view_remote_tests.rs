use super::*;

#[test]
fn remote_registry_evidence_is_independent_of_agent_rows() {
    let host = |id, aliases: &[&str]| {
        json!({"id":id,"aliases":aliases,"transport":"local","os":"linux",
            "state_dir":"/var/empty","caps":{"max_runs":1,"max_writers":1,
                "max_seats":1,"max_sessions":1,"mem_floor_mb":128},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":128,
            "roles":["implement"],"repos":{}})
    };
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"near",
        "hosts":[host("near", &["route-near", "reported-near"]), host("far", &[])]})
        .to_string(),
    )
    .unwrap();
    let bytes = |readable| {
        json!({"hosts":[{"host":"[redacted]","readable":readable,"agents":[]}],
        FIELD:{"reported-near":[{"file":"hosts.json","host":"reported-near","at":20,
            "values":[{"key":["hosts","reported-near","caps","mem_floor_mb"],"value":1024}]}]}})
        .to_string()
    };
    for readable in [true, false] {
        let answered =
            response_with_registry("route-near", bytes(readable).as_bytes(), Some(&registry));
        assert_eq!(answered["host"], "route-near");
        assert_eq!(answered["readable"], readable);
        assert_eq!(answered[FIELD][0]["host"], "near");
        assert_eq!(answered[FIELD][0]["values"][0]["key"][1], "near");
        for wrong in ["far", "unknown"] {
            let other = response_with_registry(wrong, bytes(readable).as_bytes(), Some(&registry));
            assert_eq!(other["readable"], readable);
            assert!(other.get(FIELD).is_none());
        }
    }
    let unbound = response_with_registry("reported-near", bytes(true).as_bytes(), None);
    assert_eq!(unbound["readable"], true);
    assert!(unbound.get(FIELD).is_none());
}
