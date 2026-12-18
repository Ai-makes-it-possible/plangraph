//! Privileged process reader publication for the landed host deployment.
use super::deploy_host::Sys;
use std::path::Path;

pub(crate) const READER: &str = "/usr/local/libexec/pg-process-cwds";
const STAGING: &str = "/usr/local/libexec/.pg-process-cwds.";

/// Require the landed release artifact, root ownership, executable mode and the required capability.
pub(crate) fn artifact_current(sys: &dyn Sys) -> Result<bool, String> {
    let staged = sys.home().join(".local/bin/pg-process-cwds");
    let staged = staged
        .to_str()
        .ok_or("process reader staging path is not UTF-8")?;
    let identical = sys.run(&["cmp", "-s", staged, READER])?.0;
    if !identical {
        return Ok(false);
    }
    let (status, mode) = sys.run(&["stat", "-c", "%u:%g:%a", READER])?;
    let (capable, capabilities) = sys.run(&["getcap", READER])?;
    Ok(status
        && mode.trim() == "0:0:755"
        && capable
        && capabilities.split_whitespace().last() == Some("cap_sys_ptrace=ep"))
}

/// Verify the installed artifact and its live inventory protocol.
pub(crate) fn current(sys: &dyn Sys) -> Result<bool, String> {
    Ok(artifact_current(sys)? && probe(sys, READER))
}

/// Verify the inventory protocol of a capability-bearing reader.
fn probe(sys: &dyn Sys, path: &str) -> bool {
    sys.run(&[path, "--hygiene-references"])
        .is_ok_and(|(success, rows)| {
            success
                && pg_worker_core::disk_hygiene::HygieneInventory::decode(rows.as_bytes()).is_ok()
        })
}

/// Promote only the reader whose content matches the verified release receipt.
pub(crate) fn install_from_release(sys: &dyn Sys, expected: &str) -> Result<(), String> {
    let staged = sys.home().join(".local/bin/pg-process-cwds");
    let staged = staged
        .to_str()
        .ok_or("process reader staging path is not UTF-8")?;
    if digest(sys, staged)? != expected {
        return Err("process reader staging differs from the release receipt".into());
    }
    if current(sys)? && digest(sys, READER)? == expected {
        return Ok(());
    }
    let (created, temp) = sys.run(&["sudo", "-n", "mktemp", &format!("{STAGING}XXXXXXXX")])?;
    let temp = temp.trim();
    if !created
        || !temp.strip_prefix(STAGING).is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        || Path::new(temp).parent() != Path::new(READER).parent()
    {
        return Err("process reader privileged staging failed".into());
    }
    let publish = || {
        let install = [
            "sudo", "-n", "install", "-o", "root", "-g", "root", "-m", "0755", "--", staged, temp,
        ];
        if !sys.run(&install)?.0 {
            return Err("process reader privileged install failed".into());
        }
        if digest(sys, temp)? != expected {
            return Err("process reader staged artifact changed during copy".into());
        }
        if !sys
            .run(&["sudo", "-n", "setcap", "cap_sys_ptrace=ep", temp])?
            .0
        {
            return Err("process reader privileged setcap failed".into());
        }
        if !probe(sys, temp) {
            return Err("process reader staged inventory protocol failed".into());
        }
        if !sys.run(&["sudo", "-n", "mv", "-fT", temp, READER])?.0 {
            return Err("process reader privileged mv failed".into());
        }
        Ok(())
    };
    if let Err(error) = publish() {
        let _ = sys.run(&["sudo", "-n", "rm", "-f", "--", temp]);
        return Err(error);
    }
    if !current(sys)? || digest(sys, READER)? != expected {
        return Err("process reader release readback failed identity, capability or inventory protocol verification".into());
    }
    Ok(())
}

/// Read a fixed-format digest without accepting arbitrary tool output as a file identity.
fn digest(sys: &dyn Sys, path: &str) -> Result<String, String> {
    let (success, output) = sys.run(&["sha256sum", "--", path])?;
    output
        .split_whitespace()
        .next()
        .filter(|value| {
            success && value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .map(str::to_owned)
        .ok_or_else(|| "process reader digest unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, path::PathBuf};

    #[derive(Default)]
    struct Host {
        calls: RefCell<Vec<Vec<String>>>,
        installed: RefCell<bool>,
        old_protocol: bool,
    }

    impl Sys for Host {
        fn run(&self, args: &[&str]) -> Result<(bool, String), String> {
            self.calls
                .borrow_mut()
                .push(args.iter().map(|x| x.to_string()).collect());
            match args {
                ["cmp", "-s", _, READER] => Ok((*self.installed.borrow(), String::new())),
                ["stat", "-c", "%u:%g:%a", READER] => Ok((true, "0:0:755".into())),
                ["sha256sum", "--", path] => Ok((true, format!("{}  {path}", "a".repeat(64)))),
                ["getcap", READER] => Ok((true, format!("{READER} cap_sys_ptrace=ep"))),
                [_, "--hygiene-references"] if self.old_protocol => Ok((false, String::new())),
                [_, "--hygiene-references"] => Ok((
                    true,
                    r#"{"version":1,"cwds":[],"open_paths":[],"cargo_targets":[]}"#.into(),
                )),
                ["sudo", "-n", "mktemp", _] => Ok((true, format!("{STAGING}fixture"))),
                ["sudo", "-n", "mv", "-fT", _, READER] => {
                    *self.installed.borrow_mut() = true;
                    Ok((true, String::new()))
                }
                ["sudo", "-n", "install" | "setcap" | "rm", ..] => Ok((true, String::new())),
                _ => panic!("unexpected host step {args:?}"),
            }
        }

        fn home(&self) -> PathBuf {
            PathBuf::from("/fixture")
        }
    }

    /// A changed staged artifact is copied, granted capabilities and atomically promoted.
    #[test]
    fn stale_process_reader_is_upgraded_before_deployment_reports_installed() {
        let host = Host::default();
        assert!(!current(&host).unwrap());
        install_from_release(&host, &"a".repeat(64)).unwrap();
        assert!(current(&host).unwrap());
        install_from_release(&host, &"a".repeat(64)).unwrap();
        let calls = host.calls.borrow();
        let stages: Vec<_> = calls
            .iter()
            .filter(|args| args[0] == "sudo")
            .map(|args| args[2].as_str())
            .collect();
        assert_eq!(stages, ["mktemp", "install", "setcap", "mv"]);
    }

    /// Metadata and a matching digest alone cannot verify an unusable inventory interface.
    #[test]
    fn release_readback_rejects_process_reader_without_inventory_protocol() {
        let host = Host {
            installed: RefCell::new(true),
            old_protocol: true,
            ..Host::default()
        };
        assert!(artifact_current(&host).unwrap());
        assert!(host
            .calls
            .borrow()
            .iter()
            .flatten()
            .all(|arg| arg != "--hygiene-references"));
        assert!(!current(&host).unwrap());
        assert_eq!(
            install_from_release(&host, &"a".repeat(64)).unwrap_err(),
            "process reader staged inventory protocol failed"
        );
        assert!(host
            .calls
            .borrow()
            .iter()
            .all(|args| args.get(2).is_none_or(|arg| arg != "mv")));
    }

    /// A mismatched staged artifact must fail before issuing a privileged command.
    #[test]
    fn process_reader_promotion_refuses_unreceipted_artifact() {
        let host = Host::default();
        assert_eq!(
            install_from_release(&host, &"b".repeat(64)).unwrap_err(),
            "process reader staging differs from the release receipt"
        );
        assert!(host.calls.borrow().iter().all(|args| args[0] != "sudo"));
    }
}
