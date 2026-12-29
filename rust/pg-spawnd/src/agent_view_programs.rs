//! The one table of agent programs: which command line is an agent, which a helper.
use regex::Regex;
use std::sync::OnceLock;

/// The words of one program that serve an agent or manage the program; none of them is one.
struct Program {
    name: &'static str,
    helpers: &'static [&'static str],
    /// Flags whose next word is their value, so it is not taken for a subcommand.
    valued: &'static [&'static str],
    /// The part of an interpreted script's path that names this program.
    package: &'static str,
}

const PROGRAMS: [Program; 5] = [
    Program {
        name: "claude",
        helpers: &[
            "bg-spare",
            "bg-pty-host",
            "daemon",
            "mcp",
            "update",
            "upgrade",
            "doctor",
            "install",
            "config",
            "auth",
            "setup-token",
            "plugin",
            "migrate-installer",
        ],
        valued: &[
            "--model",
            "--permission-mode",
            "--session-id",
            "--settings",
            "--add-dir",
            "--output-format",
            "--input-format",
            "--system-prompt",
            "--append-system-prompt",
            "--mcp-config",
            "--fallback-model",
            "--max-turns",
            "--effort",
            "--name",
            "--allowedTools",
            "--disallowedTools",
        ],
        package: "/@anthropic-ai/claude-code/",
    },
    Program {
        name: "codex",
        helpers: &[
            "app-server",
            "mcp",
            "mcp-server",
            "proxy",
            "login",
            "logout",
            "exec-server",
            "completion",
            "debug",
            "apply",
            "sandbox",
            "features",
            "cloud",
            "app",
        ],
        valued: &[
            "-c",
            "--config",
            "-m",
            "--model",
            "-p",
            "--profile",
            "-s",
            "--sandbox",
            "-a",
            "--ask-for-approval",
            "-C",
            "--cd",
            "-i",
            "--image",
            "--enable",
            "--disable",
            "--add-dir",
        ],
        package: "/@openai/codex/",
    },
    Program {
        name: "opencode",
        helpers: &[
            "serve",
            "web",
            "mcp",
            "auth",
            "upgrade",
            "models",
            "acp",
            "stats",
            "export",
            "import",
            "uninstall",
            "github",
            "debug",
        ],
        valued: &[
            "-m",
            "--model",
            "--port",
            "--hostname",
            "--log-level",
            "--agent",
            "-s",
            "--session",
            "--dir",
            "--format",
        ],
        package: "/opencode-ai/",
    },
    Program {
        name: "gemini",
        helpers: &["mcp", "extensions"],
        valued: &["-m", "--model"],
        package: "/gemini-cli/",
    },
    Program {
        name: "agy",
        helpers: &["mcp", "update", "login"],
        valued: &["-m", "--model"],
        package: "/agy/",
    },
];

/// What the command line of an agent says that may be published.
pub(super) struct Agent {
    pub(super) program: &'static str,
    pub(super) model: Option<String>,
    /// Claude's explicit session ID, used only to join a process to its job.
    pub(super) session: Option<String>,
    /// The program runs as a script of an interpreter, which may start the program itself.
    pub(super) wrapper: bool,
}

/// The last part of a path.
fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The program of an interpreted script, by its package or its own name.
fn scripted(script: &str) -> Option<&'static Program> {
    let name = base(script)
        .trim_end_matches(".js")
        .trim_end_matches(".mjs");
    PROGRAMS
        .iter()
        .find(|program| script.contains(program.package) || name == program.name)
}

/// The agent that the words of a command line start, or `None` for any other process.
pub(super) fn classify(argv: &[String]) -> Option<Agent> {
    // A program that renames itself leaves its whole title in the first word.
    let words: Vec<&str> = match argv {
        [title] => title.split_whitespace().collect(),
        _ => argv.iter().map(String::as_str).collect(),
    };
    let (first, mut rest) = words.split_first()?;
    let wrapper = matches!(base(first), "node" | "bun" | "deno");
    let program = if wrapper {
        let at = rest.iter().position(|word| !word.starts_with('-'))?;
        let program = scripted(rest[at])?;
        rest = &rest[at + 1..];
        program
    } else {
        PROGRAMS.iter().find(|program| {
            base(first) == program.name
                || (program.name == "claude" && first.contains("/claude/versions/"))
        })?
    };
    let mut words = rest.iter().peekable();
    while let Some(&word) = words.next() {
        if matches!(
            word,
            "--version" | "--help" | "--bg-spare" | "--bg-pty-host"
        ) {
            return None;
        }
        if program.name == "claude" && matches!(word, "--resume" | "-r") {
            words.next_if(|value| !value.starts_with('-'));
        } else if program.valued.contains(&word) {
            words.next();
        } else if !word.starts_with('-') {
            if program.helpers.contains(&word) {
                return None;
            }
            break;
        }
    }
    Some(Agent {
        program: program.name,
        model: model(rest),
        session: (program.name == "claude")
            .then(|| claude_session(rest, program.valued))
            .flatten(),
        wrapper,
    })
}

/// Only an explicit UUID identifies a session. A fork starts a different session.
fn claude_session(words: &[&str], valued: &[&str]) -> Option<String> {
    static UUID: OnceLock<Regex> = OnceLock::new();
    let uuid = UUID.get_or_init(|| {
        Regex::new(r"(?i)^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$").expect("session ID shape")
    });
    let (mut explicit, mut resumed, mut fork) = (None, None, false);
    let mut words = words
        .iter()
        .copied()
        .take_while(|&word| word != "--")
        .peekable();
    while let Some(word) = words.next() {
        let (flag, inline) = word
            .split_once('=')
            .map_or((word, None), |(flag, value)| (flag, Some(value)));
        match flag {
            "--session-id" | "--resume" | "-r" => {
                let value = inline
                    .or_else(|| words.next_if(|value| !value.starts_with('-')))
                    .filter(|value| uuid.is_match(value));
                if flag == "--session-id" {
                    explicit = value;
                } else {
                    resumed = value;
                }
            }
            "--fork-session" => fork = true,
            _ if inline.is_none() && valued.contains(&flag) => {
                words.next();
            }
            _ => {}
        }
    }
    explicit.or(resumed.filter(|_| !fork)).map(str::to_owned)
}

/// The model that the flags name, when it has the shape of a model and of nothing else.
fn model(words: &[&str]) -> Option<String> {
    let mut words = words.iter().take_while(|word| **word != "--");
    let mut found = None;
    while let Some(&word) = words.next() {
        let value = match word {
            "--model" | "-m" => words.next().copied(),
            "-c" | "--config" => words.next().and_then(|value| value.strip_prefix("model=")),
            _ => word.strip_prefix("--model="),
        };
        found = value.or(found);
    }
    static SHAPE: OnceLock<Regex> = OnceLock::new();
    let shape = SHAPE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:/\[\]-]{0,63}$").expect("model shape")
    });
    let found = found?.trim_matches(['"', '\'']);
    (shape.is_match(found) && !found.starts_with("sk-")).then(|| found.to_owned())
}

/// The first item key that a text names: nothing else of the text is taken.
pub(super) fn item_key(text: &str) -> Option<&str> {
    static KEY: OnceLock<Regex> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        Regex::new(r"\b[a-z][a-z0-9_.-]{1,19}:[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+\b").expect("key")
    });
    key.find(text).map(|found| found.as_str())
}
