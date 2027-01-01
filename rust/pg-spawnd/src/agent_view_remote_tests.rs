use super::*;

/// A valid synthetic registry row with no optional ramps.
fn registry_host_row(id: &str, aliases: &[&str]) -> Value {
    json!({"id":id,"aliases":aliases,"transport":"local","os":"linux",
        "state_dir":"/var/empty","caps":{"max_runs":1,"max_writers":1,
            "max_seats":1,"max_sessions":1,"mem_floor_mb":128},
        "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":128,
        "roles":["implement"],"repos":{}})
}

/// The SSH route binds registry answers even when the agent rows cannot be read.
#[test]
fn remote_registry_evidence_is_independent_of_agent_rows() {
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"near",
        "hosts":[registry_host_row("near", &["route-near", "reported-near"]),
            registry_host_row("far", &[])]})
        .to_string(),
    )
    .unwrap();
    let bytes = |readable| {
        json!({"hosts":[{"host":"[redacted]","readable":readable,"agents":[]}],
        FIELD:{"reported-near":[{"source":"writer_placement_v1","file":"hosts.json","host":"reported-near","at":20,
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

/// A ramp can become eligible after the SSH route binds its answer.
#[test]
fn settings_receipt_remote_keeps_ramps_added_during_collection() {
    let mut host = registry_host_row("near", &["route-near", "reported-near"]);
    let registry = |host: &Value| {
        HostRegistry::from_json_str(&json!({"version":1,"self":"near","hosts":[host]}).to_string())
            .unwrap()
    };
    let before = registry(&host);
    let reply = json!({"hosts":[{"readable":true,"agents":[]}],
        FIELD:{"reported-near":[{"source":"writer_placement_v1","file":"hosts.json","host":"reported-near","at":20,
            "values":[{"key":["hosts","reported-near","warmup","ramp_mb","implement"],"value":512},
                      {"key":["hosts","reported-near","warmup","ramp_mb","review"],"value":640}]}]}});
    let routed = response_with_registry("route-near", reply.to_string().as_bytes(), Some(&before));
    assert_eq!(routed[FIELD][0]["host"], "near");
    let received = Receipt::decode(&routed[FIELD][0], "near", 21).unwrap();
    assert!(received.clone().resolved(&before).is_none());
    host["warmup"]["ramp_mb"]["implement"] = 512.into();
    let resolved = received.resolved(&registry(&host)).unwrap();
    assert_eq!(resolved.values.len(), 1);
    assert_eq!(
        resolved.values[0].key,
        ["hosts", "near", "warmup", "ramp_mb", "implement"]
    );
    assert_eq!(resolved.values[0].value, 512);
}
