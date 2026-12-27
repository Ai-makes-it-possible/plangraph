use super::*;

const MEM: &str = "MemTotal:       16385000 kB\nMemFree: 100 kB\nMemAvailable:    8192500 kB\nBuffers: 123 kB\nSwapTotal: 2097152 kB\nSwapFree: 1048576 kB\n";

#[test]
fn meminfo_fixture() {
    assert_eq!(
        parse_meminfo(MEM).unwrap(),
        MemInfo {
            mem_total_mb: 16000,
            mem_available_mb: 8000,
            swap_total_mb: 2048,
            swap_free_mb: 1024,
        }
    );
}

#[test]
fn meminfo_requires_available() {
    assert!(parse_meminfo(&MEM.replace("MemAvailable:", "Missing:")).is_err());
}

#[test]
fn meminfo_requires_every_counter() {
    for key in ["MemTotal:", "MemAvailable:", "SwapTotal:", "SwapFree:"] {
        assert!(matches!(parse_meminfo(&MEM.replace(key, "Missing:")),
            Err(HostProbeError::Invalid(missing)) if missing == key));
    }
}

#[test]
fn meminfo_requires_exact_kb_unit() {
    for key in ["MemTotal:", "MemAvailable:", "SwapTotal:", "SwapFree:"] {
        for unit in ["B", "", "KB", "kB extra"] {
            let text = MEM
                .lines()
                .map(|line| {
                    if line.starts_with(key) {
                        format!("{key} 1024 {unit}")
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(parse_meminfo(&text).is_err());
        }
    }
}

#[test]
#[cfg(windows)]
#[ignore = "live capacity smoke test; requires host capacity access"]
fn windows_capacity_shape() {
    let (mem, loads) = capacity().unwrap();
    assert!(mem.mem_total_mb > 0);
    assert!(mem.mem_available_mb <= mem.mem_total_mb);
    assert_eq!(loads, [None; 3]);
}

#[test]
fn meminfo_rejects_garbage() {
    for value in ["garbage", "-1", "18446744073709551616"] {
        assert!(parse_meminfo(&MEM.replace("8192500", value)).is_err());
    }
}

#[test]
fn loadavg_fixture() {
    assert_eq!(
        parse_loadavg("0.12 1.34 2.56 1/234 567\n").unwrap(),
        (0.12, 1.34, 2.56)
    );
}

#[test]
fn loadavg_rejects_garbage() {
    for text in ["garbage", "1 2", "NaN 1 2", "1 inf 2", "-1 0 0"] {
        assert!(parse_loadavg(text).is_err());
    }
}

#[test]
#[cfg(target_os = "linux")]
fn load_is_optional_only_for_the_optional_probe() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("meminfo"), MEM).unwrap();
    for loadavg in [None, Some("garbage")] {
        if let Some(text) = loadavg {
            std::fs::write(dir.path().join("loadavg"), text).unwrap();
        }
        assert!(capacity_at(dir.path(), true).is_err());
        let p = probe_load_optional("h", dir.path()).unwrap();
        assert_eq!((p.mem_available_mb, p.load1), (8000, None));
    }
    std::fs::write(dir.path().join("loadavg"), "1.5 1 1 1/2 3\n").unwrap();
    assert_eq!(
        probe_load_optional("h", dir.path()).unwrap().load1,
        Some(1.5)
    );
    std::fs::remove_file(dir.path().join("meminfo")).unwrap();
    assert!(probe_load_optional("h", dir.path()).is_err());
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "live /proc smoke test; requires an unrestricted Linux host"]
fn live_host_probe() {
    let result = probe("code").unwrap();
    assert!(result.mem_available_mb <= result.mem_total_mb);
    assert!(result.cpus >= 1);
}
