//! Promote the capability-bearing reader from the same landed release as hygiene.
use super::{current_readback, git, state_path, Env, InstallHost, Readback, ReleaseReceipt};
use crate::{
    land::{
        deploy_host::{RealSys, Sys},
        deploy_process_reader::{self, InstallError, READER},
    },
    oversight,
};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::Path,
};

const BINARY: &str = "pg-process-cwds";
const HYGIENE: &str = "pg-disk-hygiene";

/// Require a checkout on the landed release line before calling the privileged publisher.
fn require_landed(repo: &Path, head: &str) -> io::Result<()> {
    git(
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            head,
            "refs/remotes/origin/main",
        ],
    )
    .map(drop)
    .map_err(|_| {
        io::Error::other("process reader promotion requires a release landed in origin/main")
    })
}

/// Verify the installed reader's identity, with a live protocol probe for explicit checks.
pub(super) fn current(
    home: &Path,
    receipt: &ReleaseReceipt,
    check_reader: bool,
) -> io::Result<Option<bool>> {
    if RealSys.home() != home || !receipt.binaries.contains_key(BINARY) {
        return Ok(None);
    }
    if !Path::new(READER).try_exists()? {
        return Ok(Some(false));
    }
    let check = if check_reader {
        deploy_process_reader::current
    } else {
        deploy_process_reader::artifact_current
    };
    check(&RealSys).map(Some).map_err(io::Error::other)
}

/// Refresh the privileged copy on each host already enrolled by the operator.
pub(super) fn refresh(
    repo: &Path,
    host: &InstallHost<'_>,
    receipt: &ReleaseReceipt,
    out: &mut impl Write,
) -> io::Result<()> {
    let sys = host.sys;
    if sys.home() != host.home || !sys.process_reader_enrolled()? {
        return Ok(());
    }
    let Some(artifact) = receipt.binaries.get(BINARY) else {
        return Ok(());
    };
    if !receipt.binaries.contains_key(HYGIENE) {
        return Err(io::Error::other("release receipt is missing disk hygiene"));
    }
    let head = receipt.activated_head();
    if require_landed(repo, head).is_err() {
        return writeln!(
            out,
            "RELEASE STAGED process reader head={head} awaiting landing"
        );
    }
    let staged = match deploy_process_reader::install_from_release(sys, &artifact.sha256) {
        Ok(()) => {
            writeln!(out, "RELEASE VERIFIED process reader head={head}")?;
            None
        }
        Err(InstallError::PrivilegedStaging(error)) => {
            writeln!(
                out,
                "RELEASE STAGED process reader head={head} awaiting owner promotion"
            )?;
            Some(pg_worker_core::redact::redact(&error))
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    if let Err(error) = oversight::process_reader_observation(
        host.home,
        host.name,
        staged.as_deref().map(|error| (head, error)),
    ) {
        eprintln!("FAIL host-sync inbox: {error}");
    }
    Ok(())
}

/// Verify the release under its shared lock before initial or operator-assisted promotion.
pub(super) fn promote(repo: &Path, home: &Path) -> io::Result<()> {
    let lock = fs::File::open(state_path(home).join("release-install.lock"))?;
    lock.try_lock_shared().map_err(io::Error::other)?;
    let receipt = current_readback(repo, home, false, Readback::Promotion)?;
    let head = receipt["head"]
        .as_str()
        .ok_or_else(|| io::Error::other("release head missing"))?;
    let hashes = &receipt["binaries"];
    let digest = hashes[BINARY]
        .as_str()
        .filter(|_| hashes[HYGIENE].is_string())
        .ok_or_else(|| {
            io::Error::other("release receipt must include the process reader and disk hygiene")
        })?;
    require_landed(repo, head)?;
    deploy_process_reader::install_from_release(&RealSys, digest).map_err(io::Error::other)?;
    println!("RELEASE VERIFIED process reader head={head}");
    Ok(())
}

/// Promote the currently staged release on a host with an authorized privileged command path.
pub(in crate::host_sync) fn run(args: &[OsString]) -> i32 {
    let [repo] = args else {
        eprintln!("usage: host-sync --promote-process-reader REPO");
        return 2;
    };
    let Env {
        home, host_name, ..
    } = Env::from_process();
    match home
        .as_deref()
        .ok_or_else(|| io::Error::other("HOME is not set"))
        .and_then(|home| {
            promote(Path::new(repo), home)?;
            if let Err(error) = oversight::process_reader_observation(
                home,
                host_name.as_deref().unwrap_or("local"),
                None,
            ) {
                eprintln!("FAIL host-sync inbox: {error}");
            }
            Ok(())
        }) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("FAIL release process reader promotion: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy_manifest::stamp::ArtifactRecord;
    use deploy_process_reader::tests::Host;
    use pg_worker_core::executable_test_support::write_executable;

    /// Create a committed release with its head on the landed line.
    fn landed_repo() -> (tempfile::TempDir, String) {
        let repo = tempfile::tempdir().unwrap();
        let path = repo.path();
        git(path, &["init", "-q"]).unwrap();
        fs::create_dir(path.join("rust")).unwrap();
        fs::create_dir(path.join("deploy")).unwrap();
        fs::write(path.join("rust/source"), "release").unwrap();
        fs::write(path.join("deploy/manifest.toml"), "# fixture").unwrap();
        git(path, &["add", "rust", "deploy"]).unwrap();
        git(
            path,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "landed release",
            ],
        )
        .unwrap();
        let head = git(path, &["rev-parse", "HEAD"]).unwrap();
        git(path, &["update-ref", "refs/remotes/origin/main", &head]).unwrap();
        (repo, head)
    }

    /// Keep exactly one promotion alert open while the reader awaits the owner.
    #[test]
    fn process_reader_refusal_stages_release_with_one_alert() {
        let (repo, head) = landed_repo();
        let receipt = ReleaseReceipt {
            schema: 2,
            units: Default::default(),
            build_head: head.clone(),
            activated_head: Some(head.clone()),
            rust_tree: String::new(),
            keeper_state: None,
            binaries: [BINARY, HYGIENE]
                .into_iter()
                .map(|name| {
                    (
                        name.into(),
                        ArtifactRecord {
                            sha256: "a".repeat(64),
                            release_stamp: String::new(),
                        },
                    )
                })
                .collect(),
        };
        let home = tempfile::tempdir().unwrap();
        let sys = Host::for_release(home.path(), Some("mktemp"), None);
        let host = InstallHost {
            home: home.path(),
            name: "fixture",
            sys: &sys,
        };
        let mut out = Vec::new();
        refresh(repo.path(), &host, &receipt, &mut out).unwrap();
        assert!(!*sys.installed.borrow());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("RELEASE STAGED process reader head={head} awaiting owner promotion\n")
        );
        refresh(repo.path(), &host, &receipt, &mut io::sink()).unwrap();
        oversight::release_recovered(host.home, host.name, false).unwrap();
        let inbox = host
            .home
            .join(".local/state/plangraph/oversight/inbox/attended-impl/open");
        let paths: Vec<_> = fs::read_dir(&inbox)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(paths.len(), 1);
        let finding: serde_json::Value =
            serde_json::from_slice(&fs::read(paths[0].path()).unwrap()).unwrap();
        assert_eq!(finding["evidence"]["sha"], head);
        assert_eq!(finding["count"], 2);
        oversight::release_recovered(host.home, host.name, true).unwrap();
        assert_eq!(fs::read_dir(inbox).unwrap().count(), 0);
    }

    /// Activate the receipted user release whether or not the enrolled reader can be refreshed.
    #[test]
    fn process_reader_privileged_staging_does_not_block_release_publication() {
        use super::super::{
            binary_dir, publication::publish_release, verify_installed, ReleaseStamp,
        };

        let (repo, head) = landed_repo();
        let release = ReleaseStamp::from_repo(repo.path()).unwrap();
        let artifacts = tempfile::tempdir().unwrap();
        let names = [BINARY.to_owned(), HYGIENE.to_owned()];
        for name in &names {
            write_executable(artifacts.path().join(name), "#!/bin/sh\nexit 0\n");
        }
        let staged_digest =
            crate::deploy_manifest::stamp::sha256_file(&artifacts.path().join(BINARY)).unwrap();
        for refused in [Some("mktemp"), Some("install"), Some("setcap"), None] {
            let home = tempfile::tempdir().unwrap();
            let sys = Host::for_release(home.path(), refused, Some(staged_digest.clone()));
            let host = InstallHost {
                home: home.path(),
                name: "fixture",
                sys: &sys,
            };
            let stamp = home.path().join("release-built-tree");
            publish_release(
                repo.path(),
                &host,
                &stamp,
                &release,
                artifacts.path(),
                &names,
                (
                    None,
                    None,
                    super::super::unit_plan::prepare(repo.path(), &release, home.path(), &[], &sys)
                        .unwrap(),
                ),
            )
            .unwrap();
            let receipt = ReleaseReceipt::load(&stamp, &release).unwrap();
            assert_eq!(receipt.activated_head(), head);
            verify_installed(&binary_dir(home.path()), &receipt).unwrap();
            assert_eq!(*sys.installed.borrow(), refused.is_none());
            assert_eq!(
                deploy_process_reader::current(&sys).unwrap(),
                refused.is_none()
            );
        }
    }
}
