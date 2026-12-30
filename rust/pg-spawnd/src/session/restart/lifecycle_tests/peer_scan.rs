use super::*;

#[test]
fn ready_rechecks_a_lease_renewed_during_the_peer_scan() {
    assert_ready_refuses_when_a_peer_changes_during_the_scan(true);
}

#[test]
fn ready_rechecks_a_peer_that_resumes_during_the_scan() {
    assert_ready_refuses_when_a_peer_changes_during_the_scan(false);
}

fn assert_ready_refuses_when_a_peer_changes_during_the_scan(renew: bool) {
    use crate::session::restart::ready::{Check, Guard};
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let projects = dir.path().join("projects/work");
    fs::create_dir_all(&projects).unwrap();
    for id in [NEW1, NEW2] {
        let file = fs::File::create(projects.join(format!("{id}.jsonl"))).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
    }
    let rows = vec![
        row(OLD, "routing-0003", None, 3),
        row(NEW1, "routing-0001", None, 1),
        row(NEW2, "routing-0002", None, 2),
    ];
    let mut host = Fake::new(rows.clone(), vec![], vec![]);
    if renew {
        host.renew_during_live = Some((NEW2, dir.path().join(format!("{NEW1}.attended.json"))));
    } else {
        host.resume_during_live = Some((NEW2, projects.join(format!("{NEW1}.jsonl"))));
    }
    let check = Check {
        host: &host,
        state: &ctx.state,
        config: dir.path(),
        attendance: dir.path(),
        local: "box",
        role: "routing",
    };
    let result = Guard::new(OLD, 10.0, 11.0).unwrap().check(&check, &rows);
    assert!(result.err().is_some_and(|why| why.contains(NEW1)));
}
