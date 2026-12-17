//! Command entry points used by the Python-to-Rust bridges.
use super::standalone_agy;
use pg_worker_core::pytest_postgres;

/// Execute a named bridge with its expected arguments and output format.
pub(super) fn dispatch(args: &[String]) -> Option<i32> {
    let command = args.first()?.as_str();
    let rest = &args[1..];
    let result = match (command, rest) {
        ("overflow-fallback-placement", [head, prefix]) => {
            return Some(overflow_fallback_placement(head, prefix));
        }
        ("overflow-placed-base", [head]) => return Some(overflow_placed_base(head)),
        ("postgres-test-source", [path]) => {
            pytest_postgres::read_source(path, std::io::stdin().lock())
                .map(|selects| selects.to_string())
                .map_err(|error| format!("{command}: {error}"))
        }
        ("postgres-tests", [head]) => std::env::current_dir()
            .map_err(|error| error.to_string())
            .and_then(|root| {
                pytest_postgres::inventory(&root, head).map_err(|error| error.to_string())
            })
            .map(|paths| serde_json::json!(paths).to_string()),
        ("review-cleanup-owner", [role, status, cancelled]) => {
            let owner = pg_worker_core::review_completion::cleanup_owner_can_finish(
                role,
                status,
                std::path::Path::new(cancelled),
            );
            return Some(i32::from(!owner));
        }
        ("standalone-agy-command", args) => standalone_agy::run(args)
            .map(|argv| serde_json::json!(argv).to_string())
            .map_err(|error| format!("{command}: {error}")),
        ("windows-ci-commands", []) => pg_worker_core::windows_ci_commands::run(),
        ("windows-watchdog-render", [root, python, destination]) => {
            return Some(match windows_watchdog_render(root, python, destination) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("{command}: {error}");
                    2
                }
            });
        }
        _ => return None,
    };
    Some(match result {
        Ok(output) => {
            println!("{output}");
            0
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    })
}

/// Write a Task Scheduler definition tied to the executable found at install time.
fn windows_watchdog_render(root: &str, python: &str, destination: &str) -> std::io::Result<()> {
    let plangraph = std::env::current_exe()?;
    let template =
        std::fs::read_to_string(std::path::Path::new(root).join("deploy/watchdog/watchdog.xml"))?;
    let xml = render_watchdog(&template, root, python, &plangraph.to_string_lossy());
    let bytes: Vec<_> = std::iter::once(0xfeff)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(destination, bytes)
}

/// Substitute the three install-time paths as XML text in one pass.
fn render_watchdog(template: &str, root: &str, python: &str, plangraph: &str) -> String {
    let tokens = regex::Regex::new("@(?:ROOT|PYTHON|PLANGRAPH)@").expect("valid watchdog tokens");
    tokens
        .replace_all(template, |capture: &regex::Captures<'_>| {
            quick_xml::escape::escape(match &capture[0] {
                "@ROOT@" => root,
                "@PYTHON@" => python,
                _ => plangraph,
            })
            .into_owned()
        })
        .into_owned()
}

/// Return the transferred checkout ref, or the pinned commit if no ref was transferred.
fn overflow_placed_base(head: &str) -> i32 {
    let placement: serde_json::Value = match serde_json::from_reader(std::io::stdin().lock()) {
        Ok(placement) => placement,
        Err(error) => {
            eprintln!("overflow-placed-base: {error}");
            return 2;
        }
    };
    let base = placement["ref"].as_str().filter(|name| !name.is_empty());
    println!("{}", base.unwrap_or(head));
    0
}

/// Make a worker ref for an explicit checkout whose commit needs no local bundle.
fn overflow_fallback_placement(head: &str, prefix: &str) -> i32 {
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        eprintln!("overflow-fallback-placement: invalid checkout head");
        return 2;
    }
    let mut nonce = [0; 16];
    if let Err(error) = getrandom::fill(&mut nonce) {
        eprintln!("overflow-fallback-placement: {error}");
        return 2;
    }
    let reference = format!("{prefix}{:032x}", u128::from_ne_bytes(nonce));
    println!(
        "{}",
        serde_json::json!({"sha": head, "ref": reference, "staged": null})
    );
    0
}

#[cfg(test)]
mod tests {
    /// Both watchdog actions bind a command and a working directory at install time.
    #[test]
    fn windows_watchdog_actions_have_install_time_paths_and_a_two_minute_budget() {
        let template = include_str!("../../../deploy/watchdog/watchdog.xml");
        let rendered = super::render_watchdog(
            template,
            r"C:\repo & fixtures",
            r"C:\Python\python.exe",
            r"C:\installed tools\plangraph.exe",
        );
        assert!(rendered.contains("<ExecutionTimeLimit>PT2M</ExecutionTimeLimit>"));
        assert!(rendered.contains(r"<Command>C:\Python\python.exe</Command>"));
        assert!(rendered.contains(concat!(
            r"<Exec><Command>C:\installed tools\plangraph.exe</Command>",
            "<Arguments>orphan-keepalives --apply</Arguments>",
            r"<WorkingDirectory>C:\repo &amp; fixtures</WorkingDirectory></Exec>"
        )));
        assert!(!rendered.contains("%USERPROFILE%"));
        assert!(!rendered.contains('@'));
    }
}
