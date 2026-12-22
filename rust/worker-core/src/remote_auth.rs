//! The credential of the delete remote, held in memory and handed to one Git child at a time.
//! The value travels in that child's environment and an inline credential helper reads it from
//! there, so it is never an argument, a file or part of an error.
use std::{fmt, path::Path, process::Command};

/// The environment name the inline credential helper reads; set on authenticated Git children only.
pub const TOKEN_ENV: &str = "PLANGRAPH_APP_TOKEN";

// An empty `helper` drops every configured helper, so none of them can answer or store.
const HELPER: &str = r#"credential.helper=!f() { if test "$1" = get; then printf 'username=x-access-token\npassword=%s\n' "$PLANGRAPH_APP_TOKEN"; fi; }; f"#;

#[derive(Clone)]
pub struct RemoteAuth(String);

impl fmt::Debug for RemoteAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RemoteAuth(redacted)")
    }
}

impl RemoteAuth {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    /// Mask the token in text a server or Git wrote.
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() {
            text.into()
        } else {
            text.replace(&self.0, "***")
        }
    }
}

/// `git -C repo`, authenticated as `auth` when given; the caller appends the subcommand.
pub fn git_command(repo: &Path, auth: Option<&RemoteAuth>) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo);
    if let Some(auth) = auth {
        command
            .args(["-c", "credential.helper=", "-c", HELPER])
            .args(["-c", "http.extraheader="])
            .env(TOKEN_ENV, &auth.0);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, process::Stdio};

    #[test]
    fn git_gets_the_token_from_the_helper_and_never_as_an_argument() {
        let repo = tempfile::tempdir().unwrap();
        let auth = RemoteAuth::new("ghs_fixture_value".into());
        let mut command = git_command(repo.path(), Some(&auth));
        command.args(["credential", "fill"]);
        assert!(command
            .get_args()
            .all(|arg| !arg.to_string_lossy().contains("ghs_fixture_value")));
        let mut child = command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"protocol=https\nhost=forge.invalid\n\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
        assert!(text.contains("username=x-access-token"), "{text}");
        assert!(text.contains("password=ghs_fixture_value"), "{text}");
    }

    #[test]
    fn debug_and_redacted_text_never_show_the_value() {
        let auth = RemoteAuth::new("ghs_fixture_value".into());
        assert_eq!(format!("{auth:?}"), "RemoteAuth(redacted)");
        assert_eq!(
            auth.redact("remote: ghs_fixture_value no"),
            "remote: *** no"
        );
        let plain = git_command(Path::new("."), None);
        assert_eq!(plain.get_envs().count(), 0);
    }
}
