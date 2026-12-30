//! Resolve fleet D-825 GO references against their documented artefact sources.
use regex::Regex;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Copy)]
enum Kind {
    Decision,
    Question,
    Run,
}

impl Kind {
    /// Admit only complete IDs and keep judge run IDs a single portable path component.
    fn parse(reference: &str) -> Option<Self> {
        static FORM: OnceLock<Regex> = OnceLock::new();
        let form = FORM.get_or_init(|| {
            Regex::new(r"\A(?:D-[0-9]+|OS-[0-9]+|[0-9]{8}-[0-9]{6}-[A-Za-z0-9][A-Za-z0-9._-]*)\z")
                .unwrap()
        });
        form.is_match(reference).then(|| {
            if reference.starts_with("D-") {
                Self::Decision
            } else if reference.starts_with("OS-") {
                Self::Question
            } else {
                Self::Run
            }
        })
    }

    fn sources(self, root: &Path) -> Vec<PathBuf> {
        let routing = configured_path("AUTOOS_ROUTING_DIR");
        match self {
            Self::Decision => configured_path("AUTOOS_DECISIONS_LOG")
                .map(|file| vec![file])
                .or_else(|| {
                    routing.map(|root| {
                        vec![
                            root.join("docs/decisions-log.md"),
                            root.join("DECISIONS.md"),
                        ]
                    })
                })
                .unwrap_or_default(),
            Self::Question => routing
                .map(|root| vec![root.join("QUESTIONS.md"), root.join("ANSWERS.md")])
                .unwrap_or_default(),
            Self::Run => match configured_path("AUTOOS_WORKERS_DIR") {
                Some(workers) => {
                    let agents = workers
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join("agents");
                    vec![workers, agents]
                }
                None => vec![root.join("logs/workers"), root.join("logs/agents")],
            },
        }
    }

    /// Return whether this source contains the ID, or None if the source cannot be read.
    fn lookup(self, source: &Path, reference: &str) -> Result<Option<bool>, String> {
        Ok(match self {
            Self::Decision | Self::Question => {
                let Ok(data) = fs::read(source) else {
                    return Ok(None);
                };
                let text = String::from_utf8_lossy(&data);
                if matches!(self, Self::Decision) {
                    Some(
                        crate::decision_ledger::DecisionLog::parse(&text)?
                            .lines()
                            .any(|line| contains_id(line, reference)),
                    )
                } else {
                    Some(contains_id(&text, reference))
                }
            }
            Self::Run => {
                if fs::read_dir(source).is_err() {
                    return Ok(None);
                }
                let record = source.join(format!("{reference}.json"));
                let session = source.join(reference);
                Some(
                    fs::symlink_metadata(record).is_ok_and(|meta| meta.is_file())
                        || fs::symlink_metadata(session).is_ok_and(|meta| meta.is_dir()),
                )
            }
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Decision => "decision in the routing decisions log",
            Self::Question => "OS item in the routing QUESTIONS.md or ANSWERS.md",
            Self::Run => {
                "worker record for the judge run (logs/workers/<id>.json or logs/agents/<id>/)"
            }
        }
    }
}

fn configured_path(key: &str) -> Option<PathBuf> {
    let path = env::var_os(key)?;
    match path.to_str() {
        Some(text) if text.trim().is_empty() => None,
        Some(text) => Some(PathBuf::from(text.trim())),
        None => Some(PathBuf::from(path)),
    }
}

fn contains_id(text: &str, reference: &str) -> bool {
    let word = |c: char| c == '_' || c.is_alphanumeric();
    text.match_indices(reference).any(|(start, _)| {
        !text[..start].chars().next_back().is_some_and(word)
            && !text[start + reference.len()..]
                .chars()
                .next()
                .is_some_and(word)
    })
}

fn verify(args: &[String]) -> Result<String, String> {
    let Some((command, arguments)) = args.split_first() else {
        return Err(
            "usage: plangraph omniroute-go verify-ref --ref REF --root CHECKOUT [--offline]".into(),
        );
    };
    if command != "verify-ref" {
        return Err(format!("omniroute-go: unknown command {command:?}"));
    }
    let mut tool = "go-gate";
    let mut reference = "";
    let mut root = ".";
    let mut offline = false;
    let mut flags = ("--go", "--go-offline");
    let mut rest = arguments.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        if arg == "--offline" {
            offline = true;
            continue;
        }
        let value = rest
            .next()
            .ok_or_else(|| format!("omniroute-go: expected a value for {arg}"))?;
        match (arg, value) {
            ("--tool", _) => tool = value,
            ("--ref", _) => reference = value,
            ("--root", _) => root = value,
            ("--flag-style", "ps") => flags = ("-Go", "-GoOffline"),
            ("--flag-style", "long") => flags = ("--go", "--go-offline"),
            _ => return Err(format!("omniroute-go: invalid argument {arg}={value:?}")),
        }
    }

    let (flag, offline_flag) = flags;
    let kind = Kind::parse(reference).ok_or_else(|| format!(
        "{tool}: {flag} {reference:?} is not a judge run id (YYYYMMDD-HHMMSS-...), a decision id D-<n> or an OS-<n> item."
    ))?;
    if offline {
        return Ok(format!("GO-OFFLINE: {reference} unverified"));
    }
    if matches!(kind, Kind::Decision) {
        use crate::decision_ledger::{self, Source};
        let environment = crate::env::configured_process()?;
        let home = decision_ledger::home(&environment);
        if decision_ledger::source(&home, &environment)? == Source::Keeper {
            let (client, profile) = decision_ledger::login(&home, &environment)?;
            let proof =
                decision_ledger::read(&client, &format!("?router_decision={reference}"), profile)?;
            if proof["router_decision"] == true {
                return Ok("GO-VERIFIED".into());
            }
            return Err(format!(
                "{tool}: Keeper has no active router or protected-log decision {reference}"
            ));
        }
    }
    let sources = kind.sources(Path::new(root));
    let mut readable = false;
    let mut unreadable = None;
    for source in &sources {
        match kind.lookup(source, reference) {
            Ok(Some(true)) => return Ok("GO-VERIFIED".into()),
            Ok(Some(false)) => readable = true,
            Ok(None) => {}
            Err(reason) => {
                unreadable.get_or_insert(reason);
            }
        }
    }
    let detail = if readable {
        format!("names no {}", kind.name())
    } else {
        format!("has no readable source for a {}", kind.name())
    };
    let searched = sources
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let diagnostic = unreadable.map_or_else(String::new, |reason| format!("\n  {reason}"));
    Err(format!(
        "{tool}: {flag} {reference:?} {detail} (fleet rule D-825).\n  searched: {searched}{diagnostic}\n  If this machine cannot read the approving artefact, pass {offline_flag} to log it as unverified."
    ))
}

/// Verify the named artefact and emit proof that the verifier actually ran.
pub fn run(args: &[String]) -> i32 {
    match verify(args) {
        Ok(proof) => {
            println!("{proof}");
            0
        }
        Err(message) => {
            eprintln!("{message}");
            2
        }
    }
}
