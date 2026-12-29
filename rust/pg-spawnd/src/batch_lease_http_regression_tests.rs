//! Exercise the native lease client against HTTP failures.
use super::*;

/// An owning fleet record keeps its lease live and normal completion returns it.
#[test]
fn fleet_lease_is_renewed_and_returned_by_the_watcher() {
    let writes = recorded_lease_requests(false, None, |root, runtime, url| {
        let _repo = seed_batch(root);
        run_phase(root, runtime, url, "claim");
        run_phase(root, runtime, url, "fleet-live");
        run_phase(root, runtime, url, "fleet-terminal");
    });
    let bound = json!({"key":ITEM,"epoch":7,"run_id":RUN});
    assert_eq!(
        writes,
        [
            ("claim_batch".into(), json!({"keys":[ITEM],"run_id":RUN})),
            ("heartbeat".into(), bound.clone()),
            ("release".into(), bound)
        ]
    );
}

/// A redirected single or batch write must stop at the first server.
#[test]
fn lease_writes_refuse_redirects() {
    for (status, verb, args) in [
        (307, "release", vec![ITEM]),
        (302, "heartbeat-batch", vec!["--claim", ITEM, "7"]),
    ] {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let location = format!("http://{}/unexpected", target.local_addr().unwrap());
        let writes =
            recorded_lease_requests(false, Some((status, location)), |root, runtime, url| {
                let mut command = Command::new(root.join("bin/plangraph"));
                crate::test_python::copy_command_env(runtime, &mut command);
                command
                    .args(["keeper-policy", "client", "--", verb, "--json"])
                    .args(args)
                    .env("PG_URL", url)
                    .env("PG_CLAIM_RUN_ID", RUN)
                    .env("PG_EPOCH", "7");
                assert!(
                    !capture(&command).unwrap().status.success(),
                    "{verb} accepted {status}"
                );
            });
        assert_eq!(writes[0].0, verb.replace('-', "_"));
        assert_eq!(writes[0].1["run_id"], RUN);
        assert!(
            matches!(target.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "{verb} followed {status}"
        );
    }
}

/// An adopted lease can be released on retry after a transient identity failure.
#[test]
fn single_lease_identity_failure_is_retried() {
    let writes = recorded_lease_requests(true, None, |root, runtime, url| {
        let _repo = seed_batch(root);
        run_phase(root, runtime, url, "retry-identity");
    });
    assert_eq!(
        writes,
        [("release".into(), json!({"key":ITEM,"epoch":7,"run_id":RUN}))]
    );
}
