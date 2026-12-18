//! Recognize the output modes of supported search commands.

/// Value options from ripgrep 16.0.0's `--help` and `--generate complete-fish`,
/// plus the legacy `--maxdepth` alias confirmed by its option parser.
const RIPGREP_VALUE_OPTIONS: &[(&str, Option<char>)] = &[
    ("after-context", Some('A')),
    ("before-context", Some('B')),
    ("color", None),
    ("colors", None),
    ("context", Some('C')),
    ("context-separator", None),
    ("dfa-size-limit", None),
    ("encoding", Some('E')),
    ("engine", None),
    ("field-context-separator", None),
    ("field-match-separator", None),
    ("file", Some('f')),
    ("generate", None),
    ("glob", Some('g')),
    ("glob-not", Some('G')),
    ("hostname-bin", None),
    ("hyperlink-format", None),
    ("iglob", None),
    ("ignore-file", None),
    ("in", None),
    ("in0", None),
    ("max-bytes", None),
    ("max-columns", Some('M')),
    ("max-count", Some('m')),
    ("max-depth", Some('d')),
    ("max-filesize", None),
    ("maxdepth", None),
    ("path-separator", None),
    ("pre", None),
    ("pre-glob", None),
    ("regex-size-limit", None),
    ("regexp", Some('e')),
    ("replace", Some('r')),
    ("sort", None),
    ("sortr", None),
    ("threads", Some('j')),
    ("type", Some('t')),
    ("type-add", None),
    ("type-clear", None),
    ("type-not", Some('T')),
];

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
            Self::Grep => "efmABCdD".contains(flag),
            Self::Ripgrep => RIPGREP_VALUE_OPTIONS
                .iter()
                .any(|&(_, short)| short == Some(flag)),
            Self::Ag => "ABCgGmpW".contains(flag),
        }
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

    /// Check for a required value. GNU grep and ag also accept getopt_long prefixes.
    fn long_value(self, flag: &str) -> bool {
        let options: &[&str] = match self {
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
            Self::Ripgrep => return RIPGREP_VALUE_OPTIONS.iter().any(|&(long, _)| long == flag),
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
        };
        options.contains(&flag)
            || flag != "color"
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Check all spellings from the versioned inventory against the quiet-mode parser.
    #[test]
    fn ripgrep_value_options_consume_quiet_like_operands() {
        let mut spellings = HashSet::new();
        let mut unconsumed = Vec::new();
        for &(long, short) in RIPGREP_VALUE_OPTIONS {
            for flag in
                std::iter::once(format!("--{long}")).chain(short.map(|flag| format!("-{flag}")))
            {
                assert!(spellings.insert(flag.clone()), "duplicate option {flag}");
                if grep_is_quiet("rg", &[flag.clone(), "-q".into()]) {
                    unconsumed.push(flag.clone());
                }
                let args = [flag, "fixture".into(), "-q".into()];
                assert!(grep_is_quiet("rg", &args), "{} hid the next flag", args[0]);
            }
            if let Some(short) = short {
                assert!(!grep_is_quiet("rg", &[format!("-{short}q")]), "-{short}");
            }
        }
        assert_eq!(
            RIPGREP_VALUE_OPTIONS.len(),
            40,
            "long spellings in ripgrep 16.0.0"
        );
        assert_eq!(spellings.len(), 55, "all value spellings in ripgrep 16.0.0");
        assert!(
            unconsumed.is_empty(),
            "recognized as a quiet flag: {unconsumed:?}"
        );
    }
}
