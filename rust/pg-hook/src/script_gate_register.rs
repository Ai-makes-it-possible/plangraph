//! Evaluate the Keeper's per-host script register against local Git history.
use super::{now, read_json};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
};

/// The local projection of the Keeper register for one host.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub host: String,
    pub rows: Vec<Row>,
    #[serde(default)]
    pub sequence: u64,
}

/// One immutable script identity and its authorized work.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub hash: String,
    pub purpose: String,
    pub item: String,
    pub function: String,
    pub registered_at: i64,
    pub main_at_registration: String,
    pub kind: Kind,
    #[serde(default)]
    pub extended: bool,
    #[serde(default)]
    pub retired: bool,
}

/// Frozen scripts end when a native replacement has proved itself.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Kind {
    Frozen,
    Repair,
}

const FALLBACK: i64 = 5 * 3600;
const MAIN: &str = "refs/remotes/origin/main";

impl Snapshot {
    /// Read this host's last published copy. Missing entries give no script authority.
    pub fn load(state: &Path, host: &str) -> io::Result<Self> {
        match read_json::<Self>(&state.join("register.json")) {
            Ok(copy) if copy.host == host => Ok(copy),
            Ok(_) => Err(io::Error::other("register host mismatch")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self {
                host: host.into(),
                ..Self::default()
            }),
            Err(error) => Err(error),
        }
    }

    /// Return the reason a script with this content may no longer run.
    pub fn reason(&self, hash: &str, checkout: &Path) -> Option<&'static str> {
        let Some(row) = self.rows.iter().find(|row| row.hash == hash) else {
            return Some("script hash is unregistered");
        };
        row.expiry(now(), || landing_count(checkout, &row.main_at_registration))
    }
}

impl Row {
    /// The registration clock continues through a hash replacement and an extension.
    pub fn expiry(&self, at: i64, count: impl FnOnce() -> Option<u64>) -> Option<&'static str> {
        if self.retired {
            return Some("registration retired");
        }
        if self.kind == Kind::Frozen {
            return None;
        }
        if self.registered_at <= 0 || self.registered_at > at {
            return Some("registration clock invalid");
        }
        let limit = if self.extended { 10 } else { 5 };
        match count() {
            Some(landings) if landings >= limit => Some("landing limit reached"),
            None if at.saturating_sub(self.registered_at) >= FALLBACK => {
                Some("main landings unavailable for five hours")
            }
            _ => None,
        }
    }
}

/// Compute the SHA-256 of a regular file without loading its full contents into memory.
pub fn hash(path: &Path) -> io::Result<String> {
    if !path.metadata()?.is_file() {
        return Err(io::Error::other("not a regular script"));
    }
    let mut file = File::open(path)?;
    let mut sha = Sha256::new();
    let mut bytes = [0; 8192];
    loop {
        let amount = file.read(&mut bytes)?;
        if amount == 0 {
            return Ok(format!("{:x}", sha.finalize()));
        }
        sha.update(&bytes[..amount]);
    }
}

/// Count only merge commits on the default branch's first-parent line after the anchor.
pub fn landing_count(checkout: &Path, anchor: &str) -> Option<u64> {
    if !matches!(anchor.len(), 40 | 64) || !anchor.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .current_dir(checkout)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(args)
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
    };
    if git(&["rev-parse", "--is-shallow-repository"])?.stdout != b"false\n" {
        return None;
    }
    let head = git(&["rev-parse", "--verify", MAIN])?;
    let head = std::str::from_utf8(&head.stdout).ok()?.trim();
    git(&["merge-base", "--is-ancestor", anchor, head])?;
    let range = format!("{anchor}..{head}");
    let output = git(&["rev-list", "--count", "--first-parent", "--merges", &range])?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Change requests are submitted to Keeper; the local copy is a projection.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mutation {
    Register {
        hash: String,
        purpose: String,
        item: String,
        function: String,
        anchor: String,
        kind: Kind,
    },
    Extend {
        hash: String,
    },
    Retire {
        hash: String,
    },
}

impl Mutation {
    /// The affected row's hash for Keeper audit and readback.
    pub fn hash(&self) -> &str {
        match self {
            Self::Register { hash, .. } | Self::Extend { hash } | Self::Retire { hash } => hash,
        }
    }

    /// The item supplied on a new registration, or tied to the target hash previously.
    pub fn item<'a>(&'a self, snapshot: &'a Snapshot) -> Option<&'a str> {
        match self {
            Self::Register { item, .. } => Some(item),
            _ => snapshot
                .rows
                .iter()
                .find(|row| row.hash == self.hash())
                .map(|row| row.item.as_str()),
        }
    }

    /// Apply a single checked mutation, preserving the original clock across replacement hashes.
    pub fn apply(
        self,
        snapshot: &mut Snapshot,
        at: i64,
        item_in_work: bool,
        landings: Option<u64>,
    ) -> Result<(), &'static str> {
        if !hex(self.hash(), 64) {
            return Err("a SHA-256 script hash is required");
        }
        match self {
            Self::Register {
                hash,
                purpose,
                item,
                function,
                anchor,
                kind,
            } => {
                if !plain(&purpose, 300)
                    || !plain(&function, 64)
                    || !plain(&item, 160)
                    || !matches!(anchor.len(), 40 | 64)
                    || !hex(&anchor, anchor.len())
                {
                    return Err("registration needs purpose, function, item and main commit");
                }
                if let Some(existing) = snapshot.rows.iter().find(|row| row.hash == hash) {
                    return if (
                        &existing.purpose,
                        &existing.item,
                        &existing.function,
                        existing.kind,
                    ) == (&purpose, &item, &function, kind)
                    {
                        Ok(())
                    } else {
                        Err("hash is already registered for different work")
                    };
                }
                let prior =
                    snapshot.rows.iter().rev().find(|row| {
                        row.item == item && row.function == function && row.kind == kind
                    });
                let (registered_at, main_at_registration, extended, retired) =
                    prior.map_or((at, anchor, false, false), |row| {
                        (
                            row.registered_at,
                            row.main_at_registration.clone(),
                            row.extended,
                            row.retired,
                        )
                    });
                // Only the latest hash can run; a frozen script is frozen at its original hash.
                if prior.is_some() && (kind == Kind::Frozen || retired) {
                    return Err("registration is frozen or retired");
                }
                for row in snapshot
                    .rows
                    .iter_mut()
                    .filter(|row| row.item == item && row.function == function && row.kind == kind)
                {
                    row.retired = true;
                }
                snapshot.rows.push(Row {
                    hash,
                    purpose,
                    item,
                    function,
                    registered_at,
                    main_at_registration,
                    kind,
                    extended,
                    retired,
                });
            }
            Self::Extend { hash } => {
                let row = snapshot
                    .rows
                    .iter_mut()
                    .find(|row| row.hash == hash)
                    .ok_or("script hash is unregistered")?;
                if row.kind != Kind::Repair || row.extended || row.retired || !item_in_work {
                    return Err("one extension requires a repair item in work");
                }
                if landings.is_none() || landings.is_some_and(|count| count >= 10) {
                    return Err("extension needs verified main history before the tenth landing");
                }
                row.extended = true;
            }
            Self::Retire { hash } => {
                let row = snapshot
                    .rows
                    .iter_mut()
                    .find(|row| row.hash == hash)
                    .ok_or("script hash is unregistered")?;
                row.retired = true;
            }
        }
        Ok(())
    }
}

/// Bound displayable metadata before it enters the Keeper journal.
pub fn plain(value: &str, length: usize) -> bool {
    !value.trim().is_empty() && value.len() <= length && !value.chars().any(char::is_control)
}

/// Accept only the canonical hexadecimal form used by Git and SHA-256.
fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
