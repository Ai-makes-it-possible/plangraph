//! Check and renew the services whose runtime blocks close proof.
use super::*;

/// Execute precisely the opted-in same-schema deployment, including its own rollback.
fn renew_keeper(binary: &Path, config: &Path) -> Result<(), String> {
    let result = output(
        Command::new(binary)
            .args(["keeper-restart", "--deploy"])
            .arg(config),
        Duration::from_secs(600),
    )?;
    let message = String::from_utf8_lossy(&result.stderr);
    if result.status.success() {
        if !message.is_empty() {
            eprint!("{message}");
        }
        Ok(())
    } else {
        Err(if message.trim().is_empty() {
            format!("keeper-restart --deploy: {}", result.status)
        } else {
            message.trim_end().to_owned()
        })
    }
}

/// Re-read the protected processes for a receipt, including any service lost during renewal.
pub(in crate::host_sync::release) fn pending(
    repo: &Path,
    home: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let dir = unit_dir(home);
    let mut blocked = BTreeMap::new();
    if !dir.join(KEEPER).exists() && !shadow_installed(&dir)? {
        return Ok(blocked);
    }
    let manifest = Manifest::load_from_repo(repo)?;
    let seen = sightings::read(home)?;
    for unit in protected_units(&dir, &seen)? {
        let why = main_pid(&unit).and_then(|pid| {
            if pid == 0 {
                Ok(seen
                    .contains_key(&unit)
                    .then(|| "has no main process".into()))
            } else {
                protected_stale(pid, home, &manifest).map(|stale| stale.map(|(_, why)| why))
            }
        });
        match why {
            Ok(None) => {}
            Ok(Some(why)) | Err(why) => {
                blocked.insert(unit, why);
            }
        }
    }
    if let Some(config) = super::super::rollout::renewal_config(home) {
        match crate::keeper_deploy::pending(&config) {
            Ok(false) => {}
            Ok(true) => {
                blocked
                    .entry(KEEPER.into())
                    .or_insert_with(|| "checked deployment awaits smoke confirmation".into());
            }
            Err(why) => {
                blocked.entry(KEEPER.into()).or_insert(why);
            }
        }
    }
    Ok(blocked)
}

/// Inspect loaded instance PIDs even when systemd does not call them running.
pub(super) fn protected_units(
    dir: &Path,
    seen: &BTreeMap<String, u64>,
) -> Result<BTreeSet<String>, String> {
    let mut units = BTreeSet::new();
    if dir.join(KEEPER).exists() {
        units.insert(KEEPER.into());
    }
    if shadow_installed(dir)? {
        let listed = systemctl(&[
            "list-units",
            "--all",
            "--type=service",
            "--plain",
            "--no-legend",
            "plangraph-state-shadow@*.service",
        ])?;
        units.extend(
            listed
                .lines()
                .filter_map(|line| line.split_whitespace().find(|word| protected(word)))
                .map(str::to_owned),
        );
    }
    units.extend(
        seen.keys()
            .filter(|unit| protected(unit) && installed(dir, unit))
            .cloned(),
    );
    Ok(units)
}

/// The manifest can be installed as a template or as individual instance files.
fn shadow_installed(dir: &Path) -> Result<bool, String> {
    let mut entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    Ok(entries.any(|entry| {
        entry.is_ok_and(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|unit| unit != KEEPER && protected(unit))
        })
    }))
}

/// The rollback image has its own name, and still differs from the installed program.
pub(super) fn protected_stale(
    pid: u32,
    home: &Path,
    manifest: &Manifest,
) -> Result<Option<(String, String)>, String> {
    if let Some((_, why)) = replaced(pid, home, manifest)? {
        return Ok(Some(("plangraph".into(), why)));
    }
    let current = process::execution_matches(pid, &binary_dir(home).join("plangraph"))
        .map_err(|error| format!("cannot compare running and installed plangraph: {error}"))?;
    Ok((!current).then(|| {
        (
            "plangraph".into(),
            "runs another program than the installed plangraph".into(),
        )
    }))
}

impl Sweep<'_> {
    /// Use the checked deployment command and retain its words when renewal is held or rolled back.
    pub(super) fn keeper(
        &mut self,
        config: Option<&Path>,
        allow_renewal: bool,
        previously_stale: bool,
    ) -> Result<(), String> {
        let pid = main_pid(KEEPER)?;
        let stale = if pid == 0 {
            previously_stale.then(|| "has no main process".into())
        } else {
            protected_stale(pid, self.home, &self.manifest)?.map(|(_, why)| why)
        };
        // A killed command can leave its candidate running before confirming smoke.
        let recovering = stale.is_none()
            && config
                .map(crate::keeper_deploy::pending)
                .transpose()?
                .unwrap_or(false);
        let Some(why) = stale
            .or_else(|| recovering.then(|| "checked deployment awaits smoke confirmation".into()))
        else {
            return Ok(());
        };
        self.not_live.insert(KEEPER.into(), why);
        let Some(config) = config.filter(|_| allow_renewal) else {
            return Ok(());
        };
        if pid == 0 && !recovering && !crate::keeper_deploy::pending(config)? {
            return Ok(());
        }
        renew_keeper(&binary_dir(self.home).join("plangraph"), config)?;
        self.not_live.remove(KEEPER);
        self.settle(KEEPER, Some("plangraph"), " after its checked restart")?;
        if let Some(reason) = self.not_live.get(KEEPER) {
            return Err(reason.clone());
        }
        println!("RESTARTED {KEEPER}");
        Ok(())
    }
}
