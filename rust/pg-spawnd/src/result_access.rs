//! Verify host assertions against locally provisioned result trust and current grants.
use base64::{engine::general_purpose::STANDARD, Engine};
use pg_worker_core::{
    host_command,
    lane_delete::valid_sha,
    run::record::{valid_item_key, valid_run_id},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Seek, Write},
    path::{Component, Path},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) const MAX_REQUEST: usize = 16 * 1024;
const NAMESPACE: &str = "plangraph-result-v1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Attempt {
    AttemptId(u64),
    NativeResumeNumber(u64),
}

#[derive(Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scope {
    version: u8,
    kind: String,
    pub(crate) item_key: String,
    pub(crate) head: String,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Operation {
    Resolve,
    Fetch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Assertion {
    version: u8,
    issuer_host: String,
    pub(crate) audience_host: String,
    principal_id: String,
    grant_id: String,
    pub(crate) operation: Operation,
    pub(crate) run_id: String,
    #[serde(deserialize_with = "nullable")]
    pub(crate) generation: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) attempt: Option<Attempt>,
    pub(crate) scope: Scope,
    issued_at: u64,
    expires_at: u64,
    pub(crate) request_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u8,
    assertion_b64: String,
    signature_b64: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    version: u8,
    local_host: String,
    signing_identity_file: String,
    #[serde(deserialize_with = "unique_issuers")]
    issuers: BTreeMap<String, Pin>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    principal: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grants {
    version: u8,
    grants: Vec<Grant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    issuer_host: String,
    principal_id: String,
    grant_id: String,
    scope: Scope,
}

/// Require a nullable wire field to be explicitly present.
fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

/// Read pins without allowing a later JSON key to silently replace an earlier issuer.
fn unique_issuers<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Pin>, D::Error> {
    struct Pins;
    impl<'de> serde::de::Visitor<'de> for Pins {
        type Value = BTreeMap<String, Pin>;

        /// Describe the trust configuration's issuer field.
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an issuer map with unique host IDs")
        }

        /// Reject duplicate host entries before selecting an allowed signer.
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut result = BTreeMap::new();
            while let Some((name, pin)) = map.next_entry()? {
                if result.insert(name, pin).is_some() {
                    return Err(serde::de::Error::custom("duplicate result issuer"));
                }
            }
            Ok(result)
        }
    }
    d.deserialize_map(Pins)
}

/// Keep identifiers out of OpenSSH patterns and reject control characters.
fn identifier(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Load only a regular service-owned file in the configured result trust directory.
fn read_config<T: serde::de::DeserializeOwned>(
    root: &Path,
    name: &str,
    private: bool,
) -> Result<T, &'static str> {
    let denied = "result service configuration unavailable";
    let file = open_config(root, name, private).ok_or(denied)?;
    let mut bytes = Vec::new();
    file.take(256 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| denied)?;
    if bytes.len() > 256 * 1024 {
        return Err(denied);
    }
    serde_json::from_slice(&bytes).map_err(|_| denied)
}

/// Open both the configuration directory and the leaf before trusting their metadata.
#[cfg(unix)]
fn open_config(root: &Path, name: &str, private: bool) -> Option<std::fs::File> {
    use std::{
        ffi::CString,
        fs::{File, OpenOptions},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
    };
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)
        .ok()?;
    // SAFETY: geteuid has no arguments and the directory descriptor stays live through openat.
    let owner = unsafe { libc::geteuid() };
    let metadata = directory.metadata().ok()?;
    if metadata.uid() != owner || metadata.mode() & 0o022 != 0 {
        return None;
    }
    let name = CString::new(name).ok()?;
    // SAFETY: the directory descriptor and terminated file name are valid for this call.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: openat returned an owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata().ok()?;
    (metadata.is_file()
        && metadata.uid() == owner
        && metadata.mode() & if private { 0o077 } else { 0o022 } == 0)
        .then_some(file)
}

/// Withhold owner authorization where the service ACL cannot be verified.
#[cfg(not(unix))]
fn open_config(_: &Path, _: &str, _: bool) -> Option<std::fs::File> {
    None
}

/// Check the bounded lifetime against the service clock.
fn fresh(assertion: &Assertion) -> bool {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return false;
    };
    assertion.issued_at <= now.as_secs().saturating_add(5)
        && assertion.expires_at > now.as_secs()
        && (1..=60).contains(&assertion.expires_at.saturating_sub(assertion.issued_at))
}

/// Verify signature bytes through OpenSSH with one exact local pin.
fn verify(pin: &Pin, payload: &[u8], signature: &[u8]) -> Result<bool, std::io::Error> {
    let mut fields = pin.key.split_ascii_whitespace();
    let Some(("ssh-ed25519", key)) = fields.next().zip(fields.next()) else {
        return Ok(false);
    };
    if !identifier(&pin.principal)
        || STANDARD.decode(key).is_err()
        || pin.key.contains(['\n', '\r'])
    {
        return Ok(false);
    }
    let mut signers = tempfile::NamedTempFile::new()?;
    writeln!(
        signers,
        "{} namespaces=\"{NAMESPACE}\" ssh-ed25519 {key}",
        pin.principal
    )?;
    let mut signed = tempfile::NamedTempFile::new()?;
    signed.write_all(signature)?;
    let mut input = tempfile::tempfile()?;
    input.write_all(payload)?;
    input.rewind()?;
    let mut command = Command::new("ssh-keygen");
    command
        .args(["-Y", "verify", "-f"])
        .arg(signers.path())
        .args(["-I", &pin.principal, "-n", NAMESPACE, "-s"])
        .arg(signed.path())
        .stdin(Stdio::from(input));
    Ok(
        host_command::capture_with_stdin(&mut command, Instant::now() + Duration::from_secs(5))?
            .status
            .success(),
    )
}

/// Authenticate exact signed bytes before interpreting the strictly typed scope.
pub(crate) fn authenticate(root: &Path, request: &[u8]) -> Result<Assertion, &'static str> {
    let denied = "invalid result assertion";
    if request.len() > MAX_REQUEST {
        return Err(denied);
    }
    let envelope: Envelope = serde_json::from_slice(request).map_err(|_| denied)?;
    if envelope.version != 1 {
        return Err(denied);
    }
    let bytes = STANDARD
        .decode(envelope.assertion_b64)
        .map_err(|_| denied)?;
    let signature = STANDARD
        .decode(envelope.signature_b64)
        .map_err(|_| denied)?;
    // The preliminary issuer selects a candidate pin. Only the signed, strictly decoded
    // assertion may authorize any operation.
    let selector: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| denied)?;
    let issuer = selector["issuer_host"]
        .as_str()
        .filter(|id| identifier(id))
        .ok_or(denied)?;
    let trust: Trust = read_config(root, "result-trust.json", false)?;
    let identity = Path::new(&trust.signing_identity_file);
    if trust.version != 1
        || !identifier(&trust.local_host)
        || identity.as_os_str().is_empty()
        || !identity
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(denied);
    }
    let pin = trust.issuers.get(issuer).ok_or(denied)?;
    if !verify(pin, &bytes, &signature)
        .map_err(|_| "result signature verification unavailable; retry")?
    {
        return Err(denied);
    }
    let assertion: Assertion = serde_json::from_slice(&bytes).map_err(|_| denied)?;
    if assertion.version != 1
        || assertion.issuer_host != issuer
        || assertion.audience_host != trust.local_host
        || !valid_run_id(&assertion.run_id)
        || !identifier(&assertion.principal_id)
        || !identifier(&assertion.grant_id)
        || !identifier(&assertion.request_id)
        || assertion.scope.version != 1
        || assertion.scope.kind != "review"
        || !valid_item_key(&assertion.scope.item_key)
        || !valid_sha(&assertion.scope.head)
        || (assertion.operation == Operation::Fetch && assertion.attempt.is_none())
    {
        return Err(denied);
    }
    current(root, &assertion)?;
    Ok(assertion)
}

/// Recheck the exact current grant and request lifetime immediately before returning evidence.
pub(crate) fn current(root: &Path, assertion: &Assertion) -> Result<(), &'static str> {
    let grants: Grants = read_config(root, "result-grants.json", true)?;
    if grants.version != 1 || !fresh(assertion) {
        return Err("result assertion expired or unsupported");
    }
    let mut matches = grants.grants.iter().filter(|grant| {
        grant.issuer_host == assertion.issuer_host && grant.grant_id == assertion.grant_id
    });
    if matches.next().is_some_and(|grant| {
        grant.principal_id == assertion.principal_id && grant.scope == assertion.scope
    }) && matches.next().is_none()
    {
        Ok(())
    } else {
        Err("result grant is absent or out of scope")
    }
}
