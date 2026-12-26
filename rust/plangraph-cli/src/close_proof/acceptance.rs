use super::{points, Item, PointKind};
use pg_worker_core::{live_probe::bound_template_is_safe, redact::redact};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NamedTest {
    pub file: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveCommand {
    pub command: Vec<String>,
    pub expected: String,
    pub timeout_secs: u64,
    pub computers: BTreeSet<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    point: String,
    test: Option<NamedTest>,
    live: Option<LiveCommand>,
}

#[derive(Clone, Copy, Debug)]
pub enum Check<'a> {
    Test(&'a NamedTest),
    Live(&'a LiveCommand),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acceptance {
    key: String,
    checks: Vec<Entry>,
    #[serde(skip)]
    digest: String,
}

impl Acceptance {
    /// Key of the Keeper item named by this declaration.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Check source declarations against the test tree and installed program inventory.
    pub fn validate_sources(
        &self,
        test_exists: impl Fn(&NamedTest) -> bool,
        program_installed: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        for entry in &self.checks {
            match entry.check() {
                Some(Check::Test(test)) if !test_exists(test) => {
                    return Err(format!("test {} in {} is missing", test.name, test.file));
                }
                Some(Check::Live(live)) if !program_installed(&live.command[0]) => {
                    return Err(format!(
                        "program {} is outside the install inventory",
                        live.command[0]
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Read one reviewed file, keeping the digest of its exact bytes for proof binding.
    pub fn parse(stem: &str, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 256 * 1024 {
            return Err("acceptance file exceeds size limit".into());
        }
        let text = std::str::from_utf8(bytes).map_err(|_| "acceptance file is not UTF-8")?;
        // Avoid returning a parser excerpt, which may include rejected command values.
        let mut plan: Self = toml::from_str(text).map_err(|_| "invalid acceptance TOML")?;
        if !crate::merge_close::named::qualified(&plan.key)
            || plan.key.split_once(':').map(|(_, id)| id) != Some(stem)
        {
            return Err("acceptance key does not match its filename".into());
        }
        let mut seen = BTreeSet::new();
        if plan.checks.is_empty() {
            return Err("acceptance file has no checks".into());
        }
        for entry in &plan.checks {
            if entry.point.trim() != entry.point
                || entry.point.is_empty()
                || redact(&entry.point) != entry.point
                || !seen.insert(&entry.point)
            {
                return Err("acceptance point must be nonempty, safe and unique".into());
            }
            match entry.check() {
                Some(Check::Test(test)) if test.valid() => {}
                Some(Check::Live(live)) => live.validate()?,
                _ => return Err("acceptance point requires one valid test or live command".into()),
            }
        }
        plan.digest = format!("{:x}", Sha256::digest(bytes));
        Ok(plan)
    }

    /// Cross-check the plan against current trusted item, source and release inputs.
    pub fn validate(
        &self,
        item: &Item<'_>,
        test_on_main: impl Fn(&NamedTest) -> bool,
        receipt_programs: impl Fn(&str) -> Option<BTreeSet<String>>,
    ) -> Result<Vec<Check<'_>>, String> {
        let checks = self.for_item(item)?;
        for check in &checks {
            match check {
                Check::Test(test) if !test_on_main(test) => {
                    return Err(format!(
                        "test {} in {} is missing on main",
                        test.name, test.file
                    ));
                }
                Check::Live(live) => {
                    for computer in &live.computers {
                        let allowed = receipt_programs(computer)
                            .is_some_and(|programs| programs.contains(&live.command[0]));
                        if !allowed {
                            return Err(format!(
                                "program {} is outside the release receipt for {computer}",
                                live.command[0]
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(checks)
    }

    /// Return the validated mapping for this item without reading any external source.
    pub(crate) fn for_item(&self, item: &Item<'_>) -> Result<Vec<Check<'_>>, String> {
        if item.key != self.key {
            return Err("unknown acceptance item".into());
        }
        let current = points(item.done);
        self.checks
            .iter()
            .map(|entry| {
                let matches: Vec<_> = current.iter().filter(|p| p.words == entry.point).collect();
                let kind = match matches.as_slice() {
                    [point] => point.kind,
                    _ => return Err(format!("point is absent or ambiguous: {}", entry.point)),
                };
                match (kind, entry.check()) {
                    (PointKind::Goal, Some(check))
                    | (PointKind::Test, Some(check @ Check::Test(_)))
                    | (PointKind::Live, Some(check @ Check::Live(_))) => Ok(check),
                    _ => Err(format!("check kind disagrees with point: {}", entry.point)),
                }
            })
            .collect()
    }

    /// Look up the sole reviewed check for the exact words of a point.
    pub(crate) fn check(&self, point: &str) -> Option<Check<'_>> {
        self.checks
            .iter()
            .find(|entry| entry.point == point)?
            .check()
    }

    /// Identify the file reviewed with an installed revision or CI run.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// List the reviewed live checks assigned to this computer, in declaration order.
    pub(crate) fn live_on(&self, key: &str, computer: &str) -> Vec<(&str, &LiveCommand)> {
        if key != self.key {
            return Vec::new();
        }
        self.checks
            .iter()
            .filter_map(|entry| {
                let Check::Live(live) = entry.check()? else {
                    return None;
                };
                live.computers
                    .contains(computer)
                    .then_some((entry.point.as_str(), live))
            })
            .collect()
    }
}

impl Entry {
    /// An entry must declare exactly one check method.
    fn check(&self) -> Option<Check<'_>> {
        match (&self.test, &self.live) {
            (Some(test), None) => Some(Check::Test(test)),
            (None, Some(live)) => Some(Check::Live(live)),
            _ => None,
        }
    }
}

impl NamedTest {
    /// Accept portable source paths and test names without path traversal or control characters.
    fn valid(&self) -> bool {
        self.file
            .split('/')
            .all(|component| identifier(component) && !matches!(component, "." | ".."))
            && !self.name.is_empty()
            && self.name.chars().all(|ch| !ch.is_control())
            && redact(&self.name) == self.name
            && redact(&self.file) == self.file
    }
}

impl LiveCommand {
    /// Validate the literal argv and output contract before receipt lookup.
    fn validate(&self) -> Result<(), String> {
        if self
            .command
            .first()
            .is_none_or(|program| !identifier(program) || interpreter(program))
            || self.computers.is_empty()
            || !self.computers.iter().all(|host| identifier(host))
            || !(1..=300).contains(&self.timeout_secs)
            || self.expected.len() > 65536
            || !bound_template_is_safe(self.command.iter().map(String::as_str), &self.expected)
        {
            return Err(
                "live check requires a safe release program, computers, output and timeout".into(),
            );
        }
        Ok(())
    }
}

/// A computer or program as named in the release receipt, never a path.
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['.', '-'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// Prevent execution of interpreters even when a receipt includes one as an artifact.
fn interpreter(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    let name = lower.strip_suffix(".exe").unwrap_or(&lower);
    matches!(
        name,
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "ksh"
            | "fish"
            | "csh"
            | "tcsh"
            | "ash"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "node"
            | "nodejs"
            | "deno"
            | "bun"
            | "lua"
            | "perl"
            | "ruby"
            | "env"
            | "busybox"
            | "wsl"
            | "julia"
            | "php"
    ) || name.starts_with("python")
}
