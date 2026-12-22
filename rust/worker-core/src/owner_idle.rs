//! The owner-presence probe: one long-lived Windows PowerShell child that prints the time since
//! the last keyboard or mouse input, restarted with backoff whenever it cannot be trusted.
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Prints `idle_ms=<ms> session=<own> console=<console>` every 5 s until its stdout closes.
const SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
Add-Type -Namespace Plangraph -Name Owner -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)] public struct LastInput { public uint cbSize; public uint dwTime; }
[DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LastInput info);
[DllImport("kernel32.dll")] public static extern uint WTSGetActiveConsoleSessionId();
public static uint IdleMilliseconds() {
  LastInput info = new LastInput();
  info.cbSize = (uint)Marshal.SizeOf(info);
  if (!GetLastInputInfo(ref info)) throw new System.ComponentModel.Win32Exception();
  return unchecked((uint)Environment.TickCount - info.dwTime);
}
'@
$session = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
try {
  while ($true) {
    $line = 'idle_ms={0} session={1} console={2}' -f [Plangraph.Owner]::IdleMilliseconds(), $session, [Plangraph.Owner]::WTSGetActiveConsoleSessionId()
    [Console]::Out.WriteLine($line)
    [Console]::Out.Flush()
    Start-Sleep -Seconds 5
  }
} catch { exit 1 }
"#;

/// Idle seconds from one probe line. Only the console session sees the owner's input, and
/// session 0 never gets any, so both are refused.
pub fn parse_sample(line: &str) -> Result<u64, String> {
    let mut fields = line.split_whitespace();
    let mut field = |key: &str| {
        fields
            .next()
            .and_then(|field| field.strip_prefix(key))
            .and_then(|value| value.parse::<u64>().ok())
    };
    let parsed = (field("idle_ms="), field("session="), field("console="));
    let ((Some(idle_ms), Some(session), Some(console)), None) = (parsed, fields.next()) else {
        let shown: String = line.chars().take(80).collect();
        return Err(format!("parse_error line={shown:?}"));
    };
    if session != console || session == 0 {
        return Err(format!(
            "session_mismatch session={session} console={console}"
        ));
    }
    Ok(idle_ms / 1000)
}

struct Running {
    child: Child,
    lines: Receiver<String>,
    heard: Duration,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Probe {
    program: PathBuf,
    args: Vec<String>,
    running: Option<Running>,
    retry_at: Duration,
    backoff: Duration,
}

impl Probe {
    /// The Windows probe through `program`, normally `wsl::windows_powershell()`.
    pub fn powershell(program: PathBuf) -> Self {
        let args = ["-NoProfile", "-NonInteractive", "-Command", SCRIPT];
        Self::new(program, args.map(str::to_owned).to_vec())
    }

    pub fn new(program: PathBuf, args: Vec<String>) -> Self {
        Self {
            program,
            args,
            running: None,
            retry_at: Duration::ZERO,
            backoff: Duration::ZERO,
        }
    }

    /// Start the child when due and return what it said since the last call, without blocking.
    pub fn poll(&mut self, now: Duration) -> Vec<Result<u64, String>> {
        let mut samples = Vec::new();
        if self.running.is_none() {
            if now < self.retry_at {
                return samples;
            }
            match self.spawn(now) {
                Ok(running) => self.running = Some(running),
                Err(error) => {
                    self.back_off(now);
                    return vec![Err(format!("probe_spawn {error}"))];
                }
            }
        }
        while let Some(running) = self.running.as_mut() {
            let failure = match running.lines.try_recv() {
                Ok(line) if line.trim().is_empty() => continue,
                Ok(line) => {
                    running.heard = now;
                    match parse_sample(line.trim()) {
                        Ok(idle) => {
                            self.backoff = Duration::ZERO;
                            samples.push(Ok(idle));
                            continue;
                        }
                        Err(reason) => reason,
                    }
                }
                Err(TryRecvError::Disconnected) => "probe_exit".into(),
                Err(TryRecvError::Empty)
                    if now.saturating_sub(running.heard) >= crate::cpu_budget::SAMPLE_TIMEOUT =>
                {
                    "probe_silent".into()
                }
                Err(TryRecvError::Empty) => break,
            };
            samples.push(Err(failure));
            self.back_off(now);
        }
        samples
    }

    /// Drop the child and whatever it buffered; the next poll starts a new one.
    pub fn restart(&mut self) {
        self.running = None;
    }

    /// Stop the child and wait twice as long before the next one.
    fn back_off(&mut self, now: Duration) {
        self.running = None;
        self.backoff = (self.backoff * 2).clamp(Duration::from_secs(1), MAX_BACKOFF);
        self.retry_at = now + self.backoff;
    }

    fn spawn(&self, now: Duration) -> std::io::Result<Running> {
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdout = child.stdout.take().expect("piped stdout");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).split(b'\n') {
                let Ok(line) = line else { break };
                let line = String::from_utf8_lossy(&line).into_owned();
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Running {
            child,
            lines,
            heard: now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_is_valid_only_from_the_console_session() {
        assert_eq!(
            parse_sample("idle_ms=1800999 session=1 console=1"),
            Ok(1800)
        );
        for line in [
            "idle_ms=5 session=2 console=1",
            "idle_ms=5 session=0 console=0",
        ] {
            let error = parse_sample(line).unwrap_err();
            assert!(error.starts_with("session_mismatch"), "{error}");
        }
        for line in [
            "",
            "idle_ms=-1 session=1 console=1",
            "idle_ms=5 session=1",
            "session=1 idle_ms=5 console=1",
            "idle_ms=5 session=1 console=1 more",
            "Add-Type : cannot add type",
        ] {
            let error = parse_sample(line).unwrap_err();
            assert!(error.starts_with("parse_error"), "{line}: {error}");
        }
    }

    /// Poll at a fixed fixture time until the child has produced something.
    #[cfg(unix)]
    fn wait(probe: &mut Probe, now: u64) -> Vec<Result<u64, String>> {
        for _ in 0..500 {
            let samples = probe.poll(Duration::from_secs(now));
            if !samples.is_empty() {
                return samples;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the fixture probe said nothing");
    }

    #[cfg(unix)]
    fn fixture(script: &str) -> Probe {
        Probe::new("/bin/sh".into(), vec!["-c".into(), script.into()])
    }

    #[cfg(unix)]
    #[test]
    fn an_exited_probe_is_reported_and_restarted_after_a_growing_backoff() {
        let mut probe = fixture("exit 0");
        assert_eq!(wait(&mut probe, 0), [Err("probe_exit".to_owned())]);
        assert!(probe.poll(Duration::ZERO).is_empty(), "backing off");
        assert_eq!(wait(&mut probe, 1), [Err("probe_exit".to_owned())]);
        assert!(probe.poll(Duration::from_secs(2)).is_empty());
        assert_eq!(probe.retry_at, Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn twenty_silent_seconds_replace_the_child() {
        let mut probe =
            fixture("echo 'idle_ms=7000 session=1 console=1'; printf '\\r\\n'; exec sleep 30");
        assert_eq!(wait(&mut probe, 0), [Ok(7)]);
        assert!(probe.poll(Duration::from_secs(19)).is_empty());
        assert_eq!(
            probe.poll(Duration::from_secs(20)),
            [Err("probe_silent".to_owned())]
        );
        assert!(probe.running.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_wrong_session_replaces_the_child_and_a_missing_program_is_named() {
        let mut probe = fixture("echo 'idle_ms=1 session=3 console=1'; exec sleep 30");
        let samples = wait(&mut probe, 0);
        assert_eq!(
            samples,
            [Err("session_mismatch session=3 console=1".to_owned())]
        );
        assert!(probe.running.is_none());
        let mut absent = Probe::powershell("/nonexistent/powershell.exe".into());
        let samples = absent.poll(Duration::ZERO);
        assert!(samples[0].as_ref().unwrap_err().starts_with("probe_spawn"));
    }
}
