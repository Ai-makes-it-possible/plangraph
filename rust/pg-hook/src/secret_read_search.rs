//! Recognize the output modes of supported search commands.

#[derive(Clone, Copy)]
enum SearchTool {
    Grep,
    Ripgrep,
    Ag,
}

impl SearchTool {
    /// Only grant quiet exceptions to executables with known output semantics.
    fn from_verb(verb: &str) -> Option<Self> {
        match verb {
            "grep" | "egrep" | "fgrep" | "zgrep" | "zegrep" | "zfgrep" => Some(Self::Grep),
            "rg" => Some(Self::Ripgrep),
            "ag" => Some(Self::Ag),
            _ => None,
        }
    }

    /// A flag taking a value consumes the rest of its short cluster or the next word.
    fn short_value(self, flag: char) -> bool {
        match self {
            Self::Grep => "efmABCdD",
            Self::Ripgrep => "efmABCgGtTjMErd",
            Self::Ag => "ABCgGmpW",
        }
        .contains(flag)
    }

    /// Only the listed flags suppress matching lines for this executable.
    fn quiet_short(self, flag: char) -> bool {
        match self {
            Self::Grep => matches!(flag, 'l' | 'L' | 'c' | 'q'),
            Self::Ripgrep => matches!(flag, 'l' | 'c'),
            Self::Ag => matches!(flag, 'l' | 'L' | 'c' | 'g'),
        }
    }

    fn quiet_long(self, flag: &str) -> bool {
        match self {
            Self::Grep => matches!(
                flag,
                "files-with-matches" | "files-without-match" | "count" | "quiet" | "silent"
            ),
            Self::Ripgrep => matches!(
                flag,
                "files-with-matches"
                    | "files-without-match"
                    | "count"
                    | "count-matches"
                    | "files"
                    | "type-list"
            ),
            Self::Ag => matches!(
                flag,
                "files-with-matches"
                    | "files-without-matches"
                    | "count"
                    | "stats-only"
                    | "filename-pattern"
                    | "list-file-types"
            ),
        }
    }

    /// Long options with required separate values. GNU grep and ag also have options
    /// whose optional values are attached to the flag.
    fn long_values(self) -> &'static [&'static str] {
        match self {
            Self::Grep => &[
                "regexp",
                "file",
                "max-count",
                "after-context",
                "before-context",
                "context",
                "binary-files",
                "devices",
                "directories",
                "include",
                "exclude",
                "exclude-dir",
                "exclude-from",
                "label",
                "group-separator",
            ],
            Self::Ripgrep => &[
                "regexp",
                "file",
                "max-count",
                "after-context",
                "before-context",
                "context",
                "glob",
                "glob-not",
                "type",
                "type-not",
                "replace",
                "threads",
                "pre",
                "pre-glob",
                "dfa-size-limit",
                "encoding",
                "engine",
                "regex-size-limit",
                "iglob",
                "ignore-file",
                "in",
                "max-bytes",
                "max-depth",
                "max-filesize",
                "type-add",
                "type-clear",
                "color",
                "colors",
                "context-separator",
                "field-context-separator",
                "field-match-separator",
                "hostname-bin",
                "hyperlink-format",
                "max-columns",
                "path-separator",
                "sort",
                "sortr",
                "generate",
            ],
            Self::Ag => &[
                "ackmate-dir-filter",
                "color-line-number",
                "color-match",
                "color-path",
                "depth",
                "filename-pattern",
                "file-search-regex",
                "ignore",
                "ignore-dir",
                "max-count",
                "pager",
                "path-to-ignore",
                "width",
                "workers",
            ],
        }
    }

    /// GNU grep and ag accept getopt_long prefixes. A possible value owns its next word.
    fn long_value(self, flag: &str) -> bool {
        let options = self.long_values();
        options.contains(&flag)
            || !matches!(self, Self::Ripgrep)
                && flag != "color"
                && !self.quiet_long(flag)
                && options.iter().any(|name| name.starts_with(flag))
    }
}

/// Skip values before interpreting option flags as output modes.
pub(super) fn grep_is_quiet(verb: &str, args: &[String]) -> bool {
    let Some(tool) = SearchTool::from_verb(verb) else {
        return false;
    };
    let ripgrep = matches!(tool, SearchTool::Ripgrep);
    let (mut quiet, mut silent, mut index) = (false, false, 0);
    while let Some(arg) = args.get(index) {
        index += 1;
        if arg == "--" {
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, attached) = long
                .split_once('=')
                .map_or((long, None), |(name, value)| (name, Some(value)));
            let takes_value = tool.long_value(name);
            if attached.is_none() && takes_value {
                index += 1;
            }
            match name {
                // Turning JSON off later restores ordinary matching, not the earlier mode.
                "json" if ripgrep && attached.is_none() => quiet = false,
                "quiet" if ripgrep && attached.is_none() => silent = true,
                _ => quiet |= tool.quiet_long(name) && (attached.is_none() || takes_value),
            }
        } else if let Some(short) = arg.strip_prefix('-') {
            let mut cluster = short.chars();
            while let Some(flag) = cluster.next() {
                quiet |= tool.quiet_short(flag);
                silent |= ripgrep && flag == 'q';
                if tool.short_value(flag) {
                    if cluster.as_str().is_empty() {
                        // ag's short context options put a non-numeric operand back.
                        if !matches!(tool, SearchTool::Ag)
                            || !matches!(flag, 'A' | 'B' | 'C')
                            || args
                                .get(index)
                                .is_some_and(|value| value.parse::<i64>().is_ok())
                        {
                            index += 1;
                        }
                    }
                    break;
                }
            }
        }
    }
    quiet || silent
}
