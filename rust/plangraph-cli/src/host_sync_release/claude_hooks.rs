//! Install the hooks of the pinned candidate while the previous checkout is still active.
use super::{
    build, cargo_path, executable, git, is_executable, plan, BuildRelease, ReleaseReceipt,
};
use crate::deploy_manifest::{claude_hooks::SETTINGS_PATH, Manifest, MANIFEST_PATH};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
};

#[path = "claude_settings.rs"]
mod user_settings;
pub(super) use user_settings::Undo as SettingsUndo;

#[derive(Default)]
struct Hooks {
    binaries: BTreeMap<PathBuf, plan::Binary>,
    route: Option<Value>,
}

/// Read the binary install destinations from the pinned project settings and manifest.
pub(super) fn required(
    repo: &Path,
    head: &str,
    home: &Path,
) -> io::Result<BTreeMap<PathBuf, plan::Binary>> {
    Ok(discover(repo, head, home)?.binaries)
}

/// Resolve executable destinations and the user registration from the same Git revision.
fn discover(repo: &Path, head: &str, home: &Path) -> io::Result<Hooks> {
    if git(repo, &["ls-tree", "--name-only", head, "--", SETTINGS_PATH])?.is_empty() {
        return Ok(Hooks::default());
    }
    let settings = git(repo, &["show", &format!("{head}:{SETTINGS_PATH}")])?;
    let manifest = git(repo, &["show", &format!("{head}:{MANIFEST_PATH}")])?;
    let binaries = Manifest::parse(&manifest)
        .and_then(|manifest| {
            Ok(manifest
                .claude_hook_binaries(&settings)?
                .into_iter()
                .map(|(path, (package, name))| {
                    let path = path
                        .strip_prefix("~/")
                        .map_or_else(|| PathBuf::from(&path), |relative| home.join(relative));
                    (path, (package.to_owned(), name.to_owned()))
                })
                .collect())
        })
        .map_err(io::Error::other)?;
    Ok(Hooks {
        binaries,
        route: user_settings::pinned(&settings, true)?,
    })
}

/// Trust a previous registration only when it comes from the host's installed release receipt.
fn installed_route(repo: &Path, home: &Path, keeper: bool) -> io::Result<Option<Value>> {
    let stamp = super::stamp_path(&super::state_path(home), keeper);
    let receipt = match ReleaseReceipt::read(&stamp) {
        Ok(receipt) => receipt,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    let head = receipt.activated_head();
    if !super::object_id(head) {
        return Err(io::Error::other("invalid installed release revision"));
    }
    if git(repo, &["ls-tree", "--name-only", head, "--", SETTINGS_PATH])?.is_empty() {
        return Ok(None);
    }
    let settings = git(repo, &["show", &format!("{head}:{SETTINGS_PATH}")])?;
    user_settings::pinned(&settings, false)
}

/// Check every executable and the release-owned user hook registration.
pub(super) fn verify(repo: &Path, head: &str, home: &Path) -> io::Result<()> {
    let hooks = discover(repo, head, home)?;
    for path in hooks.binaries.into_keys() {
        if !is_executable(&path) {
            return Err(io::Error::other(format!(
                "missing Claude hook executable {}",
                path.display()
            )));
        }
    }
    if let Some(route) = hooks.route {
        user_settings::verify(home, &route)?;
    }
    Ok(())
}

/// Determine whether the pinned hook set needs a local build during rollout.
pub(super) fn needs_local_build(
    repo: &Path,
    head: &str,
    home: &Path,
    source: &BuildRelease<'_>,
) -> io::Result<bool> {
    Ok(!covers_hooks(&required(repo, head, home)?, &source.receipt))
}

/// A producer can supply the hook set only when its receipt records every artifact.
fn covers_hooks(hooks: &BTreeMap<PathBuf, plan::Binary>, receipt: &ReleaseReceipt) -> bool {
    hooks.values().all(|hook| records(receipt, hook))
}

/// Tell whether the receipt holds this program.
pub(super) fn records(receipt: &ReleaseReceipt, (_, name): &plan::Binary) -> bool {
    receipt.binaries.contains_key(&executable(name))
}

/// Refuse a candidate whose activation would still have to build a hook program.
pub(super) fn require_covered(
    repo: &Path,
    head: &str,
    home: &Path,
    keeper: bool,
    receipt: &ReleaseReceipt,
) -> io::Result<()> {
    let hooks = required(repo, head, home)?;
    refuse_shared_names(repo, head, keeper, &hooks)?;
    if covers_hooks(&hooks, receipt) {
        return Ok(());
    }
    let missing: BTreeSet<_> = hooks
        .values()
        .filter(|hook| !records(receipt, hook))
        .map(|(_, name)| name.as_str())
        .collect();
    Err(io::Error::other(format!(
        "candidate release lacks the Claude hook program {}; activation would have to build",
        Vec::from_iter(missing).join(", ")
    )))
}

/// Order programs for one build, refusing two packages that would write the same artifact.
pub(super) fn distinct(
    programs: impl IntoIterator<Item = plan::Binary>,
) -> io::Result<Vec<plan::Binary>> {
    let programs = BTreeSet::from_iter(programs);
    let mut owners = BTreeMap::new();
    for (package, name) in &programs {
        if let Some(other) = owners.insert(name, package) {
            return Err(io::Error::other(format!(
                "binary {name} is built by package {other} and package {package}; \
                 one release directory cannot hold both"
            )));
        }
    }
    Ok(programs.into_iter().collect())
}

/// Refuse a hook whose binary name another package writes too, be it a hook or a release mark.
/// A receipt records names only, so it cannot tell the two programs apart.
pub(super) fn refuse_shared_names(
    repo: &Path,
    head: &str,
    keeper: bool,
    hooks: &BTreeMap<PathBuf, plan::Binary>,
) -> io::Result<()> {
    if hooks.is_empty() {
        return Ok(());
    }
    let shared = plan::marked_at(repo, head, keeper)?
        .into_iter()
        .filter(|(_, name)| hooks.values().any(|(_, hook)| hook == name));
    distinct(hooks.values().cloned().chain(shared)).map(drop)
}

/// Install pinned hooks from a complete producer receipt or build them before activation.
pub(super) fn install(
    repo: &Path,
    head: &str,
    home: &Path,
    keeper: bool,
    source: Option<&BuildRelease<'_>>,
    before_publish: impl FnMut(&[PathBuf], Option<SettingsUndo>) -> io::Result<()>,
) -> io::Result<()> {
    let repo = repo.canonicalize()?;
    let hooks = discover(&repo, head, home)?;
    if hooks.binaries.is_empty() {
        return Ok(());
    }
    let previous = || installed_route(&repo, home, keeper);
    if let Some(source) = source.filter(|source| covers_hooks(&hooks.binaries, &source.receipt)) {
        return publish(
            &hooks,
            home,
            source.bin,
            Some(&source.receipt),
            previous,
            before_publish,
        );
    }
    let binaries = distinct(hooks.binaries.values().cloned())?;
    super::ready_set::refuse_compile(home)?;
    let cargo = cargo_path(home, env::var_os("PATH").as_deref());
    build::with_source_at(&repo, head, |source| {
        build::with_artifacts(
            &repo,
            source,
            &cargo,
            &plan::build_args(&binaries),
            |artifacts| {
                build::verify_artifacts(artifacts, &binaries)?;
                publish(&hooks, home, artifacts, None, previous, before_publish)
            },
        )
    })
}

/// Journal every replacement and activate the user entry after its executable is published.
fn publish(
    hooks: &Hooks,
    home: &Path,
    artifacts: &Path,
    receipt: Option<&ReleaseReceipt>,
    previous: impl FnOnce() -> io::Result<Option<Value>>,
    mut before_publish: impl FnMut(&[PathBuf], Option<SettingsUndo>) -> io::Result<()>,
) -> io::Result<()> {
    let settings = hooks
        .route
        .as_ref()
        .map(|route| user_settings::Update::prepare(home, route, previous))
        .transpose()?;
    let paths: Vec<_> = hooks.binaries.keys().cloned().collect();
    for path in &paths {
        crate::atomic::regular(path)?;
    }
    let artifacts = hooks
        .binaries
        .iter()
        .map(|(path, (_, name))| {
            let name = executable(name);
            let expected = receipt
                .map(|receipt| {
                    receipt
                        .binaries
                        .get(&name)
                        .map(|record| record.sha256.as_str())
                        .ok_or_else(|| {
                            io::Error::other(format!("build host receipt has no hook {name}"))
                        })
                })
                .transpose()?;
            Ok((path, artifacts.join(name), expected))
        })
        .collect::<io::Result<Vec<_>>>()?;
    before_publish(&paths, None)?;
    for (path, source, expected) in artifacts {
        fs::create_dir_all(path.parent().unwrap())?;
        build::publish(&source, path, expected)?;
        println!("RELEASE INSTALLED {}", path.display());
    }
    if let Some((settings, route)) = settings.zip(hooks.route.as_ref()) {
        settings.publish(route, |undo| before_publish(&[], Some(undo)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{fs, user_settings::Update, Value};
    use serde_json::json;

    /// Make a settings document containing the supplied SendMessage registrations.
    fn routes(hooks: Vec<Value>) -> Value {
        json!({"hooks": {"PreToolUse": [{"matcher": "SendMessage", "hooks": hooks}]}})
    }

    /// Rollback puts back the prior owned command while retaining the user's other edits.
    #[test]
    fn restore_replaced_registration_preserves_unrelated_edits() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".claude/settings.json");
        fs::create_dir(path.parent().unwrap()).unwrap();
        let previous = json!({"type": "command", "command": "pg-hook message-route old"});
        let next =
            json!({"type": "command", "command": "pg-hook message-route", "onFailure": "block"});
        let original = routes(vec![previous.clone()]);
        fs::write(&path, original.to_string()).unwrap();
        let update = Update::prepare(home.path(), &next, || Ok(Some(previous))).unwrap();
        let mut saved = None;
        update
            .publish(&next, |undo| {
                saved = Some(undo);
                Ok(())
            })
            .unwrap();
        drop(update);

        let mut edited = routes(vec![next]);
        edited["theme"] = json!("dark");
        fs::write(&path, edited.to_string()).unwrap();
        saved.unwrap().restore().unwrap();
        let mut expected = original;
        expected["theme"] = json!("dark");
        let restored: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(restored, expected);
    }

    /// Two message-route commands make the registration ambiguous.
    #[test]
    fn duplicate_routes_are_refused_without_editing_the_file() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".claude/settings.json");
        fs::create_dir(path.parent().unwrap()).unwrap();
        let route =
            json!({"type": "command", "command": "pg-hook message-route", "onFailure": "block"});
        let original = routes(vec![route.clone(), route.clone()]).to_string();
        fs::write(&path, &original).unwrap();
        let error = Update::prepare(home.path(), &route, || {
            panic!("duplicate routes have no owner")
        })
        .err()
        .expect("duplicate route");
        assert!(error
            .to_string()
            .contains("duplicate Claude message-route registration"));
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }

    /// An edit made after journaling aborts publication and preserves the new settings.
    #[test]
    fn changed_settings_are_refused_before_publication() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".claude/settings.json");
        let route =
            json!({"type": "command", "command": "pg-hook message-route", "onFailure": "block"});
        let update = Update::prepare(home.path(), &route, || {
            panic!("there is no route to replace")
        })
        .unwrap();
        let edited = r#"{"theme":"dark"}"#;
        let error = update
            .publish(&route, |_| fs::write(&path, edited))
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("Claude settings changed during release update"));
        assert_eq!(fs::read_to_string(path).unwrap(), edited);
    }
}
