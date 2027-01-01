//! Which Windows drive holds the disk of a WSL mount or of `/`: found from evidence (the disk file a
//! profile names, the registry entry of the distribution, the free space that shrinks when the
//! disk is written to) and never from what a mount or a comment is called.
use std::path::Path;

/// The letter of a Windows path such as `H:\WSL\Ubuntu` or `\\?\H:\WSL\Ubuntu`, in lower case.
pub fn path_letter(windows_path: &str) -> Option<char> {
    let path = windows_path.trim().trim_start_matches(r"\\?\");
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_lowercase())
        }
        _ => None,
    }
}

/// The drive of the distribution `distro` in the text of `reg query <Lxss key> /s`: the letter of
/// its `BasePath`. Other distributions, including ones on other drives, are ignored.
pub fn registry_letter(reg_output: &str, distro: &str) -> Option<char> {
    let mut found = None;
    let (mut base, mut name) = (None, None);
    let mut close = |base: &mut Option<char>, name: &mut Option<String>| {
        if name.as_deref() == Some(distro) && base.is_some() {
            found = *base;
        }
        *base = None;
        *name = None;
    };
    for line in reg_output.lines().map(str::trim) {
        if line.starts_with("HKEY_") {
            close(&mut base, &mut name);
        } else if let Some((key, rest)) = line.split_once("REG_SZ") {
            match key.trim() {
                "BasePath" => base = path_letter(rest),
                "DistributionName" => name = Some(rest.trim().to_owned()),
                _ => {}
            }
        }
    }
    close(&mut base, &mut name);
    found
}

/// The one drive whose free bytes fell by at least half of `written` between the two readings
/// while every other fell by less than a quarter of it; `None` when the evidence is not that clear.
pub fn shrunk_letter(before: &[(char, u64)], after: &[(char, u64)], written: u64) -> Option<char> {
    let fall = |letter: char, free: u64| {
        let then = after.iter().find(|(l, _)| *l == letter)?.1;
        Some(free.saturating_sub(then))
    };
    let big: Vec<char> = before
        .iter()
        .filter(|&&(l, free)| fall(l, free).is_some_and(|fell| fell >= written / 2))
        .map(|&(l, _)| l)
        .collect();
    let quiet = before
        .iter()
        .filter(|(l, _)| !big.contains(l))
        .all(|&(l, free)| fall(l, free).is_some_and(|fell| fell < written / 4));
    match big.as_slice() {
        [only] if quiet => Some(*only),
        _ => None,
    }
}

/// What a profile says about the Windows drive of a disk: the letter of its `vhdx` file.
pub fn declared_letter(vhdx: Option<&str>) -> Option<char> {
    vhdx.and_then(path_letter)
}

#[cfg(target_os = "linux")]
pub use live::{probe_letter, root_letter};

#[cfg(target_os = "linux")]
mod live {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    const REG: &str = "/mnt/c/Windows/System32/reg.exe";
    const LXSS: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss";
    /// Enough to move the free space of the drive behind a growing disk file.
    const PROBE_BYTES: u64 = 256 << 20;

    /// The distribution's own name: `WSL_DISTRO_NAME`, else the host part of `wslpath -w /`.
    fn distro() -> Option<String> {
        if let Some(name) = std::env::var("WSL_DISTRO_NAME")
            .ok()
            .filter(|n| !n.is_empty())
        {
            return Some(name);
        }
        let out = Command::new("wslpath").args(["-w", "/"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let tail = text.trim().trim_start_matches('\\');
        let tail = tail
            .strip_prefix("wsl.localhost\\")
            .or(tail.strip_prefix("wsl$\\"))?;
        tail.split('\\').next().map(str::to_owned)
    }

    /// The Windows drive of this distribution from the registry, asked through every interop
    /// socket in turn (a login over ssh has none set), each for at most 20 seconds.
    pub fn root_letter() -> Option<char> {
        let distro = distro()?;
        let mut sockets: Vec<_> = std::fs::read_dir("/run/WSL")
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().ends_with("_interop"))
            .collect();
        sockets.sort();
        sockets.into_iter().find_map(|socket| {
            let out = Command::new("timeout")
                .args(["20", REG, "query", LXSS, "/s"])
                .env("WSL_INTEROP", socket)
                .current_dir("/mnt/c/Windows")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            registry_letter(
                &String::from_utf8_lossy(&out.stdout).replace('\r', ""),
                &distro,
            )
        })
    }

    /// Write a file into `dir` and see which Windows drive loses that much free space; `free`
    /// reads the free bytes of a drive letter. The file is removed again. `None` when no drive
    /// clearly lost it (the disk file already had the room, or something else wrote meanwhile).
    pub fn probe_letter(
        dir: &Path,
        letters: &[char],
        free: &dyn Fn(char) -> Option<u64>,
    ) -> Option<char> {
        let read = || -> Vec<(char, u64)> {
            letters
                .iter()
                .filter_map(|&l| Some((l, free(l)?)))
                .collect()
        };
        let path = dir.join(format!(".plangraph-backing-{}", std::process::id()));
        let before = read();
        let mut file = std::fs::File::create_new(&path).ok()?;
        let chunk = vec![0xa5_u8; 1 << 20];
        let done = (0..PROBE_BYTES >> 20)
            .try_for_each(|_| file.write_all(&chunk))
            .and_then(|()| file.sync_all());
        let after = read();
        drop(file);
        let _ = std::fs::remove_file(&path);
        done.ok()?;
        shrunk_letter(&before, &after, PROBE_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REG_TEXT: &str = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Lxss\\{a}\r\n    BasePath    REG_SZ    C:\\ci-wsl$DISTRO\r\n    DistributionName    REG_SZ    cic58b41f6\r\n\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Lxss\\{b}\r\n    BasePath    REG_SZ    \\\\?\\H:\\DockerDesktop\\main\r\n    DistributionName    REG_SZ    docker-desktop\r\n\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Lxss\\{c}\r\n    DistributionName    REG_SZ    Ubuntu\r\n    BasePath    REG_SZ    H:\\WSL\\Ubuntu\r\n";

    #[test]
    fn the_registry_names_the_drive_of_the_distribution_never_c_by_default() {
        let text = REG_TEXT.replace('\r', "");
        assert_eq!(registry_letter(&text, "Ubuntu"), Some('h'));
        assert_eq!(registry_letter(&text, "docker-desktop"), Some('h'));
        assert_eq!(registry_letter(&text, "cic58b41f6"), Some('c'));
        assert_eq!(registry_letter(&text, "Debian"), None);
        assert_eq!(registry_letter("", "Ubuntu"), None);
        let tower = "HKEY_X\\{a}\n    BasePath    REG_SZ    D:\\WSL-dev\\Ubuntu-24.04\n    DistributionName    REG_SZ    Ubuntu-24.04\n";
        assert_eq!(registry_letter(tower, "Ubuntu-24.04"), Some('d'));
    }

    #[test]
    fn a_disk_file_names_its_drive_and_a_bad_path_names_none() {
        assert_eq!(declared_letter(Some(r"E:\WSL\pgwork.vhdx")), Some('e'));
        assert_eq!(declared_letter(Some("relative.vhdx")), None);
        assert_eq!(declared_letter(None), None);
    }

    #[test]
    fn only_one_clear_fall_names_a_drive() {
        let mib = 1 << 20;
        let before = [('c', 100 * mib), ('d', 900 * mib), ('e', 500 * mib)];
        let wrote = 256 * mib;
        let after = |c, d, e| [('c', c), ('d', d), ('e', e)];
        let fell = |letter: char, by: u64| {
            let mut now = [100 * mib, 900 * mib, 500 * mib];
            now[(letter as u8 - b'c') as usize] -= by;
            after(now[0], now[1], now[2])
        };
        assert_eq!(
            shrunk_letter(&before, &fell('d', 250 * mib), wrote),
            Some('d')
        );
        assert_eq!(shrunk_letter(&before, &fell('d', 100 * mib), wrote), None);
        let mut both = fell('d', 250 * mib);
        both[2].1 -= 200 * mib;
        assert_eq!(shrunk_letter(&before, &both, wrote), None);
        let mut noisy = fell('e', 250 * mib);
        noisy[0].1 -= 90 * mib;
        assert_eq!(shrunk_letter(&before, &noisy, wrote), None);
        assert_eq!(shrunk_letter(&before, &before, wrote), None);
    }
}
