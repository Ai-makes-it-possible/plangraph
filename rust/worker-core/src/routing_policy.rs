//! Project resolved leg facts before ranking, seat selection, or launch admission.

use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// The stable reason shared by route skips and launch refusals.
pub const GATEWAY_TRANSPORT_DISABLED: &str = "gateway_transport_disabled";

/// Resolved launch identity and the role and expiry facts used to admit a leg.
#[derive(Clone, Debug)]
pub struct LegTransportFacts {
    id: String,
    harness: String,
    executable: String,
    provider: Option<String>,
    model: String,
    roles: Vec<String>,
    disabled: Option<String>,
    expires: Option<f64>,
}

impl LegTransportFacts {
    /// Build a row from resolved facts. Supply the effective provider when known.
    pub fn new(
        id: &str,
        harness: &str,
        executable: &str,
        provider: Option<&str>,
        model: &str,
        roles: &[&str],
    ) -> Self {
        Self {
            id: id.into(),
            harness: harness.trim().to_ascii_lowercase(),
            executable: executable.trim().into(),
            provider: provider
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_ascii_lowercase),
            model: model.trim().into(),
            roles: roles.iter().map(|role| (*role).into()).collect(),
            disabled: None,
            expires: None,
        }
    }

    /// Add an ordinary disabled reason and its optional Unix timestamp.
    pub fn with_disable(mut self, disabled: Option<&str>, expires: Option<f64>) -> Self {
        self.disabled = disabled.map(str::to_owned);
        self.expires = expires;
        self
    }

    /// Return the leg ID used by the existing ranking and seat policies.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Match the role before reporting a disabled row.
    fn serves(&self, role: &str) -> bool {
        self.roles.iter().any(|entry| entry == role)
    }

    /// Use the resolved provider when supplied, or infer it from a qualified model.
    fn effective_provider(&self) -> Option<&str> {
        self.provider.as_deref().or_else(|| {
            self.model
                .split_once('/')
                .map(|(provider, _)| provider.trim())
        })
    }

    /// Compare the resolved execution target of two rows with the same ID.
    fn same_binding(&self, other: &Self) -> bool {
        self.harness == other.harness
            && self.executable == other.executable
            && self.model == other.model
            && self
                .effective_provider()
                .unwrap_or_default()
                .eq_ignore_ascii_case(other.effective_provider().unwrap_or_default())
    }

    /// Recognize the retired transports by executable or resolved provider identity.
    fn retired_transport(&self) -> Option<&'static str> {
        let executable = self.executable.rsplit(['/', '\\']).next()?;
        // Resolved facts can describe a Windows launch even on a non-Windows planner.
        if self.harness == "muse"
            || crate::env_check::cli_names("muse", true, None)
                .iter()
                .any(|name| executable.eq_ignore_ascii_case(name))
        {
            return Some("native Muse CLI");
        }
        let provider = self.effective_provider()?;
        ["meta", "console-meta", "meta_api", "meta-api"]
            .iter()
            .any(|name| provider.eq_ignore_ascii_case(name))
            .then_some("direct Meta API")
    }

    /// Report the permanent refusal independently of any saved expiry.
    pub fn permanent_skip(&self) -> Option<CandidateSkip> {
        self.retired_transport().map(|transport| {
            CandidateSkip::disabled(
                self.id(),
                format!("{transport} transport is permanently disabled"),
                Some(GATEWAY_TRANSPORT_DISABLED),
            )
        })
    }

    /// Return the ordinary disabled reason until its expiry.
    fn temporary_skip(&self, now: f64) -> Option<CandidateSkip> {
        let reason = self.disabled.as_ref()?;
        (!self.expires.is_some_and(|expires| now >= expires))
            .then(|| CandidateSkip::disabled(self.id(), reason.clone(), None))
    }
}

/// Check the named executable and the file it resolves to at launch time.
pub fn executable_transport_skip(
    program: &OsStr,
    cwd: &Path,
    search_path: Option<&OsStr>,
) -> Option<CandidateSkip> {
    let skip = |name| LegTransportFacts::new("", "", name, None, "", &[]).permanent_skip();
    if let Some(refusal) = program.to_str().and_then(skip) {
        return Some(refusal);
    }
    let resolved = launch_executable(program, cwd, search_path)?;
    let resolved = resolved.canonicalize().ok()?;
    resolved.file_name()?.to_str().and_then(skip)
}

#[cfg(unix)]
fn launch_executable(program: &OsStr, cwd: &Path, search_path: Option<&OsStr>) -> Option<PathBuf> {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
    if program.as_bytes().contains(&b'/') {
        return Some(cwd.join(program));
    }
    let search_path = match search_path {
        Some(path) => path,
        None => default_exec_path()?,
    };
    std::env::split_paths(search_path).find_map(|dir| {
        let file = cwd.join(dir).join(program);
        std::fs::metadata(&file)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .then_some(file)
    })
}

#[cfg(unix)]
fn default_exec_path() -> Option<&'static OsStr> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt, sync::OnceLock};
    static DEFAULT: OnceLock<Option<OsString>> = OnceLock::new();
    DEFAULT
        .get_or_init(|| {
            // SAFETY: confstr first measures the platform path, then writes into the allocated buffer.
            let len = unsafe { libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0) };
            let mut bytes = vec![0_u8; len];
            let written = unsafe { libc::confstr(libc::_CS_PATH, bytes.as_mut_ptr().cast(), len) };
            (written == len && len > 0).then(|| {
                bytes.pop();
                OsString::from_vec(bytes)
            })
        })
        .as_deref()
}

#[cfg(not(unix))]
fn launch_executable(program: &OsStr, cwd: &Path, search_path: Option<&OsStr>) -> Option<PathBuf> {
    let file = Path::new(program);
    if file.components().count() == 1 && !file.is_absolute() {
        let parent_path = std::env::var_os("PATH");
        crate::env_check::find_cli(program.to_str()?, search_path.or(parent_path.as_deref()))
    } else {
        Some(cwd.join(file))
    }
}

/// A role-scoped refusal in the planner's skipped-leg format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CandidateSkip {
    pub leg: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<DisabledEvidence>,
}

/// Disabled reason retained for route diagnostics and explicit references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DisabledEvidence {
    pub kind: &'static str,
    pub reason: String,
}

impl CandidateSkip {
    /// Explain why restored facts alone cannot authorize launch.
    fn stale(leg: &str) -> Self {
        Self::refusal(leg, "stale_binding", "no current launch binding")
    }

    /// Preserve the disabled reason in both the skip and its evidence.
    fn disabled(leg: &str, reason: String, code: Option<&'static str>) -> Self {
        Self {
            leg: leg.into(),
            reason: format!("disabled: {reason}"),
            code,
            evidence: Some(DisabledEvidence {
                kind: "leg_disabled",
                reason,
            }),
        }
    }

    /// Return a binding or role refusal with the requested identity.
    fn refusal(leg: &str, code: &'static str, reason: &str) -> Self {
        Self {
            leg: leg.into(),
            reason: reason.into(),
            code: Some(code),
            evidence: None,
        }
    }
}

/// Stable inputs for ranking and ordered reasons for excluded rows.
pub struct CandidateProjection<'a> {
    pub eligible: Vec<&'a LegTransportFacts>,
    pub skipped: Vec<CandidateSkip>,
    role: &'a str,
}

impl<'a> CandidateProjection<'a> {
    /// Admit an explicit binding only when it matches an eligible current row.
    pub fn require_binding(
        &self,
        requested: &LegTransportFacts,
    ) -> Result<&'a LegTransportFacts, CandidateSkip> {
        let id = requested.id();
        if !requested.serves(self.role) {
            return Err(CandidateSkip::refusal(
                id,
                "role_ineligible",
                "leg does not serve role",
            ));
        }
        if let Some(skip) = requested.permanent_skip() {
            return Err(skip);
        }
        if let Some(&current) = self.eligible.iter().find(|row| row.id() == id) {
            return if current.same_binding(requested) {
                Ok(current)
            } else {
                Err(CandidateSkip::refusal(
                    id,
                    "conflicting_binding",
                    "requested launch identity differs from current facts",
                ))
            };
        }
        Err(self
            .skipped
            .iter()
            .find(|skip| skip.leg == id)
            .cloned()
            .unwrap_or_else(|| CandidateSkip::stale(id)))
    }
}

/// Replace default facts in place, append installed additions, and explain restored-only rows.
pub fn project_candidates<'a>(
    defaults: &'a [LegTransportFacts],
    installed: &'a [LegTransportFacts],
    restored: &'a [LegTransportFacts],
    role: &'a str,
    now: f64,
) -> CandidateProjection<'a> {
    let installed_by_id: HashMap<_, _> = installed.iter().map(|row| (row.id(), row)).collect();
    let mut seen = HashSet::new();
    let mut result = CandidateProjection {
        eligible: Vec::new(),
        skipped: Vec::new(),
        role,
    };
    for (rows, current) in [(defaults, true), (installed, true), (restored, false)] {
        for row in rows.iter().filter(|row| seen.insert(row.id())) {
            let row = installed_by_id.get(row.id()).copied().unwrap_or(row);
            if !row.serves(role) {
                continue;
            }
            if let Some(skip) = row.permanent_skip().or_else(|| row.temporary_skip(now)) {
                result.skipped.push(skip);
            } else if current {
                result.eligible.push(row);
            } else {
                result.skipped.push(CandidateSkip::stale(row.id()));
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const REVIEW: &[&str] = &["review"];

    /// Windows launchers for the native CLI are recognized through a generic harness.
    #[test]
    fn windows_muse_executable_variants_are_retired() {
        let launchers = ["muse.CMD", "muse.bat", "MUSE.com", "muse.exe", "muse"];
        let mut installed = launchers
            .map(|name| {
                LegTransportFacts::new(
                    name,
                    "generic",
                    &format!(r"C:\fixture\{name}"),
                    None,
                    "spark",
                    REVIEW,
                )
            })
            .to_vec();
        installed.push(LegTransportFacts::new(
            "other",
            "generic",
            r"C:\fixture\muse.cmd.backup",
            None,
            "spark",
            REVIEW,
        ));
        let result = project_candidates(&[], &installed, &[], "review", 0.0);
        assert_eq!(
            result
                .eligible
                .iter()
                .map(|row| row.id())
                .collect::<Vec<_>>(),
            ["other"]
        );
        for (row, skip) in installed.iter().zip(&result.skipped) {
            assert_eq!(skip.leg, row.id());
            assert_eq!(skip.code, Some("gateway_transport_disabled"));
            assert_eq!(result.require_binding(row).unwrap_err(), *skip);
        }
        assert_eq!(result.skipped.len(), launchers.len());
    }

    /// A resolved provider and the equivalent model prefix identify the same launch.
    #[test]
    fn explicit_and_inferred_provider_bindings_match() {
        let leg = |provider| {
            LegTransportFacts::new(
                "vendor",
                "opencode",
                "opencode",
                provider,
                "OpenRouter/meta/spark",
                REVIEW,
            )
        };
        let installed = [leg(None)];
        let restored = [leg(Some("openrouter"))];
        for (current, saved) in [(&installed, &restored), (&restored, &installed)] {
            let result = project_candidates(&[], current, saved, "review", 0.0);
            assert!(std::ptr::eq(
                result.require_binding(&saved[0]).unwrap(),
                &current[0]
            ));
            let refusal = result.require_binding(&leg(Some("other"))).unwrap_err();
            assert_eq!(refusal.code, Some("conflicting_binding"));
        }
    }
}
