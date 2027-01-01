//! Env-file values are never included in diagnostics.
use std::collections::BTreeMap;
use std::path::Path;

pub fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("invalid env line {}", i + 1))?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
            || key.as_bytes()[0].is_ascii_digit()
        {
            // Arbitrary text before the first `=` can be a pasted credential: name only a key
            // that reads as a plain identifier, else give the line number alone.
            return Err(if plain_identifier(key) {
                format!("invalid env key on line {} ({key})", i + 1)
            } else {
                format!("invalid env key on line {}", i + 1)
            });
        }
        if !key.ends_with("_FILE")
            && (["TOKEN", "SECRET", "PASSWORD", "API_KEY"]
                .iter()
                .any(|s| key.contains(s))
                || key.split('_').any(|part| matches!(part, "KEY" | "PAT")))
        {
            return Err(format!("inline secret refused on line {} ({key})", i + 1));
        }
        let value = value.trim();
        let value = if value.starts_with(['\'', '"']) {
            if value.len() < 2 || value.as_bytes().last() != value.as_bytes().first() {
                return Err(format!("unclosed quote on line {} ({key})", i + 1));
            }
            &value[1..value.len() - 1]
        } else {
            value
        };
        if value.contains('\0') {
            return Err(format!("invalid env value on line {} ({key})", i + 1));
        }
        if values.insert(key.into(), value.into()).is_some() {
            return Err(format!("duplicate env key {key} on line {}", i + 1));
        }
    }
    Ok(values)
}

/// A short word of letters, digits and underscores in one case, not starting with a digit: the
/// shape of a variable name, never of an encoded secret (those mix cases and run long).
fn plain_identifier(key: &str) -> bool {
    let bytes = key.as_bytes();
    (1..=48).contains(&bytes.len())
        && !bytes[0].is_ascii_digit()
        && bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        && !(bytes.iter().any(u8::is_ascii_uppercase) && bytes.iter().any(u8::is_ascii_lowercase))
}

pub fn load(
    path: &Path,
    process: impl IntoIterator<Item = (String, String)>,
) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::from([
        ("PG_URL".into(), "http://127.0.0.1:8765".into()),
        ("PG_LEASE_S".into(), "7200".into()),
        ("PG_HEARTBEAT_S".into(), "900".into()),
    ]);
    values.extend(configured(path, process)?);
    Ok(values)
}

/// The lines of a refused file that the reader accepts one by one, for oversight, which has to
/// run to report the refusal.
pub fn load_accepted_lines(
    path: &Path,
    process: impl IntoIterator<Item = (String, String)>,
) -> Result<BTreeMap<String, String>, String> {
    let text = std::fs::read_to_string(path).map_err(|_| "env file unreadable")?;
    let mut values = load(Path::new(""), [])?;
    values.extend(text.lines().filter_map(|line| parse(line).ok()).flatten());
    values.extend(process);
    Ok(values)
}

/// What somebody configured: the env file and the process, without the built-in defaults.
pub fn configured(
    path: &Path,
    process: impl IntoIterator<Item = (String, String)>,
) -> Result<BTreeMap<String, String>, String> {
    let mut values = match std::fs::read_to_string(path) {
        Ok(text) => parse(&text)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(_) => return Err("env file unreadable".into()),
    };
    values.extend(process);
    Ok(values)
}

/// The Keeper settings a child spawner inherits from a command's `configured` ones: the address and
/// the token file's path, made absolute so that a child in another folder reads the same file.
/// Without `PG_URL` there is no Keeper to pass on; with one and no token file nothing may start.
pub fn keeper_settings(
    configured: &BTreeMap<String, String>,
) -> Result<BTreeMap<&'static str, String>, String> {
    let Some(url) = configured.get("PG_URL") else {
        return Ok(BTreeMap::new());
    };
    let token = configured
        .get("PG_TOKEN_FILE")
        .filter(|path| !path.is_empty())
        .ok_or("PG_TOKEN_FILE is required: PG_URL names a Keeper")?;
    let token = std::path::absolute(token).map_or_else(
        |_| token.clone(),
        |path| path.to_string_lossy().into_owned(),
    );
    Ok(BTreeMap::from([
        ("PG_URL", url.clone()),
        ("PG_TOKEN_FILE", token),
    ]))
}

pub(crate) fn default_path() -> Result<std::path::PathBuf, String> {
    if let Some(path) = std::env::var_os("PLANGRAPH_ENV_FILE") {
        return Ok(path.into());
    }
    let home = home_from(std::env::var_os).ok_or("home unavailable")?;
    Ok(std::path::PathBuf::from(home).join(".config/plangraph/plangraph.env"))
}

/// Read the conventional home keys from the same environment as the caller.
pub(crate) fn home_from<T>(get: impl Fn(&'static str) -> Option<T>) -> Option<T> {
    get("HOME").or_else(|| get("USERPROFILE"))
}

/// Load configured values without built-in defaults or unrelated non-Unicode values.
pub fn configured_process() -> Result<BTreeMap<String, String>, String> {
    configured(
        &default_path()?,
        std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?))),
    )
}

/// `plangraph env check [--repo PATH] [--python PATH] [--require NAME[,NAME]]`
///
/// Checks the toolchain pin, the registry interpreter and each required CLI before a
/// check role runs any command. A failure prints `env check failed: <named check>` and
/// exits [`pg_worker_core::env_check::PREFLIGHT_EXIT`]; `--repo` defaults to `.`.
pub fn check_cli(args: &[String]) -> i32 {
    use pg_worker_core::env_check;
    let mut repo = std::path::PathBuf::from(".");
    let mut python = None;
    let mut required: Vec<String> = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--repo" => match words.next() {
                Some(path) => repo = std::path::PathBuf::from(path),
                None => return usage(),
            },
            "--python" => match words.next() {
                Some(path) => python = Some(std::path::PathBuf::from(path)),
                None => return usage(),
            },
            "--require" => match words.next() {
                Some(names) => required.extend(env_check::parse_required([names.as_str()])),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let failures = env_check::run(&repo, python.as_deref(), &required);
    if failures.is_empty() {
        println!("env check ok");
        return 0;
    }
    for failure in failures {
        eprintln!("env check failed: {}", failure.0);
    }
    env_check::PREFLIGHT_EXIT
}

fn usage() -> i32 {
    eprintln!("usage: plangraph env check [--repo PATH] [--python PATH] [--require NAME[,NAME]]");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A credential pasted as a bare line never reaches a diagnostic, padded or not.
    #[test]
    fn a_pasted_credential_line_is_refused_by_line_number_only() {
        for pasted in [
            ("Zx9Qk2Lm".repeat(4) + "=="),
            ("Tq7Wv3Yd".repeat(4) + "="),
            "Abc9Def8=tail".to_owned(),
            "12345secret=x".to_owned(),
            "with space=x".to_owned(),
        ] {
            let error = parse(&format!("GOOD=1\n{pasted}\n")).unwrap_err();
            assert_eq!(error, "invalid env key on line 2", "{pasted}");
        }
        assert_eq!(
            parse("lower=1").unwrap_err(),
            "invalid env key on line 1 (lower)"
        );
    }

    #[test]
    fn a_child_spawner_inherits_the_keeper_the_command_names() {
        let settings = |pairs: &[(&str, &str)]| {
            let process = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string()));
            keeper_settings(&configured(Path::new("/no/env/file"), process).unwrap())
        };
        // No address configured: the child stays local, whatever else is set.
        assert!(settings(&[]).unwrap().is_empty());
        assert!(settings(&[("PG_TOKEN_FILE", "token")]).unwrap().is_empty());
        // A configured address without a token file starts nothing, the built-in one too.
        for url in ["http://keeper:1", "http://127.0.0.1:8765"] {
            let refused = settings(&[("PG_URL", url)]).unwrap_err();
            assert!(refused.contains("PG_TOKEN_FILE"), "{url}: {refused}");
        }
        let both = settings(&[("PG_URL", "http://keeper:1"), ("PG_TOKEN_FILE", "token")]).unwrap();
        assert_eq!(both["PG_URL"], "http://keeper:1");
        assert!(Path::new(&both["PG_TOKEN_FILE"]).is_absolute(), "{both:?}");
    }
}
