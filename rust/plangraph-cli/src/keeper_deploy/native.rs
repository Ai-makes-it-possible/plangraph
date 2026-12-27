//! Keep and verify the live executable when Keeper uses the fixed native launcher.
use super::{checked, Deploy, KEEPER, STEP_LIMIT};
use crate::{atomic, deploy_manifest::stamp::sha256_file};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub(super) struct Native {
    installed: PathBuf,
    image: PathBuf,
    override_file: PathBuf,
    journal: PathBuf,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Previous {
    digest: String,
    command: String,
    previously_restored: bool,
}

impl Native {
    /// Locate the native launcher and the rollback files owned by this deployment.
    pub(super) fn new(deploy: &Deploy) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        Self {
            installed: home.join(".local/bin/plangraph"),
            image: deploy.drop_in.with_extension("before-deploy-program"),
            override_file: deploy
                .drop_in
                .with_file_name("zzzzzzz-keeper-rollback.conf"),
            journal: deploy.drop_in.with_extension("before-deploy-native"),
        }
    }

    /// Copy the running image through procfs before the service can be stopped.
    pub(super) fn save(&self) -> Result<Option<Previous>, String> {
        let launcher = launcher()?;
        let previously_restored = launcher.as_deref() == Some(&self.image);
        if !previously_restored && launcher.as_deref() != Some(&self.installed) {
            remove(&self.journal)?;
            return Ok(None);
        }
        let pid = main_pid()?;
        let proc = PathBuf::from(format!("/proc/{pid}"));
        let exe = proc.join("exe");
        let digest = sha256_file(&exe)?;
        let mut program = File::open(&exe).map_err(|error| error.to_string())?;
        atomic::regular(&self.image).map_err(|error| error.to_string())?;
        atomic::stage_replacement(&self.image, |saved| {
            io::copy(&mut program, saved)?;
            atomic::set_executable(saved)
        })
        .map_err(|error| format!("save running Keeper program: {error}"))?;
        let raw = fs::read(proc.join("cmdline")).map_err(|error| error.to_string())?;
        let args = raw
            .strip_suffix(&[0])
            .ok_or("Keeper process command is unreadable")?;
        let mut args = args.split(|byte| *byte == 0);
        if args.next().is_none_or(|program| program.is_empty()) {
            return Err("Keeper process command is empty".into());
        }
        let previous = Previous {
            digest,
            command: std::iter::once(self.image.as_os_str().as_encoded_bytes())
                .chain(args)
                .map(unit_word)
                .collect::<Vec<_>>()
                .join(" "),
            previously_restored,
        };
        if pid != main_pid()? || sha256_file(&self.image)? != previous.digest {
            return Err("Keeper changed while preserving its running program".into());
        }
        previous.verify()?;
        let bytes = serde_json::to_vec(&previous).map_err(|error| error.to_string())?;
        atomic::write(&self.journal, &bytes).map_err(|error| error.to_string())?;
        Ok(Some(previous))
    }

    /// Read the durable snapshot when recovering an interrupted deployment.
    pub(super) fn recorded(&self) -> Result<Option<Previous>, String> {
        match fs::read(&self.journal) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Read the fixed candidate executable's digest before restart.
    pub(super) fn candidate(&self) -> Result<String, String> {
        sha256_file(&self.installed)
    }

    /// Clear a previous rollback override before choosing the next candidate.
    pub(super) fn clear_override(&self) -> Result<(), String> {
        remove(&self.override_file)
    }

    /// Check that the manager is about to execute the fixed installed path.
    pub(super) fn require_candidate_launcher(&self) -> Result<(), String> {
        self.require_launcher(&self.installed)
    }

    /// Publish only the previous executable and its originally expanded argument list.
    pub(super) fn restore(&self, previous: &Previous, restart: bool) -> Result<(), String> {
        if !restart && !previous.previously_restored {
            return Ok(());
        }
        if sha256_file(&self.image)? != previous.digest {
            return Err("saved Keeper program digest changed".into());
        }
        atomic::write(
            &self.override_file,
            format!("[Service]\nExecStart=\nExecStart=:{}\n", previous.command).as_bytes(),
        )
        .map_err(|error| error.to_string())
    }

    /// Prove the override took effect before asking the manager to roll back.
    pub(super) fn require_rollback_launcher(&self) -> Result<(), String> {
        self.require_launcher(&self.image)
    }

    /// Clear the recovery journal after the drop-in transaction finishes.
    pub(super) fn complete(&self, committed: bool) -> Result<(), String> {
        remove(&self.journal)?;
        if committed {
            remove(&self.image)?;
        }
        Ok(())
    }

    /// Require one known launcher before stopping anything.
    fn require_launcher(&self, expected: &Path) -> Result<(), String> {
        if launcher()?.as_deref() == Some(expected) {
            Ok(())
        } else {
            Err("Keeper unit does not name the expected native launcher".into())
        }
    }
}

impl Previous {
    /// Prove the manager's current native process is the one saved for rollback.
    pub(super) fn verify(&self) -> Result<(), String> {
        verify(&self.digest)
    }

    /// Wait for a Type=simple service to finish exec after the restart was accepted.
    pub(super) fn verify_rollback(&self) -> Result<(), String> {
        let end = Instant::now() + STEP_LIMIT;
        loop {
            match self.verify() {
                Ok(()) => return Ok(()),
                Err(reason) if Instant::now() >= end => return Err(reason),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

/// Verify actual process bytes, including when the path points at a deleted executable.
pub(super) fn verify(digest: &str) -> Result<(), String> {
    if sha256_file(Path::new(&format!("/proc/{}/exe", main_pid()?)))? == digest {
        Ok(())
    } else {
        Err("running Keeper program digest differs from the expected program".into())
    }
}

/// Read the one service launcher resolved by systemd.
fn launcher() -> Result<Option<PathBuf>, String> {
    let value = property("ExecStart")?;
    Ok(value
        .split_once("path=")
        .and_then(|(_, word)| word.split_once(" ;"))
        .map(|(path, _)| PathBuf::from(path)))
}

/// Require a running Keeper process to snapshot or verify.
fn main_pid() -> Result<u32, String> {
    property("MainPID")?
        .trim()
        .parse()
        .ok()
        .filter(|pid| *pid != 0)
        .ok_or_else(|| "Keeper has no main process".into())
}

/// Bound every query of the user manager.
fn property(name: &str) -> Result<String, String> {
    checked(
        Command::new("systemctl").args(["--user", "show", "-p", name, "--value", KEEPER]),
        STEP_LIMIT,
        "read Keeper native launcher",
    )
}

/// Render one exact systemd word, escaping specifiers and nonliteral bytes.
fn unit_word(word: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::from("\"");
    for &byte in word {
        match byte {
            b'%' => out.push_str("%%"),
            b' '..=b'~' if !matches!(byte, b'"' | b'\\') => out.push(char::from(byte)),
            _ => write!(out, "\\x{byte:02x}").expect("write to string"),
        }
    }
    out.push('"');
    out
}

/// Removing an already absent transaction file is safe during retry.
fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
