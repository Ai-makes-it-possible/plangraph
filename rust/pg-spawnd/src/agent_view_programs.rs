//! The one table of agent programs: which command line is an agent, which a helper.
use crate::agent_view_projection::{public_role, COORDINATOR, REVIEWER, WRITER};
use std::path::Path;

#[path = "agent_view_arguments.rs"]
mod arguments;
pub(super) use arguments::item_key;
use arguments::{model, sandbox_config};

#[path = "agent_view_orders.rs"]
mod orders;

struct Access {
    flags: &'static [&'static str],
    config_flags: &'static [&'static str],
    read: &'static [&'static str],
    write: &'static [&'static str],
}

impl Access {
    /// Interpret a mode from either a direct option or a configuration override.
    fn role(&self, mode: &str) -> Option<&'static str> {
        if self.read.contains(&mode) {
            Some(REVIEWER)
        } else if self.write.contains(&mode) {
            Some(WRITER)
        } else {
            None
        }
    }

    /// Split ordinary options and Codex's attached short config argument.
    fn option<'a>(&self, word: &'a str) -> (&'a str, Option<&'a str>) {
        if let Some(value) = word
            .strip_prefix("-c")
            .filter(|value| !value.is_empty() && self.config_flags.contains(&"-c"))
        {
            return ("-c", Some(value.strip_prefix('=').unwrap_or(value)));
        }
        word.split_once('=')
            .map_or((word, None), |(flag, value)| (flag, Some(value)))
    }
}

/// The words of one program that serve an agent or manage the program; none of them is one.
struct Program {
    name: &'static str,
    helpers: &'static [&'static str],
    /// Flags whose next word is their value, so it is not taken for a subcommand.
    valued: &'static [&'static str],
    /// The part of an interpreted script's path that names this program.
    package: &'static str,
    commands: &'static [&'static str],
    access: Access,
    write_flags: &'static [&'static str],
    prompt_flags: &'static [&'static str],
    fleet_name: Option<&'static str>,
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
            "--allowedTools",
            "--disallowedTools",
            "--setting-sources",
            "--tools",
            "--resume",
            "-r",
        ],
        package: "/@anthropic-ai/claude-code/",
        commands: &[],
        access: Access {
            flags: &["--permission-mode"],
            config_flags: &[],
            read: &["plan"],
            write: &["acceptEdits", "default", "bypassPermissions", "auto"],
        },
        write_flags: &["--dangerously-skip-permissions"],
        prompt_flags: &[],
        fleet_name: Some("--name"),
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
            "-m",
            "--model",
            "-p",
            "--profile",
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
        commands: &["exec", "e", "resume", "fork"],
        access: Access {
            flags: &["--sandbox", "-s"],
            config_flags: &["-c", "--config"],
            read: &["read-only"],
            write: &["workspace-write", "danger-full-access"],
        },
        write_flags: &["--full-auto", "--dangerously-bypass-approvals-and-sandbox"],
        prompt_flags: &[],
        fleet_name: None,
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
            "-s",
            "--session",
            "--dir",
            "--format",
        ],
        package: "/opencode-ai/",
        commands: &["run"],
        access: Access {
            flags: &["--agent"],
            config_flags: &[],
            read: &["plan", "lean-review"],
            write: &["build"],
        },
        write_flags: &[],
        prompt_flags: &[],
        fleet_name: None,
    },
    Program {
        name: "gemini",
        helpers: &["mcp", "extensions"],
        valued: &[
            "-m",
            "--model",
            "--output-format",
            "-o",
            "--include-directories",
        ],
        package: "/gemini-cli/",
        commands: &[],
        access: Access {
            flags: &["--approval-mode"],
            config_flags: &[],
            read: &["plan"],
            write: &["default", "auto_edit", "yolo"],
        },
        write_flags: &["--yolo", "-y"],
        prompt_flags: &["--prompt", "-p", "--prompt-interactive", "-i"],
        fleet_name: None,
    },
    Program {
        name: "agy",
        helpers: &["mcp", "update", "login"],
        valued: &[
            "-m",
            "--model",
            "--settings",
            "--input-format",
            "--output-format",
        ],
        package: "/agy/",
        commands: &[],
        access: Access {
            flags: &["--mode"],
            config_flags: &[],
            read: &["plan"],
            write: &["accept-edits"],
        },
        write_flags: &[],
        prompt_flags: &["--prompt", "-p"],
        fleet_name: None,
    },
];

/// What the command line of an agent says that may be published.
pub(super) struct Agent {
    pub(super) program: &'static str,
    pub(super) model: Option<String>,
    pub(super) order_role: Option<&'static str>,
    pub(super) mode_role: Option<&'static str>,
    pub(super) fleet_role: Option<&'static str>,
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
pub(super) fn classify(argv: &[String], process: &Path) -> Option<Agent> {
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
    let mut words = rest.iter();
    while let Some(&word) = words.next() {
        if matches!(
            word,
            "--version" | "--help" | "--bg-spare" | "--bg-pty-host"
        ) {
            return None;
        }
        let (flag, joined) = program.access.option(word);
        if program.valued.contains(&flag)
            || program.access.flags.contains(&flag)
            || program.access.config_flags.contains(&flag)
            || program.prompt_flags.contains(&flag)
            || flag == "--prompt-file"
            || program.fleet_name == Some(flag)
        {
            if joined.is_none() {
                words.next();
            }
        } else if !word.starts_with('-') {
            if program.helpers.contains(&word) {
                return None;
            }
            break;
        }
    }
    let (order_role, mode_role, fleet_role) = launch_roles(program, rest, process);
    Some(Agent {
        program: program.name,
        model: model(rest),
        order_role,
        mode_role,
        fleet_role,
        wrapper,
    })
}

/// Read launch options and the first positional prompt, keeping their values distinct.
fn launch_roles(
    program: &Program,
    args: &[&str],
    process: &Path,
) -> (
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
) {
    let mut words = args.iter().copied();
    let mut order = None;
    let mut mode = None;
    let mut config_mode = None;
    let mut fleet = None;
    let mut commands = true;
    let mut positional = false;
    while let Some(word) = words.next() {
        let (flag, equal) = program.access.option(word);
        if flag == "--" {
            if !positional {
                order = order.or_else(|| words.next().and_then(orders::from_prompt));
            }
            break;
        }
        if flag == "--prompt-file" {
            let file = equal.or_else(|| words.next());
            order = order.or_else(|| {
                file.and_then(|file| orders::from_file(&process.join("cwd").join(file)))
            });
        } else if program.prompt_flags.contains(&flag) {
            let prompt = equal.or_else(|| words.next());
            order = order.or_else(|| prompt.and_then(orders::from_prompt));
        } else if program.access.flags.contains(&flag) {
            mode = equal
                .or_else(|| words.next())
                .and_then(|value| program.access.role(value));
        } else if program.access.config_flags.contains(&flag) {
            if let Some(value) = equal.or_else(|| words.next()).and_then(sandbox_config) {
                config_mode = program.access.role(value);
            }
        } else if program.write_flags.contains(&flag) && equal.is_none() {
            mode = Some(WRITER);
        } else if program.fleet_name == Some(flag) {
            fleet = equal.or_else(|| words.next()).and_then(fleet_role);
        } else if program.valued.contains(&flag) {
            if equal.is_none() {
                words.next();
            }
        } else if commands && program.commands.contains(&word) {
            commands = !matches!(word, "resume" | "fork" | "run");
        } else if !positional && !word.starts_with('-') {
            order = order.or_else(|| orders::from_prompt(word));
            positional = true;
            commands = false;
        }
    }
    (
        order.or_else(|| orders::from_file(&process.join("fd/0"))),
        mode.or(config_mode),
        fleet,
    )
}

/// A named Claude fleet session is a coordinator in the absence of another fact.
pub(super) fn fleet_role(name: &str) -> Option<&'static str> {
    let role = pg_worker_core::turn_budget::role(name);
    (role != name && pg_worker_core::turn_budget::safe_name(role)).then_some(COORDINATOR)
}
