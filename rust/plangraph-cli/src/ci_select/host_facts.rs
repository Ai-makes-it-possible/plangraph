//! Host load, Cargo deadlines and streamed test observations.
use super::facts::list;
use regex::Regex;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

static RUNNING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*Running (\S+(?: \S+)?) \(").unwrap());
static HANGS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^ *TIMEOUT +\[ *[\d.]+s\] +(?:\( *\d+/ *\d+\) +)?(\S+) +(\S+) *$").unwrap()
});

/// Read one-minute load and available CPUs, using zero load where unavailable.
pub(super) fn load() -> (f64, usize) {
    #[cfg(unix)]
    {
        let mut load = 0.0;
        // getloadavg writes at most one value to the valid buffer; sysconf reads the host CPU count.
        let online = unsafe {
            libc::getloadavg(&mut load, 1);
            libc::sysconf(libc::_SC_NPROCESSORS_ONLN)
        };
        let cores = usize::try_from(online)
            .ok()
            .filter(|count| *count != 0)
            .unwrap_or(2);
        (load, cores)
    }
    #[cfg(not(unix))]
    {
        (
            0.0,
            std::thread::available_parallelism().map_or(2, usize::from),
        )
    }
}

/// Inventory crate manifests for the test-binary deadline without visiting build output.
fn manifests(root: &Path, owners: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if let Ok(kind) = entry.file_type() {
            if kind.is_dir() && entry.file_name() != "target" {
                manifests(&entry.path(), owners);
            } else if kind.is_file() && entry.file_name() == "Cargo.toml" {
                owners.push(entry.path());
            }
        }
    }
}

/// Estimate test binaries in each selected package before the Cargo run.
pub(super) fn binaries(commands: &Value, root: &Path) -> usize {
    let rust = if root.file_name().is_some_and(|part| part == "rust") {
        root.to_owned()
    } else {
        root.join("rust")
    };
    let mut paths = Vec::new();
    manifests(&rust, &mut paths);
    let owners: Vec<_> = paths
        .into_iter()
        .filter_map(|file| {
            let manifest: toml::Value = fs::read_to_string(&file).ok()?.parse().ok()?;
            let name = manifest.get("package")?.get("name")?.as_str()?.to_owned();
            Some((name, file))
        })
        .collect();
    let count = |manifest: &Path| -> usize {
        1 + fs::read_dir(manifest.parent().unwrap_or(root).join("tests"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|file| file.path().extension().is_some_and(|ext| ext == "rs"))
            .count()
    };
    list(commands)
        .iter()
        .map(|command| {
            let args = list(command);
            if !args.starts_with(&[json!("cargo"), json!("test")])
                && !args.starts_with(&[json!("cargo"), json!("nextest"), json!("run")])
            {
                return 0;
            }
            let selected: Vec<_> = args
                .windows(2)
                .filter(|pair| matches!(pair[0].as_str(), Some("-p" | "--manifest-path")))
                .collect();
            if selected.is_empty() {
                return owners.iter().map(|(_, file)| count(file)).sum();
            }
            selected
                .into_iter()
                .filter_map(|pair| {
                    let name = pair[1].as_str()?;
                    if pair[0] == "-p" {
                        owners
                            .iter()
                            .find(|(package, _)| package == name)
                            .map(|(_, file)| count(file))
                    } else {
                        let manifest = Path::new(name).canonicalize().ok()?;
                        owners
                            .iter()
                            .find(|(_, file)| file.canonicalize().ok().as_ref() == Some(&manifest))
                            .map(|(_, file)| count(file))
                    }
                })
                .sum()
        })
        .sum()
}

/// Return the machine-readable busy condition for loaded hosts.
pub(super) fn busy(load: f64, cores: f64) -> Value {
    if cores <= 0.0 || load / cores < crate::fast_check_dispatch::MAX_LOAD_PER_CPU {
        Value::Null
    } else {
        json!({"reason": crate::fast_check_dispatch::HOST_BUSY, "load_per_cpu": (100.0 * load / cores).round_ties_even() / 100.0, "cpus": cores as u64})
    }
}

/// Compute the load-adjusted bound for a selected binary count.
pub(super) fn rust_bound(binaries: f64, load: f64, cores: f64, floor: f64, ceiling: f64) -> f64 {
    let factor = 1.0 + load.max(0.0).min(cores) / cores.max(1.0);
    (floor.max(binaries * 15.0) * factor).min(ceiling)
}

/// Name the most recent Cargo test binary announced in the stream.
pub(super) fn running(input: &Value) -> Option<String> {
    RUNNING
        .captures_iter(input.as_str().unwrap_or_default())
        .last()
        .map(|hit| hit[1].to_owned())
}

/// List timed-out nextest test IDs in the order first seen.
pub(super) fn hangs(input: &Value) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    HANGS
        .captures_iter(input.as_str().unwrap_or_default())
        .map(|hit| (hit[1].to_owned(), hit[2].to_owned()))
        .filter(|pair| seen.insert(pair.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserve the busy threshold, bounded Cargo deadline and output parsers.
    #[test]
    fn ci_select_host_deadlines_and_observations() {
        for (load, cores, expected) in [
            (5.59, 8.0, false),
            (5.6, 8.0, true),
            (9.0, 8.0, true),
            (0.0, 8.0, false),
            (3.0, 0.0, false),
        ] {
            assert_eq!(!busy(load, cores).is_null(), expected, "{load}/{cores}");
        }
        assert_eq!(rust_bound(40.0, 0.0, 32.0, 600.0, 3600.0), 600.0);
        assert_eq!(rust_bound(40.0, 27.0, 0.0, 600.0, 3600.0), 600.0);
        assert!(rust_bound(40.0, 27.0, 32.0, 600.0, 3600.0) > 655.0);
        assert_eq!(rust_bound(400.0, 50.0, 32.0, 600.0, 3600.0), 3600.0);
        assert_eq!(
            running(&json!(
                "     Running tests/a.rs (a)\n     Running tests/b.rs (b)"
            ))
            .as_deref(),
            Some("tests/b.rs")
        );
        assert_eq!(running(&Value::Null), None);
        assert_eq!(hangs(&json!(" TIMEOUT [ 30.000s] ( 1/ 2) package::target tests::stalls\n TIMEOUT [30.000s] package::target tests::stalls")), [
            ("package::target".into(), "tests::stalls".into())
        ]);
    }
}
