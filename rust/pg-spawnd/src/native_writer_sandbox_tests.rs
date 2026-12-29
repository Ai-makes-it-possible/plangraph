use super::*;

/// Refuse public files in either a caller-owned root or a writable temporary root.
#[cfg(unix)]
#[test]
fn ssh_transport_rejects_writable_public_sources() {
    let state = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let public = tempfile::NamedTempFile::new_in(state.path()).unwrap();
    let alias_root = tempfile::tempdir().unwrap();
    let alias = alias_root.path().join("state");
    std::os::unix::fs::symlink(state.path(), &alias).unwrap();
    assert!(ssh_transport(Some(public.path()), [state.path()]).is_err());
    assert!(ssh_transport(Some(public.path()), [alias.as_path()]).is_err());
    for root in [std::env::temp_dir(), PathBuf::from("/tmp")] {
        let public = tempfile::NamedTempFile::new_in(root).unwrap();
        assert!(ssh_transport(Some(public.path()), std::iter::empty()).is_err());
    }
}

/// Refuse links to other files and keep only the original public trust fields.
#[cfg(unix)]
#[test]
fn account_host_keys_keep_markers_and_refuse_links() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let home = tempfile::tempdir().unwrap();
    let account = home.path().join(".ssh");
    std::fs::create_dir(&account).unwrap();
    let known = account.join("known_hosts2");
    let mut key = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
    key.extend([1; 32]);
    let record = format!(
        "@revoked fixture.invalid ssh-ed25519 {}",
        STANDARD.encode(key)
    );
    std::fs::write(&known, format!("# ignored\n{record} ignored comment\n")).unwrap();
    let copy = account_host_keys(home.path(), home.path())
        .unwrap()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(copy.path()).unwrap(),
        format!("{record}\n")
    );
    std::os::unix::fs::symlink(&known, account.join("known_hosts")).unwrap();
    assert!(account_host_keys(home.path(), home.path()).is_err());
    std::fs::remove_file(account.join("known_hosts")).unwrap();
    std::fs::hard_link(&known, account.join("known_hosts")).unwrap();
    assert!(account_host_keys(home.path(), home.path()).is_err());
}

/// Negotiate using only the public records exported by the production supervisor helper.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires OpenSSH client, ssh-keygen and local synthetic sshd"]
fn exported_account_pin_accepts_known_key_and_refuses_changed_key() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let account = home.path().join(".ssh");
    std::fs::create_dir(&account).unwrap();
    for name in ["server", "wrong"] {
        assert!(Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(home.path().join(name))
            .status()
            .unwrap()
            .success());
    }
    let server = home.path().join("server");
    let server = shlex::try_quote(server.to_str().unwrap()).unwrap();
    let proxy = format!(
        "ProxyCommand=/usr/sbin/sshd -i -f /dev/null -o AuthorizedKeysFile=none -h {server}"
    );
    let known = account.join("known_hosts");
    for name in ["server", "wrong"] {
        let record = std::fs::read_to_string(home.path().join(format!("{name}.pub"))).unwrap();
        let pin = format!("fixture.invalid {} annotation-to-remove\n", record.trim());
        std::fs::write(&known, &pin).unwrap();
        let exported = account_host_keys(home.path(), state.path())
            .unwrap()
            .unwrap();
        let (ssh, public) = ssh_transport(Some(exported.path()), std::iter::empty()).unwrap();
        let public = public.unwrap();
        assert!(!std::fs::read_to_string(public)
            .unwrap()
            .contains("annotation-to-remove"));
        let args = shlex::split(&ssh).unwrap();
        let output = Command::new("/usr/bin/ssh")
            .env_clear()
            .env("HOME", home.path())
            .args(&args[1..])
            .args([
                "-v",
                "-l",
                "fixture",
                "-o",
                "ConnectTimeout=5",
                "-o",
                "GlobalKnownHostsFile=none",
                "-o",
                "PreferredAuthentications=none",
                "-o",
                &proxy,
                "fixture.invalid",
                "exit",
            ])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = if name == "server" {
            "is known and matches the ED25519 host key"
        } else {
            "Host key verification failed"
        };
        assert_eq!(output.status.code(), Some(255), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert_eq!(std::fs::read_to_string(&known).unwrap(), pin);
    }
}

fn roots() -> Vec<PathBuf> {
    writable_roots(
        Path::new("/cache/target"),
        Path::new("/run/reviews"),
        Path::new("/run/dir"),
        &[
            PathBuf::from("/repo/.git"),
            PathBuf::from("/repo/.git/worktrees/w"),
        ],
    )
}

#[test]
fn command_line_is_workspace_write_with_network_and_named_roots() {
    let args = sandbox_args(&roots(), None).unwrap();
    assert_eq!(args.len(), 6);
    assert!(args.iter().step_by(2).all(|arg| arg == "-c"));
    assert_eq!(args[1], "default_permissions=\"writer\"");
    assert_eq!(args[3], "permissions.writer.network.enabled=true");
    for path in roots() {
        assert!(args[5].contains(&format!("{path:?}=\"write\"")));
    }
    assert_eq!(args[5].matches("=\"write\"").count(), roots().len() + 3);
    assert!(!args.join(" ").contains("danger-full-access"));
}

#[test]
fn duplicate_roots_are_named_once() {
    let same = Path::new("/same");
    assert_eq!(
        writable_roots(same, same, same, &[same.to_path_buf()]),
        [PathBuf::from("/same")]
    );
}

#[test]
fn only_allowlisted_variables_survive() {
    let var = |n: &str| (OsString::from(n), OsString::from("x"));
    let kept = allowed_env([
        var("HOME"),
        var("CODEX_HOME"),
        var("LC_ALL"),
        var("HTTPS_PROXY"),
        var("OG_MEMORY_BASE_URL"),
        var("OG_MEMORY_TOKEN_FILE"),
        var("OG_MEMORY_TOKEN"),
        var("SSH_AUTH_SOCK"),
        var("LC_FIXTURE_PASSWORD"),
        var("AWS_SECRET_ACCESS_KEY"),
        var("GITHUB_TOKEN"),
        var("OMNIROUTE_API_KEY"),
        var("PATH"),
    ]);
    let names: Vec<_> = kept.iter().map(|(n, _)| n.to_str().unwrap()).collect();
    assert_eq!(names, ["HOME", "CODEX_HOME", "LC_ALL", "HTTPS_PROXY",]);
}

#[cfg(unix)]
#[test]
fn a_variable_outside_the_allowlist_does_not_reach_the_child_process() {
    let mut command = Command::new("env");
    apply_env(
        &mut command,
        [
            (OsString::from("HOME"), OsString::from("/fixture/home")),
            (OsString::from("FLEET_SECRET_TOKEN"), OsString::from("leak")),
        ],
        "/usr/bin:/bin",
    );
    let out = command.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.lines().any(|l| l == "HOME=/fixture/home"), "{text}");
    assert!(text.lines().any(|l| l == "PATH=/usr/bin:/bin"), "{text}");
    assert!(
        !text.contains("FLEET_SECRET_TOKEN") && !text.contains("leak"),
        "{text}"
    );
}

/// Real Codex sandbox: a write inside a named root works, one outside every root is refused.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "live host check requiring a working Codex sandbox"]
fn a_write_outside_the_named_roots_is_refused_in_a_fixture_run() {
    // Outside /tmp and $TMPDIR, which the mode keeps writable for builds.
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (workspace, named, outside) = (
        dir.path().join("workspace"),
        dir.path().join("named"),
        dir.path().join("outside"),
    );
    for d in [&workspace, &named, &outside] {
        std::fs::create_dir(d).unwrap();
    }
    let script = "touch \"$1/in\" && echo named-ok; touch in && echo workspace-ok; touch \"$2/out\" || echo outside-refused";
    let out = Command::new("codex")
        .arg("sandbox")
        .args(sandbox_args(std::slice::from_ref(&named), None).unwrap())
        .args(["--", "sh", "-c", script, "fixture"])
        .arg(&named)
        .arg(&outside)
        .current_dir(&workspace)
        .env("HOME", &workspace)
        .env("CODEX_HOME", &workspace)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("named-ok") && text.contains("workspace-ok"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("outside-refused") && !outside.join("out").exists(),
        "{text}"
    );
}

/// A worktree's commits need its own git directory named: the real sandbox keeps it read-only
/// otherwise, which would stop the writer at its first commit.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "live host check requiring a working Codex sandbox"]
fn a_writer_worktree_can_commit_with_the_named_git_directories() {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let dir = std::fs::canonicalize(dir.path()).map(|p| (p, dir)).unwrap();
    let (root, _guard) = dir;
    let git = |args: &[&str], cwd: &Path| {
        let out = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let ident = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    git(&["init", "-q", "repo"], &root);
    git(
        &[
            ident[0],
            ident[1],
            ident[2],
            ident[3],
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ],
        &root.join("repo"),
    );
    git(
        &["worktree", "add", "-q", "--detach", "../wt"],
        &root.join("repo"),
    );
    let wt = root.join("wt");
    let path = std::env::var("PATH").unwrap();
    let dirs = git_dirs(&wt, Some(&path)).unwrap();
    assert_eq!(dirs.len(), 2, "{dirs:?}");
    let roots = writable_roots(
        &root.join("target"),
        &root.join("reviews"),
        &root.join("run"),
        &dirs,
    );
    let script = "echo x > f && git add f && git -c user.name=t -c user.email=t@example.invalid commit -qm c && echo commit-ok";
    let out = Command::new("codex")
        .arg("sandbox")
        .args(sandbox_args(&roots, None).unwrap())
        .args(["--", "sh", "-c", script])
        .current_dir(&wt)
        .env("HOME", &root)
        .env("CODEX_HOME", &root)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("commit-ok"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
