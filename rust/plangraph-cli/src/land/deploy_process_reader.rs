//! Privileged process reader publication for the landed host deployment.
use super::deploy_host::{release_binary_digest, Sys};
use pg_worker_core::disk_hygiene::HygieneInventory;
use std::path::Path;

pub(super) const READER: &str = "/usr/local/libexec/pg-process-cwds";
const STAGING: &str = "/usr/local/libexec/.pg-process-cwds.";
const CAPABILITY: &str = "cap_sys_ptrace=ep";

/// Require the landed release artifact, root ownership, executable mode and the required capability.
pub(super) fn current(sys: &dyn Sys) -> Result<bool, String> {
    let staged = sys.home().join(".local/bin/pg-process-cwds");
    let staged = staged
        .to_str()
        .ok_or("process reader staging path is not UTF-8")?;
    let identical = sys.run(&["cmp", "-s", staged, READER])?.0;
    if !identical {
        return Ok(false);
    }
    ready(sys, READER)
}

/// Assert the artifact pair comes from the verified checkout release and return the reader digest.
pub(super) fn release_digest(
    sys: &dyn Sys,
    repo: &str,
    head: &str,
) -> Result<Option<String>, String> {
    let (ok, output) = sys.run(&["host-sync", "--check-release", repo, head])?;
    let receipt: serde_json::Value = serde_json::from_str(&output).unwrap_or_default();
    let digest = |name: &str| {
        release_binary_digest(&receipt, name, Some(head)).filter(|hash| valid_digest(hash))
    };
    if ok && receipt["status"] == "current" && digest("pg-disk-hygiene").is_some() {
        return Ok(digest("pg-process-cwds").map(str::to_owned));
    }
    Ok(None)
}

/// Require a root-owned artifact with the declared capability and a valid inventory response.
fn ready(sys: &dyn Sys, path: &str) -> Result<bool, String> {
    let (status, mode) = sys.run(&["stat", "-c", "%u:%g:%a", path])?;
    let (capable, capabilities) = sys.run(&["getcap", path])?;
    Ok(status
        && mode.trim() == "0:0:755"
        && capable
        && capabilities.split_whitespace().last() == Some(CAPABILITY)
        && inventory_works(sys, path)?)
}

/// Exercise the deployed protocol using the same validator as disk hygiene.
fn inventory_works(sys: &dyn Sys, path: &str) -> Result<bool, String> {
    let (ok, output) = sys.run(&[path, "--hygiene-references"])?;
    Ok(ok && HygieneInventory::decode(output.as_bytes()).is_ok())
}

/// Verify the capability copy against the digest from the same release as disk hygiene.
pub(super) fn published(sys: &dyn Sys, expected: &str) -> Result<bool, String> {
    Ok(digest(sys, READER).is_ok_and(|actual| actual == expected) && ready(sys, READER)?)
}

/// Publish the exact staged artifact using the host's authorized noninteractive privileged step.
pub(super) fn install(sys: &dyn Sys, expected: &str) -> Result<(), String> {
    if published(sys, expected)? {
        return Ok(());
    }
    let staged = sys.home().join(".local/bin/pg-process-cwds");
    let staged = staged
        .to_str()
        .ok_or("process reader staging path is not UTF-8")?;
    if digest(sys, staged)? != expected {
        return Err("process reader staged artifact differs from the verified release".into());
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
        if !sys.run(&["sudo", "-n", "setcap", CAPABILITY, temp])?.0 {
            return Err("process reader privileged setcap failed".into());
        }
        if !ready(sys, temp)? {
            return Err(
                "process reader staging failed inventory or capability verification".into(),
            );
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
    if !published(sys, expected)? {
        return Err("process reader publication failed release readback".into());
    }
    Ok(())
}

/// Read a fixed-format digest without accepting arbitrary tool output as a file identity.
fn digest(sys: &dyn Sys, path: &str) -> Result<String, String> {
    let (success, output) = sys.run(&["sha256sum", "--", path])?;
    output
        .split_whitespace()
        .next()
        .filter(|value| success && valid_digest(value))
        .map(str::to_owned)
        .ok_or_else(|| "process reader digest unavailable".into())
}

/// A SHA-256 artifact digest, in the lowercase format written by release receipts.
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, path::PathBuf};

    #[derive(Default)]
    struct Host {
        calls: RefCell<Vec<Vec<String>>>,
        installed: RefCell<bool>,
        bad_protocol: bool,
        missing_hygiene_receipt: bool,
        release_schema: u64,
    }

    impl Sys for Host {
        fn run(&self, args: &[&str]) -> Result<(bool, String), String> {
            self.calls
                .borrow_mut()
                .push(args.iter().map(|x| x.to_string()).collect());
            match args {
                ["cmp", "-s", _, READER] => Ok((*self.installed.borrow(), String::new())),
                ["stat", "-c", "%u:%g:%a", _] => Ok((true, "0:0:755".into())),
                ["sha256sum", "--", READER] if !*self.installed.borrow() => {
                    Ok((true, "b".repeat(64)))
                }
                ["sha256sum", "--", path] => Ok((true, format!("{}  {path}", "a".repeat(64)))),
                ["getcap", path] => Ok((true, format!("{path} {CAPABILITY}"))),
                ["host-sync", "--check-release", "/fixture/repo", head] => {
                    let mut output = serde_json::json!({
                        "schema": 1, "status": "current", "head": head,
                        "binaries": {"pg-process-cwds": "a".repeat(64)},
                    });
                    if !self.missing_hygiene_receipt {
                        output["binaries"]["pg-disk-hygiene"] = "c".repeat(64).into();
                    }
                    if self.release_schema == 2 {
                        output["schema"] = 2.into();
                        output["build_head"] =
                            output.as_object_mut().unwrap().remove("head").unwrap();
                        for hash in output["binaries"].as_object_mut().unwrap().values_mut() {
                            *hash = serde_json::json!({"sha256": hash});
                        }
                    }
                    Ok((true, output.to_string()))
                }
                [_, "--hygiene-references"] if self.bad_protocol => Ok((true, "[[],false]".into())),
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

    /// The privileged reader uses the same versioned release records as other binaries.
    #[test]
    fn process_reader_uses_a_schema_two_release_receipt() {
        let host = Host {
            release_schema: 2,
            ..Host::default()
        };
        assert_eq!(
            release_digest(&host, "/fixture/repo", "fixture-head").unwrap(),
            Some("a".repeat(64))
        );
    }

    /// A changed staged artifact is copied, granted capabilities and atomically promoted.
    #[test]
    fn stale_process_reader_is_upgraded_before_deployment_reports_installed() {
        let host = Host::default();
        let digest = release_digest(&host, "/fixture/repo", "fixture-head")
            .unwrap()
            .unwrap();
        assert!(!current(&host).unwrap());
        install(&host, &digest).unwrap();
        assert!(published(&host, &digest).unwrap());
        install(&host, &digest).unwrap();
        let calls = host.calls.borrow();
        let stages: Vec<_> = calls
            .iter()
            .filter(|args| args[0] == "sudo")
            .map(|args| args[2].as_str())
            .collect();
        assert_eq!(stages, ["mktemp", "install", "setcap", "mv"]);
        let probe = calls
            .iter()
            .position(|args| args == &[format!("{STAGING}fixture"), "--hygiene-references".into()])
            .unwrap();
        let publish = calls
            .iter()
            .position(|args| args.get(2).is_some_and(|arg| arg == "mv"))
            .unwrap();
        assert!(probe < publish);
    }

    /// A byte match cannot stand in for verification of the installed inventory protocol.
    #[test]
    fn process_reader_with_legacy_inventory_is_not_current() {
        let host = Host {
            installed: RefCell::new(true),
            bad_protocol: true,
            ..Host::default()
        };
        assert!(!current(&host).unwrap());
    }

    /// Promotion fails before replacement when the inventory probe or release identity is wrong.
    #[test]
    fn invalid_inventory_or_unverified_artifact_cannot_replace_the_reader() {
        let host = Host {
            bad_protocol: true,
            missing_hygiene_receipt: true,
            ..Host::default()
        };
        assert!(release_digest(&host, "/fixture/repo", "fixture-head")
            .unwrap()
            .is_none());
        assert!(install(&host, &"c".repeat(64))
            .unwrap_err()
            .contains("verified release"));
        assert!(install(&host, &"a".repeat(64))
            .unwrap_err()
            .contains("inventory"));
        assert!(!*host.installed.borrow());
        assert!(!host
            .calls
            .borrow()
            .iter()
            .any(|args| args.get(2).is_some_and(|arg| arg == "mv")));
    }
}
