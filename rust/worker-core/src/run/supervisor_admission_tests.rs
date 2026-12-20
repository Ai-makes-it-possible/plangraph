use super::*;
use crate::{hosts::Role, slots::SlotClass};

#[test]
fn acquire_makes_no_table_access_before_reservation() {
    use std::sync::mpsc::{self, RecvTimeoutError};

    let dir = tempfile::tempdir().unwrap();
    let gate = Gate {
        state: Arc::new((
            Mutex::new(State {
                held: 1,
                ..State::default()
            }),
            Condvar::new(),
        )),
        max_runs: 1,
        bind: Some(SlotBind::new(SlotBindCfg {
            slots_dir: dir.path().into(),
            daemon_pid: 31,
            daemon_start_time: 42,
            role: Role::Implement,
            class: SlotClass::Other,
            repo_id: "fixture".into(),
            reservation_mb: 0,
        })),
    };
    gate.enqueued("run-wait", &Map::new()).unwrap();
    std::thread::scope(|scope| {
        let (entered, entering) = mpsc::channel();
        let (result, outcome) = mpsc::channel();
        let gate = &gate;
        let early = crate::slots::with_table(dir.path(), Duration::from_secs(2), |table| {
            assert_eq!(table.queued[0].run_id, "run-wait");
            scope.spawn(move || {
                entered.send(()).unwrap();
                let _ = result.send(gate.acquire("run-wait", &AtomicBool::new(false)));
            });
            entering.recv_timeout(Duration::from_secs(2)).unwrap();
            outcome.recv_timeout(Duration::from_secs(3))
        });
        let (lock, changed) = &*gate.state;
        lock.lock().unwrap().held = 0;
        changed.notify_all();
        assert!(matches!(early.unwrap(), Err(RecvTimeoutError::Timeout)));
        let Ok(Admit::Granted(_permit)) = outcome.recv_timeout(Duration::from_secs(5)) else {
            panic!("waiting run did not receive its reservation");
        };
        crate::slots::with_table(dir.path(), Duration::from_secs(2), |table| {
            assert!(table.queued.is_empty());
            assert_eq!(table.active[0].run_id, "run-wait");
        })
        .unwrap();
    });
}

#[test]
fn a_cancelled_wait_does_not_repeat_the_pending_write() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Gate {
        state: Arc::new((Mutex::new(State::default()), Condvar::new())),
        max_runs: 1,
        bind: Some(SlotBind::new(SlotBindCfg {
            slots_dir: dir.path().into(),
            daemon_pid: 31,
            daemon_start_time: 42,
            role: Role::Implement,
            class: SlotClass::Other,
            repo_id: "fixture".into(),
            reservation_mb: 0,
        })),
    };
    gate.enqueued("run-fixture", &Map::new()).unwrap();
    let table = dir.path().join("slots.json");
    let saved = dir.path().join("slots.saved");
    std::fs::rename(&table, &saved).unwrap();
    std::fs::create_dir(&table).unwrap();
    let outcome = gate.acquire("run-fixture", &AtomicBool::new(true));
    assert!(matches!(outcome, Admit::Cancelled));
    std::fs::remove_dir(&table).unwrap();
    std::fs::rename(saved, table).unwrap();
    gate.enqueued("run-next", &Map::new()).unwrap();
    let queued = crate::slots::with_table(dir.path(), Duration::from_secs(1), |table| {
        table
            .queued
            .iter()
            .map(|ticket| ticket.run_id.clone())
            .collect::<Vec<_>>()
    })
    .unwrap();
    assert_eq!(queued, ["run-next"]);
}

/// Keep a real supervisor handle alive after its real gate permit is released.
#[cfg(unix)]
#[test]
fn supervisor_is_not_idle_until_released_run_handle_finishes() {
    use super::super::group::Confinement;
    use std::sync::mpsc::{self, Receiver, Sender};

    struct Finishing {
        permit: Option<Permit>,
        released: Sender<()>,
        resume: Receiver<()>,
    }

    impl Drop for Finishing {
        fn drop(&mut self) {
            drop(self.permit.take());
            let _ = self.released.send(());
            let _ = self.resume.recv_timeout(Duration::from_secs(10));
        }
    }

    struct PausedAdmission {
        gate: Arc<Gate>,
        finishing: Mutex<Option<Finishing>>,
    }

    impl Admission for PausedAdmission {
        fn acquire(&self, run_id: &str, cancelled: &AtomicBool) -> Admit {
            let Admit::Granted(permit) = self.gate.acquire(run_id, cancelled) else {
                panic!("the fixture run must acquire its permit");
            };
            let mut finishing = self.finishing.lock().unwrap().take().unwrap();
            finishing.permit = Some(permit);
            Admit::Granted(Permit::new(finishing))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cfg = SupervisorCfg::new(Config {
        state_dir: dir.path().into(),
        confinement: Confinement::Plain,
        ..Config::default()
    });
    let mut supervisor = Supervisor::new(cfg).unwrap();
    let (released, release_seen) = mpsc::channel();
    let (resume, resume_seen) = mpsc::channel();
    Arc::get_mut(&mut supervisor.runtime).unwrap().admission = Arc::new(PausedAdmission {
        gate: supervisor.gate.clone(),
        finishing: Mutex::new(Some(Finishing {
            permit: None,
            released,
            resume: resume_seen,
        })),
    });

    let run_id = "run-finishing";
    assert!(supervisor.is_idle());
    supervisor
        .start(RunSpec {
            run_id: run_id.into(),
            job_id: "job-test".into(),
            program: "true".into(),
            args: Vec::new(),
            cwd: dir.path().into(),
            env: Vec::new(),
            stdin: None,
            base: Map::new(),
            events: Vec::new(),
            finish: None,
            allow_shas: Default::default(),
        })
        .unwrap();
    release_seen.recv_timeout(Duration::from_secs(5)).unwrap();
    let counts = supervisor.counts();
    assert_eq!((counts.running, counts.queued), (0, 0));
    assert!(
        supervisor.is_owned(run_id),
        "the finishing handle is still live"
    );
    let idle_during_finish = supervisor.is_idle();
    resume.send(()).unwrap();
    assert!(supervisor.wait_finished(run_id, Duration::from_secs(5)));
    assert!(supervisor.is_idle(), "the handle was reaped");
    assert!(
        !idle_during_finish,
        "a released permit is not an idle supervisor"
    );
}
