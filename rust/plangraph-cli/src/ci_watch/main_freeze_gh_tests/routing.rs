use super::*;

#[test]
fn a_train_failure_reaches_its_recorded_writer_and_defines_no_fix_lane() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("owners.json"),
        json!({"prs": {"7": "batch35"}, "writers": {"batch35": "writer-1"}, "successors": {"writer-1": "writer-2"}}).to_string(),
    )
    .unwrap();
    let script = pg_worker_core::executable_test_support::write_ready_script(
        dir.path(),
        "deliver.sh",
        "#!/bin/sh\n[ \"$#\" -gt 0 ] || exit 0\necho \"$1\" > \"$2.sent\"\n",
    );
    let env = ENV.lock().unwrap();
    std::env::set_var("CI_WATCH_DELIVER_CMD", &script);
    let mut task = Task {
        key: "plangraph:CI-FIX-1".into(),
        head: "pr-7".into(),
        pr: Some(7),
        run_id: 9,
        job: "rust".into(),
        test: "t::fails".into(),
        excerpt: "log tail".into(),
        priority: 10,
        keeper_defined: false,
        keeper_key: None,
        sha: None,
        sightings: vec![],
    };
    let mut keeper_called = false;
    let handled = route_or_define(dir.path(), &mut task, 100, |_| {
        keeper_called = true;
        Ok(true)
    });
    std::env::remove_var("CI_WATCH_DELIVER_CMD");
    drop(env);
    assert!(handled.unwrap() && !keeper_called, "no unassigned fix lane");
    let records = load_failures(dir.path()).unwrap();
    assert_eq!(
        records[0].delivered_to.as_deref(),
        Some("writer-2"),
        "the successor holds the batch"
    );
    let sent = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().ends_with(".sent"))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(sent.path()).unwrap().trim(),
        "writer-2"
    );
    // An unowned PR stays in the local ledger. Main still takes the keeper path.
    let mut other = task.clone();
    other.pr = Some(8);
    other.head = "pr-8".into();
    assert!(!route_or_define(dir.path(), &mut other, 100, |_| panic!("PR keeper lane")).unwrap());
    other.pr = None;
    assert!(!route_or_define(dir.path(), &mut other, 100, |_| panic!(
        "unresolved PR keeper lane"
    ))
    .unwrap());
    other.head = "main".into();
    assert!(route_or_define(dir.path(), &mut other, 100, |_| Ok(true)).unwrap());
}

#[test]
fn two_blocking_runs_with_the_same_diagnosis_share_one_fix_task_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    let fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| Ok(false),
        close: |_: &str| Ok(true),
    };
    let d = Diagnosis {
        tests: vec!["same::test".into()],
        incomplete: false,
        ..Diagnosis::default()
    };
    let (a, b) = (
        fx.fix_task_key(5, 0, &d).unwrap(),
        fx.fix_task_key(6, 0, &d).unwrap(),
    );
    assert_eq!(a, b);
    assert_eq!(
        fx.fix_task_key(5, 1, &d).unwrap(),
        format!("{a}-e1"),
        "a later red episode of the same run gets a new task key"
    );
    assert_eq!(
        a,
        fx.fix_task_key(5, 0, &d).unwrap(),
        "the key is stable across retries"
    );
}

#[test]
fn two_passes_never_send_the_same_record_twice() {
    use crate::ci_watch::batch_failure::{Deliver, FailureRecord, Owners};
    use std::sync::{Arc, Mutex};
    #[derive(Clone)]
    struct Counting(Arc<Mutex<Vec<String>>>);
    impl Deliver for Counting {
        fn send(&mut self, _: &str, record: &FailureRecord) -> Result<(), String> {
            self.0.lock().unwrap().push(record.id.clone());
            std::thread::sleep(std::time::Duration::from_millis(150));
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let owners = Owners {
        prs: [("7".to_owned(), "b".to_owned())].into(),
        writers: [("b".to_owned(), "w1".to_owned())].into(),
        successors: Default::default(),
    };
    let task = Task {
        key: "k".into(),
        head: "pr-7".into(),
        pr: Some(7),
        run_id: 1,
        job: "j".into(),
        test: "t".into(),
        excerpt: "x".into(),
        priority: 10,
        keeper_defined: false,
        keeper_key: None,
        sha: None,
        sightings: vec![],
    };
    update_failures(dir.path(), |records| {
        Ok(crate::ci_watch::batch_failure::record_failure(
            records, &owners, &task, 0,
        ))
    })
    .unwrap();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let path = dir.path().to_owned();
    let owners = Arc::new(owners);
    let passes: Vec<_> = (0..2)
        .map(|_| {
            let (p, o, s) = (path.clone(), owners.clone(), sent.clone());
            std::thread::spawn(move || deliver_pending(&p, &o, &mut Counting(s), &|| 10).unwrap())
        })
        .collect();
    for t in passes {
        t.join().unwrap();
    }
    assert_eq!(
        sent.lock().unwrap().len(),
        1,
        "the claim keeps the second pass from sending it again"
    );
    let r = &load_failures(dir.path()).unwrap()[0];
    assert!(r.claim.is_none() && r.delivered_to.as_deref() == Some("w1"));
}

#[test]
fn green_then_red_of_the_same_run_creates_a_new_keeper_item() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    let items = Rc::new(RefCell::new(BTreeMap::<String, (bool, String)>::new()));
    let created: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let cancelled: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let items_d = items.clone();
    let created_d = created.clone();
    let items_c = items.clone();
    let cancelled_c = cancelled.clone();
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: move |task: &mut Task| {
            let key = task.keeper_key.clone().unwrap_or_else(|| task.key.clone());
            let marker = format!("[ci-watch-run:{}]", task.run_id);
            let mut store = items_d.borrow_mut();
            if let Some((terminal, desc)) = store.get(&key) {
                if !*terminal || desc.contains(&marker) {
                    task.keeper_key = Some(key);
                    return Ok(true);
                }
            }
            store.insert(key.clone(), (false, marker));
            task.keeper_key = Some(key.clone());
            created_d.borrow_mut().push(key);
            Ok(true)
        },
        close: move |key: &str| {
            if let Some(entry) = items_c.borrow_mut().get_mut(key) {
                entry.0 = true;
            }
            cancelled_c.borrow_mut().push(key.to_owned());
            Ok(true)
        },
    };
    let no_flakes = BTreeMap::new();
    let green = Answer {
        tip: "tip".into(),
        state: State::Green,
        runs: vec![],
        bound_t: 1800,
        at: 200,
    };
    pass(dir.path(), &red(100), &no_flakes, &mut fx, 100).unwrap();
    pass(dir.path(), &green, &no_flakes, &mut fx, 200).unwrap();
    pass(dir.path(), &red(300), &no_flakes, &mut fx, 300).unwrap();
    let base = crate::ci_watch::fix_key::fix_key("o/r", "main", "flaky::test");
    let e1 = format!("{base}-e1");
    assert_eq!(*cancelled.borrow(), vec![base.clone()]);
    assert_eq!(*created.borrow(), vec![base, e1]);
}
