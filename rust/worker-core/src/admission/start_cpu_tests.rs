use super::*;
use std::fs;

/// Read-only classes keep their load rule independently of the CPU pressure file.
#[test]
fn class_load_and_pressure_decide_new_starts() {
    let proc = tempfile::tempdir().unwrap();
    fs::create_dir(proc.path().join("pressure")).unwrap();
    let cpu = proc.path().join("pressure/cpu");
    let limits = StartCpuLimits::default();
    let classes = [
        (RunClass::Writer, true),
        (RunClass::ReviewerBuild, true),
        (RunClass::CargoCheck, true),
        (RunClass::CargoTest, true),
        (RunClass::ReleaseBuild, true),
        (RunClass::Reviewer, false),
        (RunClass::Research, false),
    ];
    let cases = [
        (Some("some avg10=99.00 avg60=19.99 total=1\n"), None),
        (
            Some("some avg10=0.00 avg60=20.00 total=1\n"),
            Some("20.00 >= 20.00"),
        ),
        (None, None),
        (
            Some("some avg10=0.00 avg60=bad total=1\n"),
            Some("invalid some avg60"),
        ),
        (
            Some("full avg60=90.00 total=1\n"),
            Some("invalid some avg60"),
        ),
        (Some("some avg60=NaN total=1\n"), Some("invalid some avg60")),
    ];
    for (contents, shortage) in cases {
        match contents {
            Some(contents) => fs::write(&cpu, contents).unwrap(),
            None => fs::remove_file(&cpu).unwrap(),
        }
        for (class, writes_or_builds) in classes {
            for (load, busy) in [
                (limits.load_per_cpu - 0.01, false),
                (limits.load_per_cpu, true),
            ] {
                fs::write(proc.path().join("loadavg"), format!("{load} 0.00 0.00\n")).unwrap();
                let result = limits.check(proc.path(), 1, class);
                let shortage = shortage.filter(|_| writes_or_builds);
                let load_applies = !writes_or_builds || contents.is_none();
                match (shortage, busy && load_applies) {
                    (Some(detail), _) => {
                        let error = result.unwrap_err().to_string();
                        assert!(
                            error.starts_with("cpu_short:") && error.contains(detail),
                            "{error}"
                        );
                    }
                    (None, true) => {
                        assert!(result.unwrap_err().to_string().starts_with("cpu_load:"))
                    }
                    (None, false) => assert!(result.is_ok(), "{class:?} {contents:?}: {result:?}"),
                }
            }
        }
    }

    fs::remove_file(&cpu).unwrap();
    fs::create_dir(&cpu).unwrap();
    fs::write(proc.path().join("loadavg"), "0.00 0.00 0.00\n").unwrap();
    let error = limits
        .check(proc.path(), 1, RunClass::Writer)
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("cpu_short:") && error.contains("pressure/cpu unreadable"),
        "{error}"
    );
    assert!(limits.check(proc.path(), 1, RunClass::Reviewer).is_ok());
}

/// The trusted host profile can override PSI beside its existing load limit.
#[test]
fn profile_resolves_local_start_limits() {
    use crate::host_profile::HostProfile;
    let checkout = tempfile::tempdir().unwrap();
    let path = HostProfile::path_in(checkout.path(), "fixture");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        "host = 'fixture'\ncpu_load_threshold = 1.25\ncpu_pressure_avg60_threshold = 15.5\n",
    )
    .unwrap();
    let limits = HostProfile::placement_cpu_limits(checkout.path(), "fixture");
    assert_eq!(limits.load_per_cpu, 1.25);
    assert_eq!(limits.pressure_avg60, 15.5);
    fs::write(
        path,
        "host = 'fixture'\ncpu_load_threshold = 1.25\ncpu_pressure_avg60_threshold = 101.0\n",
    )
    .unwrap();
    let invalid = HostProfile::placement_cpu_limits(checkout.path(), "fixture");
    assert_eq!(invalid.load_per_cpu, limits.load_per_cpu);
    assert_eq!(
        invalid.pressure_avg60,
        StartCpuLimits::default().pressure_avg60
    );
}
