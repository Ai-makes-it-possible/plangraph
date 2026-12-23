//! The site sheet, the saved answers and the patterns both must match. No secrets.
use super::host;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

pub(crate) const SAVED: &str = "etc/plangraph/host-setup.toml";
pub(crate) const WORK_ROOT: &str = "/mnt/plangraph-work";

/// What the controller tells every host.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub keeper_url: String,
    pub controller_public_key: String,
    pub commit_name: String,
    pub commit_email: String,
    pub data_repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_lan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_tailnet: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opencode_providers: Vec<String>,
}

/// The answers a root `apply` saves; later runs use them as defaults.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Values {
    pub host: String,
    pub user: Option<String>,
    pub class: Option<String>,
    pub repo: Option<String>,
    pub work_root: Option<String>,
    pub shared: bool,
    pub trusted_admins: bool,
    pub firewall: bool,
    pub vendor_installers: bool,
    pub memory_gb: Option<u64>,
    pub work_device: Option<String>,
    pub site: Option<Site>,
}

impl Values {
    pub fn work_root(&self) -> &str {
        self.work_root.as_deref().unwrap_or(WORK_ROOT)
    }

    /// Refuse a value that must not reach a command line or a system file.
    pub(crate) fn validate(&self) -> Result<(), String> {
        let check = |ok: bool, name: &str| ok.then_some(()).ok_or(format!("invalid {name}"));
        check(pg_worker_core::fleet_series::valid_host(&self.host), "host")?;
        check(self.user.as_deref().is_none_or(user_name), "user")?;
        check(
            self.class
                .as_deref()
                .is_none_or(|c| matches!(c, "worker" | "restricted")),
            "class",
        )?;
        check(self.repo.as_deref().is_none_or(https_url), "repo URL")?;
        check(plain_path(self.work_root()), "work root")?;
        check(
            self.work_device.as_deref().is_none_or(device_name),
            "work device",
        )?;
        self.site.as_ref().map_or(Ok(()), Site::validate)
    }
}

impl Site {
    fn validate(&self) -> Result<(), String> {
        let line = |s: &str| !s.is_empty() && !s.chars().any(char::is_control);
        let cidr = |s: &str| {
            s.split_once('/').is_some_and(|(address, bits)| {
                match (address.parse::<IpAddr>(), bits.parse::<u8>()) {
                    (Ok(IpAddr::V4(_)), Ok(bits)) => bits <= 32,
                    (Ok(IpAddr::V6(_)), Ok(bits)) => bits <= 128,
                    _ => false,
                }
            })
        };
        let url = self.keeper_url.strip_prefix("http://");
        let checks = [
            (
                url.or_else(|| self.keeper_url.strip_prefix("https://"))
                    .is_some_and(|rest| word(rest, "._~/:-[]")),
                "keeper_url",
            ),
            (
                line(&self.controller_public_key)
                    && (self.controller_public_key.starts_with("ssh-")
                        || self.controller_public_key.starts_with("ecdsa-")),
                "controller_public_key",
            ),
            (line(&self.commit_name), "commit_name"),
            (
                word(&self.commit_email, "@._+-") && self.commit_email.contains('@'),
                "commit_email",
            ),
            (
                self.data_repo.split_once('/').is_some_and(|(owner, name)| {
                    word(owner, "._-") && word(name, "._-") && !owner.starts_with('-')
                }),
                "data_repo",
            ),
            (
                self.controller_lan.as_deref().is_none_or(cidr),
                "controller_lan",
            ),
            (
                self.controller_tailnet
                    .as_deref()
                    .is_none_or(|a| a.parse::<IpAddr>().is_ok()),
                "controller_tailnet",
            ),
            (
                self.opencode_providers.iter().all(|p| word(p, "._-")),
                "opencode_providers",
            ),
        ];
        match checks.iter().find(|(ok, _)| !ok) {
            Some((_, key)) => Err(format!("site sheet: invalid {key}")),
            None => Ok(()),
        }
    }
}

/// A device or `fstab` source that may be saved and put on a command line.
pub(crate) fn device_name(source: &str) -> bool {
    word(source, "=._/:+-")
}

fn word(text: &str, punctuation: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || punctuation.contains(c))
}

fn user_name(name: &str) -> bool {
    name != "root"
        && name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
}

fn https_url(url: &str) -> bool {
    url.strip_prefix("https://")
        .is_some_and(|rest| word(rest, "._~/:-"))
}

/// An absolute path that fits one `fstab` field and names no other folder.
fn plain_path(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        word(rest, "._/-") && rest.split('/').all(|part| !matches!(part, "" | "." | ".."))
    })
}

/// The given answers over the saved ones; a yes, once saved, stays.
pub(crate) fn merge(saved: Values, given: Values) -> Values {
    Values {
        host: given.host,
        user: given.user.or(saved.user),
        class: given.class.or(saved.class),
        repo: given.repo.or(saved.repo),
        work_root: given.work_root.or(saved.work_root),
        shared: saved.shared || given.shared,
        trusted_admins: if given.shared {
            given.trusted_admins
        } else {
            saved.trusted_admins || given.trusted_admins
        },
        firewall: saved.firewall || given.firewall,
        vendor_installers: saved.vendor_installers || given.vendor_installers,
        memory_gb: given.memory_gb.or(saved.memory_gb),
        // A device named now is resolved to a stable source by the work disk step.
        work_device: saved.work_device,
        site: given.site.or(saved.site),
    }
}

/// Read a site sheet; the reason never repeats the file's text.
pub(crate) fn read_sheet(path: &Path) -> Result<Site, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("site sheet: {}", e.kind()))?;
    let site: Site = toml::from_str(&text)
        .map_err(|_| "site sheet: not TOML, or a key is unknown or missing".to_string())?;
    site.validate()?;
    Ok(site)
}

/// The saved answers. An unreadable file is an error only when this run must honor it.
pub(crate) fn saved(root: &Path, required: bool) -> Result<Option<Values>, String> {
    match std::fs::read_to_string(root.join(SAVED)) {
        Ok(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|_| format!("/{SAVED} is not valid")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || !required => Ok(None),
        Err(e) => Err(format!("/{SAVED}: {}", e.kind())),
    }
}

/// Publish the answers and let every user reach them.
pub(crate) fn save(root: &Path, values: &Values) -> Result<(), String> {
    let path = root.join(SAVED);
    open_folder(root)?;
    let text = toml::to_string(values).map_err(|e| format!("saved values: {e}"))?;
    host::publish(&path, &text, 0o644)
}

/// Another installer may have made `/etc/plangraph` 0700; add search permission only.
pub(crate) fn open_folder(root: &Path) -> Result<(), String> {
    let folder = root.join("etc/plangraph");
    let open = || -> std::io::Result<()> {
        host::make_dir(&folder)?;
        let mode = std::fs::metadata(&folder)?.permissions().mode();
        if mode & 0o001 == 0 {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode | 0o001))?;
        }
        Ok(())
    };
    open().map_err(|e| format!("/etc/plangraph: {e}"))
}
