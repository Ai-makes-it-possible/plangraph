//! Synthetic host-key transport for the native resume integration fixture.
use super::*;

/// Install a local upload-pack transport that checks the real OpenSSH option plan.
pub(super) fn install_fixture(public_hosts: &Path, remote: &Path, bin: &Path) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut key = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
    key.extend([1; 32]);
    fs::write(
        public_hosts.join("known_hosts"),
        format!("fixture.invalid ssh-ed25519 {}\n", STANDARD.encode(key)),
    )
    .unwrap();
    let remote = shlex::try_quote(remote.to_str().unwrap()).unwrap();
    write_executable(
        bin.join("ssh"),
        format!(
            r#"#!/bin/sh
set -eu
if [ -n "${{SSH_AUTH_SOCK:-}}" ]; then
    test "$SSH_AUTH_SOCK" = "$HOME/fixture-agent.sock"
    case " $* " in
        *" fixture.invalid git-upload-pack "*) ;;
        *) exit 2 ;;
    esac
    /usr/bin/ssh-keygen -F fixture.invalid -f "$HOME/.ssh/known_hosts" >/dev/null
    printf 'supervisor fetch\n' >> "$HOME/supervisor-ssh"
    exec git upload-pack {remote}
fi
opts=$(/usr/bin/ssh -G "$@" 2>/dev/null)
printf '%s\n' "$opts" | grep -qx 'stricthostkeychecking true'
printf '%s\n' "$opts" | grep -qx 'identityagent none'
keys=$(printf '%s\n' "$opts" | sed -n 's/^userknownhostsfile //p')
host=$(printf '%s\n' "$opts" | sed -n 's/^hostname //p')
/usr/bin/ssh-keygen -F "$host" -f "$keys" >/dev/null
test -z "${{SSH_AUTH_SOCK+x}}"
test "$keys" != "$HOME/.ssh/known_hosts"
exec git upload-pack {remote}
"#
        ),
    );
}

/// Fetch over Git's SSH transport in the same saved session with a synthetic remote.
#[cfg(target_os = "linux")]
#[test]
fn resumed_writer_fetches_with_the_supervisors_public_host_keys() {
    check_resumed_fetch(&Fixture::setup(true, false));
}

/// Stock account trust crosses the normal launch and reopen boundary through the supervisor.
#[cfg(target_os = "linux")]
#[test]
fn per_user_trust_and_supervisor_fetch_survive_reopen() {
    let fixture = Fixture::setup(true, true);
    let trace = fixture.root.path().join("supervisor-ssh");
    let before = fs::read_to_string(&trace).unwrap();
    let trust = fixture.root.path().join(".ssh/known_hosts");
    let pin = fs::read(&trust).unwrap();
    assert!(before.contains("supervisor fetch"));
    check_resumed_fetch(&fixture);
    let after = fs::read_to_string(trace).unwrap();
    assert!(after
        .strip_prefix(before.as_str())
        .unwrap()
        .contains("supervisor fetch"));
    assert_eq!(fs::read(trust).unwrap(), pin);
}

/// Both trust sources exercise the same saved-session gate and synthetic remote.
fn check_resumed_fetch(fixture: &Fixture) {
    let prior = fixture.record();
    let mut pins = fixture.request();
    pins["prompt"] = json!("brief marker external fix with SSH fixture");
    let ack = fixture.resume(&pins);
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_resumed(fixture, &prior);
    let cwd = Path::new(prior["cwd"].as_str().unwrap());
    assert_eq!(
        git(cwd, &["rev-parse", "refs/remotes/fixture/main"]),
        git(&fixture.repo, &["rev-parse", "main"])
    );
}

/// A wrong public pin must fail the OpenSSH handshake before authentication.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires OpenSSH client, ssh-keygen and sshd with its test prerequisites"]
fn strict_ssh_refuses_the_wrong_public_key() {
    let root = tempfile::tempdir().unwrap();
    for name in ["presented", "wrong"] {
        let result = Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(root.path().join(name))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }
    let daemon = root.path().join("presented");
    let daemon = shlex::try_quote(daemon.to_str().unwrap()).unwrap();
    let proxy = format!("ProxyCommand=/usr/sbin/sshd -i -f /dev/null -h {daemon}");
    let known = root.path().join("known_hosts");
    let known_option = format!("UserKnownHostsFile=\"{}\"", known.display());
    for key in ["presented", "wrong"] {
        let public = fs::read_to_string(root.path().join(format!("{key}.pub"))).unwrap();
        fs::write(&known, format!("fixture.invalid {public}")).unwrap();
        let mut ssh = Command::new("/usr/bin/ssh");
        ssh.env_clear().env("HOME", root.path());
        ssh.args(["-v", "-F", "none", "-l", "fixture"]);
        for option in [
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "VerifyHostKeyDNS=no",
            "IdentityAgent=none",
            "IdentityFile=none",
            "BatchMode=yes",
            "ConnectTimeout=5",
            "PreferredAuthentications=none",
            "GlobalKnownHostsFile=none",
            &known_option,
            &proxy,
        ] {
            ssh.args(["-o", option]);
        }
        let result = ssh.args(["fixture.invalid", "exit"]).output().unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(255), "{stderr}");
        if key == "presented" {
            assert!(
                stderr.contains("is known and matches the ED25519 host key"),
                "{stderr}"
            );
        } else {
            assert!(stderr.contains("Host key verification failed"), "{stderr}");
        }
    }
}
