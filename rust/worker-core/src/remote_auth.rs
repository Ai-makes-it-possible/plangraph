//! The credential of the delete remote, held in memory and handed to one Git child at a time.
//! It belongs to one repository address: an inline credential helper reads the token from that
//! child's environment and answers for that address only, so it is never an argument or a file.
use std::{fmt, path::Path, process::Command};

const TOKEN_ENV: &str = "PLANGRAPH_APP_TOKEN";

/// The one `https://HOST[:PORT]/OWNER/NAME` URL a token may be sent to, as Git spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenAddress {
    protocol: &'static str,
    host: String,
    path: String,
}

impl TokenAddress {
    /// `None` unless `url` is https, without credentials or escapes, naming an owner and a name.
    pub fn parse(url: &str) -> Option<Self> {
        let (authority, path) = url.strip_prefix("https://")?.split_once('/')?;
        let host = authority.strip_suffix(":443").unwrap_or(authority);
        let clean = !url.contains(['@', '?', '#', '%', '\\', ' ', '"', '=']);
        let two = path.split('/').count() == 2 && path.split('/').all(|part| !part.is_empty());
        (clean && two && !host.is_empty()).then(|| Self {
            protocol: "https",
            host: host.into(),
            path: path.into(),
        })
    }

    /// Host and, when it is not the default, port.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// `OWNER` and `NAME`, without a `.git` ending.
    pub fn repository(&self) -> (&str, &str) {
        let path = self.path.strip_suffix(".git").unwrap_or(&self.path);
        path.split_once('/').unwrap_or((path, ""))
    }

    fn url(&self) -> String {
        format!("{}://{}/{}", self.protocol, self.host, self.path)
    }
}

// Git asks with `key=value` lines; anything but the one address gets no answer.
const HELPER: &str = r#"!f() { test "$1" = get || return 0; p=; h=; q=; while IFS= read -r line; do case "$line" in '') break ;; protocol=*) p=${line#protocol=} ;; host=*) h=${line#host=}; h=${h%:443} ;; path=*) q=${line#path=} ;; esac; done; if test "$p" = "$PLANGRAPH_APP_PROTOCOL" && test "$h" = "$PLANGRAPH_APP_HOST" && test "$q" = "$PLANGRAPH_APP_PATH"; then printf 'username=x-access-token\npassword=%s\n' "$PLANGRAPH_APP_TOKEN"; fi; }; f"#;

#[derive(Clone)]
pub struct RemoteAuth {
    token: String,
    address: TokenAddress,
}

impl fmt::Debug for RemoteAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RemoteAuth(redacted)")
    }
}

impl RemoteAuth {
    pub fn new(token: String, address: TokenAddress) -> Self {
        Self { token, address }
    }

    /// Mask the token in text a server or Git wrote.
    pub fn redact(&self, text: &str) -> String {
        if self.token.is_empty() {
            text.into()
        } else {
            text.replace(&self.token, "***")
        }
    }

    /// Settings scoped to the full address win over any a checkout or a user file binds to the
    /// host, so an empty value there drops their helpers and headers.
    fn settings(&self) -> Vec<String> {
        let url = self.address.url();
        vec![
            "credential.helper=".into(),
            format!("credential.{url}.helper="),
            format!("credential.{url}.helper={HELPER}"),
            "credential.useHttpPath=true".into(),
            format!("credential.{url}.useHttpPath=true"),
            "core.askPass=".into(),
            "http.extraheader=".into(),
            format!("http.{url}.extraheader="),
            format!("http.{url}.sslVerify=true"),
            format!("http.{url}.followRedirects=false"),
            "fetch.recurseSubmodules=false".into(),
            "push.recurseSubmodules=no".into(),
            "submodule.recurse=false".into(),
        ]
    }
}

/// `git -C repo`, authenticated as `auth` when given; the caller appends the subcommand.
pub fn git_command(repo: &Path, auth: Option<&RemoteAuth>) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo);
    if let Some(auth) = auth {
        for setting in auth.settings() {
            command.arg("-c").arg(setting);
        }
        command
            .env(TOKEN_ENV, &auth.token)
            .env("PLANGRAPH_APP_PROTOCOL", auth.address.protocol)
            .env("PLANGRAPH_APP_HOST", &auth.address.host)
            .env("PLANGRAPH_APP_PATH", &auth.address.path)
            .env_remove("SSH_ASKPASS");
    }
    command
}

#[cfg(test)]
#[path = "remote_auth_tests.rs"]
mod tests;
