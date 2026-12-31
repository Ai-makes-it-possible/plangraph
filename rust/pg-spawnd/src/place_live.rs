//! `pg-spawnd place --live --hosts a,b [--local NAME]`: read every candidate computer now and
//! print the live ranking. Nothing is reserved and no state is written.
use pg_worker_core::{
    admission::{
        live::{rank, read_local, LiveProbe},
        Policy,
    },
    host_probe,
};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const USAGE: &str = "usage: pg-spawnd place --live --hosts NAME[,NAME...] [--local NAME]";
const REMOTE_WAIT: Duration = Duration::from_secs(10);

pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let (hosts, local) = parse(args)?;
    let readings = read_all(&hosts, local.as_deref(), read_one);
    let rows = rank(readings, &Policy::default());
    let chosen = rows
        .iter()
        .find(|row| row.refusal.is_none())
        .map(|row| &row.host);
    let line = serde_json::json!({"chosen": chosen, "hosts": rows});
    writeln!(out, "{line}").map_err(|error| error.to_string())
}

fn parse(args: &[String]) -> Result<(Vec<String>, Option<String>), String> {
    let mut args = args.iter();
    let (mut live, mut hosts, mut local) = (false, None, None);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--live" if !live => live = true,
            "--hosts" if hosts.is_none() => hosts = args.next().cloned(),
            "--local" if local.is_none() => local = args.next().cloned(),
            _ => return Err(USAGE.into()),
        }
    }
    let hosts: Vec<String> = hosts
        .filter(|_| live)
        .ok_or(USAGE)?
        .split(',')
        .map(str::to_owned)
        .collect();
    if hosts
        .iter()
        .any(|host| host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace))
    {
        return Err("host names must be non-empty words that do not start with '-'".into());
    }
    Ok((hosts, local))
}

/// Read all hosts at the same time so one slow computer costs one wait, not one per host.
fn read_all(
    hosts: &[String],
    local: Option<&str>,
    read: fn(&str, bool) -> Result<LiveProbe, String>,
) -> Vec<(String, Result<LiveProbe, String>)> {
    let (send, receive) = mpsc::channel();
    for (index, host) in hosts.iter().enumerate() {
        let (send, host, here) = (send.clone(), host.clone(), local == Some(host.as_str()));
        thread::spawn(move || {
            let _ = send.send((index, read(&host, here)));
        });
    }
    drop(send);
    let mut rows: Vec<_> = hosts
        .iter()
        .map(|host| (host.clone(), Err("no answer".to_owned())))
        .collect();
    while let Ok((index, reading)) = receive.recv_timeout(REMOTE_WAIT + Duration::from_secs(2)) {
        rows[index].1 = reading;
    }
    rows
}

fn read_one(host: &str, here: bool) -> Result<LiveProbe, String> {
    if here {
        return host_probe::probe(host)
            .map(read_local)
            .map_err(|error| error.to_string());
    }
    let child = Command::new("ssh")
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .args(["-o", "ServerAliveInterval=2", "-o", "ServerAliveCountMax=2"])
        .args(["--", host, "pg-spawnd", "probe", "--json", "--drives"])
        .args(["--host-id", host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if !child.status.success() {
        return Err(format!("probe exited {}", child.status));
    }
    serde_json::from_slice(&child.stdout).map_err(|error| format!("unreadable probe: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn arguments_need_live_and_safe_host_names() {
        assert_eq!(
            parse(&args(&["--live", "--hosts", "a,b", "--local", "a"])),
            Ok((args(&["a", "b"]), Some("a".into())))
        );
        assert!(parse(&args(&["--hosts", "a"])).is_err());
        assert!(parse(&args(&["--live"])).is_err());
        assert!(parse(&args(&["--live", "--hosts", "a,-oProxyCommand=x"])).is_err());
        assert!(parse(&args(&["--live", "--hosts", "a,,b"])).is_err());
    }

    #[test]
    fn ten_hosts_are_read_in_parallel_and_a_failure_closes_only_its_host() {
        fn slow(host: &str, _: bool) -> Result<LiveProbe, String> {
            thread::sleep(Duration::from_millis(300));
            Err(format!("{host} down"))
        }
        let hosts: Vec<String> = (0..10).map(|n| format!("h{n}")).collect();
        let started = std::time::Instant::now();
        let rows = read_all(&hosts, None, slow);
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "reads ran one after another"
        );
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[3].0, "h3");
        assert_eq!(
            rows[3].1.as_ref().err().map(String::as_str),
            Some("h3 down")
        );
    }
}
