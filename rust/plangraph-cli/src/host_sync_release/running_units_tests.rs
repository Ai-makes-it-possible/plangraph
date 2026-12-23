use super::*;
use std::{cell::RefCell, os::unix::fs::symlink};

/// A user manager whose services and their processes live under a temporary `/proc`.
struct Manager {
    root: tempfile::TempDir,
    units: RefCell<Vec<(&'static str, u32)>>,
}

impl Sys for Manager {
    fn run(&self, argv: &[&str]) -> Result<(bool, String), String> {
        let units = self.units.borrow();
        Ok((
            true,
            match argv[2] {
                "list-units" => units
                    .iter()
                    .map(|(unit, _)| format!("{unit} loaded active running x\n"))
                    .collect(),
                "show" => units
                    .iter()
                    .map(|(unit, pid)| {
                        let transient = if *unit == "run.service" { "yes" } else { "no" };
                        format!("Id={unit}\nMainPID={pid}\nTransient={transient}\n")
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                other => panic!("unexpected systemctl {other}"),
            },
        ))
    }

    fn home(&self) -> PathBuf {
        self.root.path().into()
    }
}

impl Manager {
    /// Give each service a process whose executable link is the named target.
    fn new(units: &[(&'static str, u32, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let bin = bin.canonicalize().unwrap();
        for (_, pid, target) in units {
            let process = root.path().join("proc").join(pid.to_string());
            fs::create_dir_all(&process).unwrap();
            symlink(bin.join(target), process.join("exe")).unwrap();
        }
        Self {
            units: RefCell::new(units.iter().map(|(unit, pid, _)| (*unit, *pid)).collect()),
            root,
        }
    }

    /// Point a process at a new executable, as a restarted service does.
    fn start(&self, unit: &'static str, pid: u32, target: &str) {
        let process = self.root.path().join("proc").join(pid.to_string());
        fs::create_dir_all(&process).unwrap();
        symlink(
            self.root
                .path()
                .join("bin")
                .canonicalize()
                .unwrap()
                .join(target),
            process.join("exe"),
        )
        .unwrap();
        for row in self.units.borrow_mut().iter_mut() {
            if row.0 == unit {
                row.1 = pid;
            }
        }
    }

    fn reconcile(&self, minute: u32, restarter: &mut dyn Restarter) -> Vec<String> {
        let proc = self.root.path().join("proc");
        let bin = self.root.path().join("bin");
        let installed = Installed {
            proc: &proc,
            bin: &bin,
            names: BTreeSet::from(["plangraph", "pg-spawnd"]),
        };
        reconcile(self, &installed, minute, restarter).unwrap()
    }
}

/// Start the replacement process when asked, or leave the old one in place.
struct Restarts<'a> {
    manager: &'a Manager,
    calls: Vec<String>,
    works: bool,
}

impl Restarter for Restarts<'_> {
    fn restart(&mut self, unit: &str) -> Result<(), String> {
        self.calls.push(unit.to_owned());
        if self.works {
            self.manager.start("state.service", 90, "plangraph");
        }
        Ok(())
    }
}

/// Only an idle-safe service on a replaced release program is restarted; the others are named.
#[test]
fn replaced_programs_are_restarted_or_named() {
    let manager = Manager::new(&[
        ("state.service", 10, "plangraph (deleted)"),
        (KEEPER, 11, "plangraph (deleted)"),
        (FEEDER, 12, "plangraph (deleted)"),
        ("spawner.service", 13, "pg-spawnd (deleted)"),
        ("current.service", 14, "plangraph"),
        ("foreign.service", 15, "sccache (deleted)"),
        ("run.service", 16, "plangraph (deleted)"),
    ]);
    let mut restarts = Restarts {
        manager: &manager,
        calls: Vec::new(),
        works: true,
    };
    let named = manager.reconcile(30, &mut restarts);
    assert_eq!(restarts.calls, ["state.service"]);
    assert_eq!(named.len(), 4, "{named:?}");
    let expected = [KEEPER, FEEDER, "spawner.service", "run.service"];
    for (row, unit) in named.iter().zip(expected) {
        assert!(row.starts_with(&format!("NOT LIVE {unit} (")), "{row}");
    }
}

/// Around the full hour nothing restarts, and a restart that changes nothing is reported.
#[test]
fn the_full_hour_and_a_useless_restart_are_reported_not_live() {
    for (minute, calls) in [(58, 0), (0, 0), (5, 0), (6, 1), (57, 1)] {
        let manager = Manager::new(&[("state.service", 10, "plangraph (deleted)")]);
        let mut restarts = Restarts {
            manager: &manager,
            calls: Vec::new(),
            works: false,
        };
        let named = manager.reconcile(minute, &mut restarts);
        assert_eq!(restarts.calls.len(), calls, "minute {minute}");
        assert_eq!(named.len(), 1, "minute {minute}: {named:?}");
    }
}
