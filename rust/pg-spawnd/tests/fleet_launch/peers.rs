use super::sandbox::SID;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process;
use std::thread;
use std::time::{Duration, Instant};

fn hold(root: &std::path::Path, phase: &str) {
    let gate = root.join(format!("hold-{phase}"));
    if !gate.exists() {
        return;
    }
    fs::write(root.join(format!("entered-{phase}")), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while gate.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
}

pub fn invoke(name: &str, args: Vec<String>) -> bool {
    if name == "fleet-launch" {
        let error = process::Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .arg("session")
            .args(args)
            .exec();
        panic!("starting Rust destination: {error}");
    }
    if name == "pg-spawnd" && args.first().is_none_or(|arg| arg != "probe") {
        let error = process::Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(args)
            .exec();
        panic!("starting fixture spawner: {error}");
    }
    if !matches!(name, "claude" | "ssh" | "powershell.exe" | "pg-spawnd") {
        return false;
    }
    let root = PathBuf::from(env::var_os("FIXTURE_ROOT").unwrap());
    let read = |file| fs::read_to_string(root.join(file)).unwrap();
    let write = |file, value: Value| fs::write(root.join(file), value.to_string()).unwrap();
    let env_value = |key| env::var(key).ok();
    match name {
        "claude" if args == ["agents", "--json"] || args == ["agents", "--json", "--all"] => {
            hold(&root, "agents");
            print!(
                "{}",
                fs::read_to_string(root.join("agents.json")).unwrap_or_else(|_| "[]".into())
            );
        }
        "claude" if args.first().is_some_and(|arg| arg == "stop") => {
            if root.join("stop.rc").exists() {
                process::exit(1);
            }
            let handle = &args[1];
            fs::write(root.join("stopped"), handle).unwrap();
            let mut rows: Vec<Value> = serde_json::from_str(&read("agents.json")).unwrap();
            rows.retain(|row| row["id"] != *handle && row["sessionId"] != *handle);
            write("agents.json", json!(rows));
        }
        "claude" => {
            assert_eq!(args.first().map(String::as_str), Some("--bg"));
            write(
                "child.json",
                json!({
                    "argv": args, "cwd": env::current_dir().unwrap(),
                    "role": env_value("FLEET_SESSION_NAME"),
                    "window": env_value("CLAUDE_CODE_AUTO_COMPACT_WINDOW"),
                    "forwarded": env_value("FLEET_FORWARDED"),
                    "defer": env_value("FLEET_DEFER_RECORD"),
                    "path": env_value("PATH"),
                    "cargo_target": env_value("CARGO_TARGET_DIR"),
                    "plangraph_cargo_target": env_value("PLANGRAPH_CARGO_TARGET_DIR"),
                }),
            );
            hold(&root, "background");
            print!(
                "{}",
                fs::read_to_string(root.join("child.stdout"))
                    .unwrap_or_else(|_| format!("{SID}\n"))
            );
            if root.join("child.rc").exists() {
                eprintln!("fixture child failure");
                process::exit(read("child.rc").trim().parse().unwrap());
            }
        }
        "powershell.exe" => {
            fs::write(root.join("interop"), "").unwrap();
            print!("{}", read("windows-kb"));
        }
        "pg-spawnd" => {
            let id = args.last().unwrap();
            print_probe(&root, id, None);
        }
        "ssh" => {
            let command = args.last().unwrap();
            if args.iter().any(|arg| arg == "--host-id") {
                let route = args.iter().skip_while(|arg| *arg != "--").nth(1).unwrap();
                print_probe(&root, command, Some(route));
                if root.join("ssh-remove-after-probe").exists() {
                    fs::remove_file(root.join("bin/ssh")).unwrap();
                }
            } else if command.contains("Get-CimInstance") {
                print!("{}", read("windows-kb"));
            } else if command.contains("/proc/meminfo") {
                let host = &args[args.len() - 2];
                print!("{}", read(&format!("memory-{host}")));
                if root.join("ssh-remove-after-probe").exists() {
                    fs::remove_file(root.join("bin/ssh")).unwrap();
                }
            } else {
                assert!(
                    command.starts_with("bash -lc "),
                    "unexpected ssh command: {args:?}"
                );
                assert!(!command.contains('\n'), "ssh command exceeds one line");
                let mut wire = String::new();
                io::stdin().lock().read_to_string(&mut wire).unwrap();
                let payload: Value = serde_json::from_str(&wire).unwrap();
                write(
                    "ssh.json",
                    json!({"argv": args, "payload": payload, "wire": wire}),
                );
                print!("{}", read("ssh.stdout"));
                if root.join("ssh.stderr").exists() {
                    eprint!("{}", read("ssh.stderr"));
                }
                if root.join("ssh.rc").exists() {
                    process::exit(read("ssh.rc").trim().parse().unwrap());
                }
            }
        }
        _ => unreachable!(),
    }
    true
}

/// Serve fixture kernel and volume counters through the same probe protocol as deployment.
fn print_probe(root: &std::path::Path, id: &str, route: Option<&str>) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let free = route.map_or(Some(60 * 1024), |route| {
        fs::read_to_string(root.join(format!("memory-{route}")))
            .ok()?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
            .map(|kb| kb / 1024)
    });
    let Some(free) = free else { process::exit(1) };
    let windows = fs::read_to_string(root.join("windows-kb"))
        .ok()
        .and_then(|raw| {
            if route.is_none() {
                fs::write(root.join("interop"), "").unwrap();
            }
            raw.trim().parse::<u64>().ok().map(|kb| kb / 1024)
        });
    let work_free = fs::read_to_string(root.join(format!("work-free-{id}")))
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(120_u64 << 30);
    println!(
        "{}",
        json!({
            "host_id":id,"ts_ms":now.as_millis(),"os":"linux","cpus":32,"load1":0.0,
            "mem_total_mb":65536,"mem_available_mb":free,"swap_total_mb":0,"swap_free_mb":0,
            "swap_in_pages_per_s":0.0,"psi_mem_avg10":0.0,
        "work_free_bytes":work_free,"cargo_free_bytes":120_u64 << 30,
            "work_drive":"/fixture/work","cargo_drive":"/fixture/cargo",
            "writers_running":0,"writer_places":8,"windows_free_mb":windows,
            "release":{"launch_protocol":1,"run_record_schema":1,"placement_record_schema":1,
                "activation":"active","installed_at":now.as_secs(),"behind_main":0},
        })
    );
}
