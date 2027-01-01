use super::*;
use crate::session::restart::{
    lifecycle::{start_role, ReadyProcess},
    ready::PeerProof,
};
use std::cell::Cell;

struct Guarded {
    fake: Fake,
    pending: std::path::PathBuf,
    refuse_stop: bool,
}

impl Host for Guarded {
    fn roster(&self) -> io::Result<Vec<Value>> {
        self.fake.roster()
    }
    fn live(&self, row: &Value) -> bool {
        self.fake.live(row)
    }
    fn ready_process(&self, row: &Value) -> io::Result<Option<ReadyProcess>> {
        Ok(self.live(row).then(|| ReadyProcess::Verified {
            pid: i64::from(i32::MAX),
            start: "7".into(),
        }))
    }
    fn ready_jobs(&self, row: &Value) -> io::Result<Vec<String>> {
        Ok(self
            .roster()?
            .iter()
            .filter(|entry| entry["sessionId"] == row["sessionId"] && self.live(entry))
            .filter_map(|entry| entry["sessionId"].as_str().map(|id| id[..8].to_owned()))
            .collect())
    }
    fn run(&self, argv: &[String]) -> io::Result<(i32, String)> {
        if argv.get(1).is_some_and(|arg| arg == "stop") && self.refuse_stop {
            return Ok((1, "ambiguous stop".into()));
        }
        let result = self.fake.run(argv)?;
        if let Some(receipt) = argv.last().filter(|arg| arg.contains(".ready-admission-")) {
            let id = result.1.split_whitespace().last().unwrap();
            let mut proof = PeerProof::default();
            proof.may_have_started = true;
            proof.acknowledged = true;
            fs::write(receipt, serde_json::to_vec(&proof).unwrap())?;
            fs::write(
                &self.pending,
                json!({"session_id":id, "job_id": &id[..8], "ready_launched_ms": 1}).to_string(),
            )?;
        }
        Ok(result)
    }
    fn assistant_turn(&self, id: &str) -> bool {
        self.fake.assistant_turn(id)
    }
    fn handoff_check(&self, sid: &str, role: &str) -> Result<(), String> {
        self.fake.handoff_check(sid, role)
    }
    fn alert(&self, line: &str) {
        self.fake.alert(line);
    }
    fn now(&self) -> f64 {
        self.fake.now()
    }
    fn wait(&self, seconds: f64) {
        self.fake.wait(seconds);
    }
}

#[test]
fn ready_retries_a_known_successor_only_after_exit_and_readmission() {
    for (refuse_stop, changed_admission, launches) in
        [(false, false, 2), (true, false, 1), (false, true, 1)]
    {
        let dir = tempfile::tempdir().unwrap();
        setup(dir.path());
        let ctx = ctx(dir.path());
        let pending = ctx.state.join("launch/routing.pending.json");
        let host = Guarded {
            fake: Fake::new(
                vec![row(OLD, "routing-0001", None, 1)],
                vec![NEW1, NEW2],
                vec![NEW1],
            ),
            pending,
            refuse_stop,
        };
        let mut checks = 0;
        let mut admission = |argv: &mut Vec<String>, _: &PeerProof, receipt: &Path| {
            checks += 1;
            if changed_admission && checks == 2 {
                return Err("fresh peer admission refused".into());
            }
            argv.push(receipt.display().to_string());
            Ok((
                vec![OLD.to_owned()],
                tempfile::NamedTempFile::new_in(dir.path()).unwrap(),
            ))
        };
        let result = start_role(
            &host,
            &ctx,
            "routing",
            &json!({"cwd":"/work"}),
            &dir.path().join("work/h.md"),
            Some((&mut admission, &Cell::new(false))),
        );
        assert_eq!(
            host.fake.launches(),
            launches,
            "{:?}",
            result.as_ref().err()
        );
        if launches == 2 {
            assert_eq!(result.unwrap().id, NEW2);
        } else if changed_admission {
            assert_eq!(
                result.err().as_deref(),
                Some("fresh peer admission refused")
            );
        } else {
            assert!(result.err().is_some_and(|why| why.contains("no retry")));
        }
    }
}
