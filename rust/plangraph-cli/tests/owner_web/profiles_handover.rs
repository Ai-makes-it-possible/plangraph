use std::path::Path;

const SPEC: &str = include_str!("../../../../docs/specs/WEB-LOGIN-AND-USER-PROFILES.md");

/// What the web server of the hand-over serves a login: by its `map` blocks, where a plain
/// string ignores the case of letters and `~` marks a pattern that does not, and the `if`s of
/// its location of the data files.
fn served(nginx: &str, login: &str, path: &str) -> String {
    let unquoted = |word: &str| word.trim_end_matches(';').trim_matches('"').to_owned();
    let mut values = std::collections::BTreeMap::new();
    for block in nginx.split("map $http_remote_user ").skip(1) {
        let (name, rest) = block.split_once(" {").unwrap();
        let entries = rest.split_once('}').unwrap().0.lines();
        let mut value = String::new();
        for entry in entries.map(|line| line.split('#').next().unwrap().trim()) {
            let Some((key, held)) = entry.split_once(char::is_whitespace) else {
                continue;
            };
            let key = key.trim_matches('"');
            let matches = match key.strip_prefix('~') {
                Some(pattern) => regex::Regex::new(pattern).unwrap().is_match(login),
                None => key.eq_ignore_ascii_case(login),
            };
            if key == "default" || matches {
                value = unquoted(held.trim());
            }
            if key != "default" && matches {
                break;
            }
        }
        values.insert(name.to_owned(), value);
    }
    let location = nginx
        .lines()
        .enumerate()
        .find_map(|(index, line)| {
            let pattern = line.strip_prefix("location ~ ")?.strip_suffix(" {")?;
            regex::Regex::new(pattern)
                .unwrap()
                .is_match(path)
                .then_some(index)
        })
        .unwrap_or_else(|| panic!("no data location for {path}"));
    for line in nginx
        .lines()
        .skip(location + 1)
        .take_while(|line| *line != "}")
    {
        let Some(rest) = line.trim().strip_prefix("if (") else {
            continue;
        };
        let (condition, action) = rest.split_once(')').unwrap();
        let [name, operator, wanted] = condition.split_whitespace().collect::<Vec<_>>()[..] else {
            panic!("{condition}");
        };
        if (values[name] == unquoted(wanted)) != (operator == "=") {
            continue;
        }
        if action.contains("return 403") {
            return "refused".into();
        }
        let folder = action.split_once("/readers/").expect("a rewrite").1;
        let variable = folder.split_once("$uri").unwrap().0;
        return format!("readers/{}", values[variable]);
    }
    "the whole plan".into()
}

#[test]
fn the_hand_over_serves_each_login_its_own_files_and_no_other() {
    let nginx = SPEC.split_once("```nginx").unwrap().1;
    let nginx = nginx.split_once("```").unwrap().0;
    for (login, expected) in [
        ("owner", "the whole plan"),
        ("guest", "readers/guest"),
        ("Guest", "refused"),
        ("OWNER", "refused"),
        ("guests", "refused"),
        ("stranger", "refused"),
        ("", "refused"),
    ] {
        for file in [
            "plan",
            "groups",
            "agents",
            "pull-requests",
            "kg-export",
            "project-progress",
        ] {
            assert_eq!(
                served(nginx, login, &format!("/{file}.json")),
                expected,
                "{login} {file}"
            );
        }
        for file in ["settings", "resource-history", "telemetry", "batches"] {
            let expected = if login == "owner" {
                "the whole plan"
            } else {
                "refused"
            };
            assert_eq!(
                served(nginx, login, &format!("/{file}.json")),
                expected,
                "{login} {file}"
            );
        }
    }
    // A reader may bear the name of a role or of a value of the example.
    for name in ["all", "reader"] {
        let added: String = nginx
            .lines()
            .flat_map(|line| {
                let added = line.contains("guest").then(|| line.replace("guest", name));
                [Some(line.to_owned()), added].into_iter().flatten()
            })
            .map(|line| line + "\n")
            .collect();
        assert_eq!(
            served(&added, name, "/plan.json"),
            format!("readers/{name}")
        );
    }
}

#[test]
fn the_hand_over_asks_the_login_proxy_for_the_save_of_a_profile_and_checks_it() {
    let hand_over = SPEC.split_once("\n## Hand-over").unwrap().1;
    let hand_over = hand_over.split_once("\n## ").unwrap().0;
    let (steps, check) = hand_over.split_once("Live check").unwrap();
    for part in [steps, check] {
        assert!(part.contains("`POST /next/api/profile`"), "{part}");
    }
}

#[test]
fn the_save_of_a_profile_is_declared_and_documented() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let file = root.join("capabilities.d/WEB-LOGIN-AND-USER-PROFILES.toml");
    let declared = std::fs::read_to_string(file).expect("the declaration of the change");
    let declared: toml::Table = toml::from_str(&declared).unwrap();
    let entry = declared["POST /next/api/profile"]["documentation"]
        .as_str()
        .unwrap();
    let (document, section) = entry.split_once('#').unwrap();
    let text = std::fs::read_to_string(root.join(document)).unwrap();
    let found = text
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .any(|title| {
            let anchor = title.to_lowercase().replace(' ', "-").replace(',', "");
            anchor == section
        });
    assert!(found, "{entry}");
}
