//! Privileged process reader publication for the landed host deployment.
use super::deploy_host::{release_binary_digest, Sys};
use pg_worker_core::disk_hygiene::HygieneInventory;
use std::path::Path;

pub(crate) const READER: &str = "/usr/local/libexec/pg-process-cwds";
const STAGING: &str = "/usr/local/libexec/.pg-process-cwds.";
const CAPABILITY: &str = "cap_sys_ptrace=ep";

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
    metadata_current(sys, READER)
}

/// Assert the artifact pair comes from the verified checkout release and return the reader digest.
pub(super) fn release_digest(
    sys: &dyn Sys,
    repo: &str,
    head: &str,
) -> Result<Option<String>, String> {
    let (ok, output) = sys.run(&["host-sync", "--check-release", repo, head])?;
    let receipt: serde_json::Value = serde_json::from_str(&output).unwrap_or_default();
    if !ok || receipt["status"] != "current" {
        return Ok(None);
    }
    // Older readbacks only attest the build. Newer releases may activate an unchanged build.
    let expected_build = match receipt.get("activated_head") {
        None => Some(head),
        Some(activation) if activation.as_str() == Some(head) => None,
        Some(_) => return Ok(None),
    };
    let digest = |name: &str| {
        release_binary_digest(&receipt, name, expected_build).filter(|hash| valid_digest(hash))
    };
    if digest("pg-disk-hygiene").is_some() {
        return Ok(digest("pg-process-cwds").map(str::to_owned));
    }
    Ok(None)
}

/// Require a root-owned artifact with the declared capability and executable mode.
fn metadata_current(sys: &dyn Sys, path: &str) -> Result<bool, String> {
    let (status, mode) = sys.run(&["stat", "-c", "%u:%g:%a", path])?;
    let (capable, capabilities) = sys.run(&["getcap", path])?;
    Ok(status
        && mode.trim() == "0:0:755"
        && capable
        && capabilities.split_whitespace().last() == Some(CAPABILITY))
}

/// Verify the capability copy against the digest from the same release as disk hygiene.
pub(super) fn published(sys: &dyn Sys, expected: &str) -> Result<bool, String> {
    Ok(digest(sys, READER).is_ok_and(|actual| actual == expected)
        && metadata_current(sys, READER)?
        && probe(sys, READER))
}

/// Verify the installed artifact and its live inventory protocol.
pub(crate) fn current(sys: &dyn Sys) -> Result<bool, String> {
    Ok(artifact_current(sys)? && probe(sys, READER))
}

/// Verify the inventory protocol of a capability-bearing reader.
fn probe(sys: &dyn Sys, path: &str) -> bool {
    sys.run(&[path, "--hygiene-references"])
        .is_ok_and(|(success, rows)| success && HygieneInventory::decode(rows.as_bytes()).is_ok())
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
        if !sys.run(&["sudo", "-n", "setcap", CAPABILITY, temp])?.0 {
            return Err("process reader privileged setcap failed".into());
        }
        if !metadata_current(sys, temp)? {
            return Err(
                "process reader staged owner, mode or capability verification failed".into(),
            );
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
        activated_head: Option<&'static str>,
        bad_protocol: bool,
        build_head: Option<&'static str>,
        missing_hygiene_receipt: bool,
        release_schema: u64,
        old_protocol: bool,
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
                    if let Some(build_head) = self.build_head {
                        output["build_head"] = build_head.into();
                    }
                    if let Some(activated_head) = self.activated_head {
                        output["activated_head"] = activated_head.into();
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

    /// An activated checkout can reuse artifacts built from the same Rust tree.
    #[test]
    fn process_reader_accepts_activated_release_with_earlier_build_head() {
        let host = Host {
            activated_head: Some("activated-head"),
            build_head: Some("earlier-build"),
            ..Host::default()
        };
        assert_eq!(
            release_digest(&host, "/fixture/repo", "activated-head").unwrap(),
            Some("a".repeat(64))
        );
    }

    /// A checkout advance alone does not attest a new deployed release.
    #[test]
    fn process_reader_rejects_a_receipt_activated_at_a_different_head() {
        let host = Host {
            activated_head: Some("earlier-head"),
            ..Host::default()
        };
        assert!(release_digest(&host, "/fixture/repo", "checkout-head")
            .unwrap()
            .is_none());
    }

    /// A changed staged artifact is copied, granted capabilities and atomically promoted.
    #[test]
    fn stale_process_reader_is_upgraded_before_deployment_reports_installed() {
        let host = Host::default();
        let digest = release_digest(&host, "/fixture/repo", "fixture-head")
            .unwrap()
            .unwrap();
        assert!(!current(&host).unwrap());
        install_from_release(&host, &digest).unwrap();
        assert!(published(&host, &digest).unwrap());
        assert!(current(&host).unwrap());
        install_from_release(&host, &digest).unwrap();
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
        assert!(install_from_release(&host, &"c".repeat(64))
            .unwrap_err()
            .contains("release receipt"));
        assert!(install_from_release(&host, &"a".repeat(64))
            .unwrap_err()
            .contains("inventory"));
        assert!(!*host.installed.borrow());
        assert!(!host
            .calls
            .borrow()
            .iter()
            .any(|args| args.get(2).is_some_and(|arg| arg == "mv")));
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
