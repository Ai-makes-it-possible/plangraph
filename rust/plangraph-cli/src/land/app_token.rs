//! The land App identity, and the one owner of its installation token: sign the App JWT with the
//! key file, find the installation, ask the delete remote's own forge for a token limited to that
//! repository. The token stays in memory; no error here repeats key, token or response text.
use crate::site::config::{expand, LandApp};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use pg_worker_core::remote_auth::{RemoteAuth, TokenAddress};
use ring::{
    rand::SystemRandom,
    signature::{RsaKeyPair, RSA_PKCS1_SHA256},
};
use rustls_pki_types::{pem::PemObject, PrivateKeyDer};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// GitHub refuses an App token that lives longer than ten minutes.
const JWT_BACKDATE: u64 = 60;
const JWT_LIFETIME: u64 = 9 * 60;
/// A cached token this close to its end is renewed before it is used.
const RENEW_WITHIN: u64 = 60;
const KEY_LIMIT: u64 = 64 * 1024;

struct Token {
    value: RemoteAuth,
    expires: u64,
}

/// What signs as the App: the issuer named in the site config and its private key.
pub(super) struct AppKey {
    issuer: Value,
    key: RsaKeyPair,
}

pub(super) struct AppAuth {
    app: AppKey,
    api: String,
    address: TokenAddress,
    installation: Option<u64>,
    cached: Option<Token>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Open a regular key file belonging to this user with owner-only access.
#[cfg(unix)]
pub(crate) fn open_key(path: &Path) -> Result<(std::fs::File, std::fs::Metadata), &'static str> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => "is a symbolic link",
            Some(libc::ENOENT) => "is missing",
            _ => "cannot be opened",
        })?;
    let meta = file.metadata().map_err(|_| "cannot be inspected")?;
    if !meta.is_file() {
        return Err("is not a regular file");
    }
    // SAFETY: geteuid has no arguments and cannot fail.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err("is not owned by this user");
    }
    if meta.mode() & 0o077 != 0 {
        return Err("is readable by group or others (use mode 0600)");
    }
    Ok((file, meta))
}

/// Read the contents of the checked descriptor for the token signer.
#[cfg(unix)]
fn read_key(path: &Path) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    let (file, _) = open_key(path)?;
    let mut bytes = Vec::new();
    file.take(KEY_LIMIT)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot be read")?;
    Ok(bytes)
}

#[cfg(not(unix))]
fn read_key(_: &Path) -> Result<Vec<u8>, &'static str> {
    Err("cannot be checked for private permissions on this platform")
}

fn parse_key(pem: &[u8]) -> Result<RsaKeyPair, &'static str> {
    const BAD: &str = "is not an RSA private key in PEM form";
    match PrivateKeyDer::from_pem_slice(pem).map_err(|_| BAD)? {
        PrivateKeyDer::Pkcs1(der) => RsaKeyPair::from_der(der.secret_pkcs1_der()).map_err(|_| BAD),
        PrivateKeyDer::Pkcs8(der) => {
            RsaKeyPair::from_pkcs8(der.secret_pkcs8_der()).map_err(|_| BAD)
        }
        _ => Err(BAD),
    }
}

/// The API of the forge the delete remote lives on. A setting may only say the same address, so
/// neither a JWT nor a token goes to another one. A loopback forge is spoken to in plain http.
fn api_base(host: &str, configured: Option<&str>) -> Result<String, String> {
    let host = host.to_ascii_lowercase();
    let loopback = host.strip_prefix("127.0.0.1").is_some_and(|port| {
        port.is_empty()
            || port
                .strip_prefix(':')
                .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
    });
    let api = if host == "github.com" {
        "https://api.github.com".into()
    } else if loopback {
        format!("http://{host}/api/v3")
    } else if host.ends_with(".ghe.com") {
        format!("https://api.{host}")
    } else {
        format!("https://{host}/api/v3")
    };
    match configured {
        Some(url) if url.trim_end_matches('/') != api => {
            Err("site config land_app.api_url is not the API of the delete remote's host".into())
        }
        _ => Ok(api),
    }
}

/// A numeric App id is sent as a number, a client id as text.
fn issuer(value: Option<&str>) -> Option<Value> {
    let value = value?.trim();
    let plain = !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    plain.then(|| value.parse::<u64>().map_or(json!(value), |id| json!(id)))
}

impl AppKey {
    /// Both parts or an error that names every missing one.
    pub fn load(home: &Path, config: &LandApp) -> Result<Self, String> {
        let issuer = issuer(config.issuer.as_deref());
        let key = read_key(&expand(home, &config.key_file))
            .and_then(|pem| parse_key(&pem))
            .map_err(|why| {
                format!("App key file (site config land_app.key_file, default ~/.config/plangraph/land-app.pem) {why}")
            });
        match (issuer, key) {
            (Some(issuer), Ok(key)) => Ok(Self { issuer, key }),
            (issuer, key) => {
                let mut missing = Vec::new();
                if issuer.is_none() {
                    missing.push(
                        "site config land_app.issuer is not set to the App id or client id".into(),
                    );
                }
                missing.extend(key.err());
                Err(format!("land App unavailable: {}", missing.join("; ")))
            }
        }
    }

    /// The RS256 App token: issued a minute back, valid for at most nine minutes.
    fn jwt(&self, now: u64) -> Result<String, String> {
        let issued = now.saturating_sub(JWT_BACKDATE);
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = json!({"iat": issued, "exp": issued + JWT_LIFETIME, "iss": self.issuer});
        let message = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut signature,
            )
            .map_err(|_| "signing the App token failed")?;
        Ok(format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

impl AppAuth {
    /// The App for the one repository at `address`.
    pub fn bind(app: AppKey, address: TokenAddress, config: &LandApp) -> Result<Self, String> {
        Ok(Self {
            api: api_base(address.host(), config.api_url.as_deref())?,
            app,
            address,
            installation: config.installation_id,
            cached: None,
        })
    }

    fn call(&self, what: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        let url = format!("{}{path}", self.api);
        let bearer = format!("Bearer {}", self.app.jwt(now())?);
        let headers = [
            ("Authorization", bearer.as_str()),
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
            ("User-Agent", "plangraph"),
        ];
        let response = match body {
            None => headers
                .iter()
                .fold(agent.get(&url), |r, (k, v)| r.header(*k, *v))
                .call(),
            Some(body) => headers
                .iter()
                .fold(agent.post(&url), |r, (k, v)| r.header(*k, *v))
                .send_json(body),
        };
        let mut response = response.map_err(|error| match error {
            ureq::Error::StatusCode(code) => format!("{what}: the GitHub API answered HTTP {code}"),
            _ => format!("{what}: the GitHub API gave no answer"),
        })?;
        response
            .body_mut()
            .read_json()
            .map_err(|_| format!("{what}: the GitHub API answer is not JSON"))
    }

    fn mint(&mut self) -> Result<Token, String> {
        let (owner, name) = self.address.repository();
        let (owner, name) = (owner.to_string(), name.to_string());
        let installation = match self.installation {
            Some(id) => id,
            None => {
                let what = "finding the App installation";
                let path = format!("/repos/{owner}/{name}/installation");
                let id = self.call(what, &path, None)?["id"]
                    .as_u64()
                    .ok_or_else(|| format!("{what}: the answer names no id"))?;
                self.installation = Some(id);
                id
            }
        };
        let what = "requesting the installation token";
        let body = json!({"repositories": [name],
            "permissions": {"contents": "write", "pull_requests": "read", "metadata": "read"}});
        let path = format!("/app/installations/{installation}/access_tokens");
        let answer = self.call(what, &path, Some(body))?;
        let value = answer["token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .ok_or_else(|| format!("{what}: the answer holds no token"))?;
        let expires = answer["expires_at"]
            .as_str()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .and_then(|time| u64::try_from(time.timestamp()).ok())
            .ok_or_else(|| format!("{what}: the answer holds no expiry"))?;
        Ok(Token {
            value: RemoteAuth::new(value.into(), self.address.clone()),
            expires,
        })
    }

    /// The cached token while it is good, else one new token.
    pub fn token(&mut self) -> Result<RemoteAuth, String> {
        if let Some(token) = &self.cached {
            if token.expires > now() + RENEW_WITHIN {
                return Ok(token.value.clone());
            }
        }
        let token = self.mint()?;
        if token.expires <= now() {
            return Err(
                "the new installation token is already expired (check this host's clock)".into(),
            );
        }
        let value = token.value.clone();
        self.cached = Some(token);
        Ok(value)
    }
}

#[cfg(all(test, unix))]
#[path = "app_token_tests.rs"]
mod tests;
