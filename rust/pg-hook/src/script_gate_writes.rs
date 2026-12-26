//! Inspect file tools and shell write operands using already-tokenized arguments.
use super::{paths, Call, Rule};
use serde_json::Value;
use std::path::Path;

impl Call {
    /// Record a write to a watched script, or a file destination that could not be resolved.
    pub(super) fn write(&mut self, context: &paths::Context<'_>, file: &str, makes_script: bool) {
        let Some(path) = context.resolve(file) else {
            self.rules.insert(Rule::G1);
            return;
        };
        if !context.watched(&path) || path == Path::new("/dev/null") {
            return;
        }
        let script = makes_script
            || context.in_path(&path)
            || paths::script_suffix(Path::new(file))
            || paths::is_script(&path).unwrap_or(true);
        if script {
            self.rules.insert(Rule::G1);
        }
        self.written.insert(path);
    }
}

/// Read file mutations from modern client inputs, including moves in structured patches.
pub(super) fn check_tool(tool: &str, input: &Value, context: &paths::Context<'_>, call: &mut Call) {
    match tool {
        "Write" | "write" | "Edit" | "edit" | "MultiEdit" | "multiedit" | "NotebookEdit" => {
            let file = ["file_path", "filePath", "notebook_path", "path"]
                .iter()
                .find_map(|key| input[key].as_str());
            let script = ["content", "new_string", "newString", "new_source"]
                .iter()
                .filter_map(|key| input[key].as_str())
                .any(|text| text.starts_with("#!"));
            call.write(context, file.unwrap_or(""), script);
        }
        "apply_patch" => {
            let patch = input
                .as_str()
                .or_else(|| input["patch"].as_str())
                .or_else(|| input["input"].as_str())
                .or_else(|| input["command"].as_str())
                .unwrap_or("");
            let mut targets = patch.lines().peekable();
            let mut found = false;
            while let Some(line) = targets.next() {
                if let Some(file) = [
                    "*** Add File: ",
                    "*** Update File: ",
                    "*** Delete File: ",
                    "*** Move to: ",
                ]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                {
                    found = true;
                    let makes_script = targets.peek().is_some_and(|line| line.starts_with("+#!"));
                    call.write(context, file, makes_script);
                }
            }
            if !found {
                call.rules.insert(Rule::G1);
            }
        }
        _ => {}
    }
}

/// Extract destinations for common shell writers without running their argument parsers.
pub(super) fn check_shell(
    verb: &str,
    args: &[&str],
    here_doc: bool,
    context: &paths::Context<'_>,
    call: &mut Call,
) {
    match verb {
        "tee" => {
            for file in operands(args, "", &[]) {
                call.write(context, file, false);
            }
        }
        "cp" | "mv" | "install" | "scp" | "rsync" => transfer(verb, args, context, call),
        "dd" => {
            for file in args.iter().filter_map(|arg| arg.strip_prefix("of=")) {
                call.write(context, file, false);
            }
        }
        "sed" | "perl" if in_place(args) => {
            let files = operands(args, "ef", &["--expression", "--file"]);
            let explicit = args.iter().any(|arg| {
                arg.starts_with("-e")
                    || arg.starts_with("-f")
                    || arg.starts_with("--expression")
                    || arg.starts_with("--file")
            });
            for file in files
                .into_iter()
                .skip(usize::from(!explicit && verb == "sed"))
            {
                call.write(context, file, false);
            }
        }
        "ssh" if here_doc => {
            call.rules.insert(Rule::G1); // The remote working directory is unknown.
        }
        _ => {}
    }
}

/// Check destination names and the content/execute mode that travels with each source.
fn transfer(verb: &str, args: &[&str], context: &paths::Context<'_>, call: &mut Call) {
    let mut paths = operands(
        args,
        "tmoSg",
        &["--target-directory", "--mode", "--owner", "--group"],
    );
    let explicit = args
        .windows(2)
        .find(|pair| matches!(pair[0], "-t" | "--target-directory"))
        .map(|pair| pair[1])
        .or_else(|| {
            args.iter()
                .find_map(|arg| arg.strip_prefix("--target-directory="))
        });
    let Some(destination) = explicit.or_else(|| paths.pop()) else {
        return;
    };
    if (verb == "scp" || verb == "rsync") && remote(destination) {
        call.rules.insert(Rule::G1);
        return;
    }
    let directory = explicit.is_some()
        || context
            .resolve(destination)
            .is_some_and(|file| file.is_dir());
    for source in paths {
        let source_script = remote(source)
            || context
                .resolve(source)
                .is_none_or(|src| paths::is_script(&src).unwrap_or(true));
        let script = verb == "install" || source_script;
        if directory {
            let name = crate::shell_words::base(source);
            call.write(context, &format!("{destination}/{name}"), script);
        } else {
            call.write(context, destination, script);
        }
    }
}

/// Remote operands cannot be resolved against local watched paths.
fn remote(word: &str) -> bool {
    word.split_once(':')
        .is_some_and(|(host, _)| !host.contains('/'))
}

/// Return positional operands while consuming listed option arguments.
pub(super) fn operands<'a>(args: &[&'a str], takes_value: &str, long: &[&str]) -> Vec<&'a str> {
    let mut files = Vec::new();
    let mut words = args.iter().copied();
    while let Some(arg) = words.next() {
        if arg == "--" {
            files.extend(words);
            break;
        }
        if arg.starts_with("--") {
            if long.contains(&arg) {
                words.next();
            }
        } else if let Some(short) = arg.strip_prefix('-').filter(|short| !short.is_empty()) {
            if let Some((index, flag)) =
                short.char_indices().find(|(_, c)| takes_value.contains(*c))
            {
                if index + flag.len_utf8() == short.len() {
                    words.next();
                }
            }
        } else if arg != "-" {
            files.push(arg);
        }
    }
    files
}

/// Recognize both separate and clustered in-place editing flags.
fn in_place(args: &[&str]) -> bool {
    args.iter().take_while(|arg| **arg != "--").any(|arg| {
        arg.starts_with("--in-place")
            || arg
                .strip_prefix('-')
                .is_some_and(|flags| !flags.starts_with('-') && flags.contains('i'))
    })
}
