use super::*;
use sha2::{Digest, Sha256};

/// Check the exact distributions referenced by the rendered page.
#[test]
fn vendored_libraries_have_the_pinned_digests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (library, size, digest) in [
        (
            &GRAPH_LIBRARIES[0],
            435_328,
            "9c2a3bf2592e0b14a1f7bec07c03a54f16dedf32af9cd0af155c716aa6c87bc3",
        ),
        (
            &GRAPH_LIBRARIES[1],
            1_606_238,
            "b0745abd7f23cd91690a1587e377edbe19fd7233c783300290936720546216d4",
        ),
    ] {
        let bytes = fs::read(root.join(library.file_source)).unwrap();
        assert_eq!(bytes.len(), size);
        assert_eq!(format!("{:x}", Sha256::digest(bytes)), digest);
    }
    for library in GRAPH_LIBRARIES {
        assert!(
            fs::symlink_metadata(root.join(library.licence_source))
                .is_ok_and(|metadata| metadata.is_file()),
            "expected a regular licence file at {}",
            library.licence_source
        );
    }
}

/// Populate the same private export and served directory used by the unit.
fn fixture(root: &Path) -> Config {
    use std::collections::BTreeMap;
    let path = |rel| root.join(rel).display().to_string();
    let cfg = Config::read(&BTreeMap::from([
        ("PLANGRAPH_OUT".into(), path("out")),
        ("PLANGRAPH_LIVE_TREE".into(), path("live")),
        ("PLANGRAPH_STATE".into(), path("private/state.json")),
        ("PLANGRAPH_REPO".into(), "owner/repo".into()),
        ("PLANGRAPH_GH_TOKEN_FILE".into(), path("token")),
    ]))
    .unwrap();
    fs::create_dir(&cfg.out).unwrap();
    for library in GRAPH_LIBRARIES {
        for (source, name) in library.files() {
            let original = cfg.export().join(source);
            fs::create_dir_all(original.parent().unwrap()).unwrap();
            fs::write(original, name).unwrap();
        }
    }
    cfg
}

/// Exercise default-off, valid local rewrites, fallback and rejection through publication.
#[test]
fn publish_copies_assets_and_preserves_the_page_inode() {
    let root = tempfile::tempdir().unwrap();
    let cfg = fixture(root.path());
    let input = root.path().join("staged.html");
    let served = cfg.out.join("plan-cdn.html");
    let tags =
        GRAPH_LIBRARIES.map(|library| format!(r#"<script defer src="{}"></script>"#, library.url));
    let snapshot = format!(
        r#"<script type="application/json">{{"title":"{}"}}</script>"#,
        GRAPH_LIBRARIES[0].url
    );
    let page = format!("<html><head>{}{}</head>{snapshot}</html>", tags[0], tags[1]);
    fs::write(&input, &page).unwrap();
    fs::write(&served, "previous bytes").unwrap();
    let existing = fs::File::open(&served).unwrap();

    assert_eq!(publish(&cfg, &input, false).unwrap(), None);
    assert_eq!(fs::read_to_string(&served).unwrap(), page);
    assert!(!cfg.out.join("lib").exists());

    assert_eq!(publish(&cfg, &input, true).unwrap(), None);
    let text = fs::read_to_string(&served).unwrap();
    for library in GRAPH_LIBRARIES {
        let hash = format!("{:x}", Sha256::digest(library.file.as_bytes()));
        assert!(text.contains(&format!("lib/{}?v={}", library.file, &hash[..12])));
        for file in [library.file, library.licence] {
            assert_eq!(
                fs::read_to_string(cfg.out.join("lib").join(file)).unwrap(),
                file
            );
        }
    }
    assert!(text.contains(&snapshot));
    use std::io::Read;
    let mut original = String::new();
    (&existing).read_to_string(&mut original).unwrap();
    assert_eq!(original, text);

    let duplicate = page.replace("</head>", &format!("{}</head>", tags[0]));
    fs::write(&input, &duplicate).unwrap();
    assert!(publish(&cfg, &input, true).unwrap().is_some());
    assert_eq!(fs::read_to_string(&served).unwrap(), duplicate);
    for invalid in ["", "<html>interrupted render"] {
        fs::write(&input, invalid).unwrap();
        assert!(publish(&cfg, &input, true).is_err());
        assert_eq!(fs::read_to_string(&served).unwrap(), duplicate);
    }
}

/// A missing elk source leaves the served page and all published assets intact.
#[test]
fn publish_preserves_served_files_when_elk_source_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let cfg = fixture(root.path());
    let input = root.path().join("staged.html");
    let served = cfg.out.join("plan-cdn.html");
    let lib = cfg.out.join("lib");
    let tags = GRAPH_LIBRARIES.map(|library| library.cdn_tag()).join("");
    fs::write(&input, format!("<html><head>{tags}</head></html>")).unwrap();
    fs::write(&served, "previous page").unwrap();
    fs::create_dir(&lib).unwrap();
    let mut previous = Vec::new();
    for library in GRAPH_LIBRARIES {
        for (_, name) in library.files() {
            let path = lib.join(name);
            let bytes = format!("previous bytes for {name}");
            fs::write(&path, &bytes).unwrap();
            previous.push((path, bytes));
        }
    }
    fs::remove_file(cfg.export().join(GRAPH_LIBRARIES[1].file_source)).unwrap();

    assert_eq!(
        publish(&cfg, &input, true).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(fs::read_to_string(&served).unwrap(), "previous page");
    for (path, bytes) in previous {
        assert_eq!(fs::read_to_string(path).unwrap(), bytes);
    }
}

/// Refuse symlinks at each protected path and leave the served bytes intact.
#[cfg(unix)]
#[test]
fn publish_refuses_symlinked_library_directory_asset_and_page() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let cfg = fixture(root.path());
    let input = root.path().join("staged.html");
    let served = cfg.out.join("plan-cdn.html");
    let lib = cfg.out.join("lib");
    let export = cfg.export();
    fs::write(
        &input,
        format!(
            "<html><head>{}</head></html>",
            GRAPH_LIBRARIES
                .map(|library| format!(r#"<script defer src="{}"></script>"#, library.url))
                .join("")
        ),
    )
    .unwrap();
    symlink(&export, &lib).unwrap();
    assert!(publish(&cfg, &input, true)
        .unwrap_err()
        .to_string()
        .contains("regular directory"));
    assert!(publish(&cfg, &input, false).is_ok());
    let previous = fs::read(&served).unwrap();
    fs::remove_file(&lib).unwrap();
    let library = &GRAPH_LIBRARIES[0];
    let asset = export.join(library.file_source);
    fs::remove_file(&asset).unwrap();
    symlink(export.join(library.licence_source), &asset).unwrap();
    assert!(publish(&cfg, &input, true)
        .unwrap_err()
        .to_string()
        .contains("regular file"));
    assert_eq!(fs::read(&served).unwrap(), previous);
    fs::remove_file(&asset).unwrap();
    fs::write(asset, "asset").unwrap();
    let target = root.path().join("page-target");
    fs::rename(&served, &target).unwrap();
    symlink(&target, &served).unwrap();
    for local in [false, true] {
        assert!(publish(&cfg, &input, local).is_err());
        assert_eq!(fs::read(&target).unwrap(), previous);
    }
}

/// Ask a real nginx for every location of the example.
#[cfg(unix)]
#[path = "deploy_nginx_tests.rs"]
mod deploy_nginx;

/// Check the shipped render units, their examples and the deploy guide.
#[path = "deploy_units_tests.rs"]
mod deploy_units;

const PLAN_NGINX: &str = include_str!("../../../../deploy/nginx/plan-page.conf.example");
const LOGIN: &str = r#"auth_basic "plangraph";"#;
const QUOTES: [char; 2] = ['"', '\''];

/// One `location`: its header, its own directives and whether it opens a block inside.
#[derive(Default)]
struct Location {
    header: String,
    own: Vec<String>,
    nested: bool,
}

impl Location {
    /// Whether the location does nothing but send the visitor elsewhere.
    fn only_redirects(&self) -> bool {
        let redirect = |directive: &String| directive.starts_with("return 301 ");
        !self.nested
            && self.own.iter().any(redirect)
            && (self.own.iter()).all(|d| redirect(d) || d == "absolute_redirect off")
    }
}

/// A line without its comment: a `#` where a word would start, outside quotes.
fn uncommented(line: &str) -> &str {
    let (mut quote, mut escaped, mut starts) = (None, false, true);
    for (at, c) in line.char_indices() {
        if escaped || c == '\\' {
            (escaped, starts) = (!escaped, false);
            continue;
        }
        if let Some(open) = quote {
            quote = (c != open).then_some(open);
        } else if starts && c == '#' {
            return &line[..at];
        } else if starts && QUOTES.contains(&c) {
            quote = Some(c);
        }
        starts = quote.is_none() && (c.is_whitespace() || ";{}".contains(c));
    }
    line
}

/// The configuration without comments, its words one space apart.
fn nginx_code(config: &str) -> String {
    config
        .lines()
        .map(|line| {
            let words: Vec<_> = uncommented(line).split_whitespace().collect();
            words.join(" ") + "\n"
        })
        .collect()
}

/// Cut the code at `;`, `{` and `}`: each statement with the character that ends it.
fn statements(code: &str) -> impl Iterator<Item = (&str, char)> {
    code.split_inclusive([';', '{', '}']).filter_map(|piece| {
        let end = piece.chars().last().filter(|c| ";{}".contains(*c))?;
        Some((piece[..piece.len() - 1].trim(), end))
    })
}

/// Every `location` of the configuration, in file order.
fn plan_locations(config: &str) -> Vec<Location> {
    let code = nginx_code(config);
    let mut found: Vec<Location> = Vec::new();
    let mut open: Vec<Option<usize>> = Vec::new();
    for (text, end) in statements(&code) {
        match end {
            '{' => {
                if let Some(outer) = open.iter().rev().find_map(|block| *block) {
                    found[outer].nested = true;
                }
                let header = text.split_once(char::is_whitespace);
                open.push(
                    header
                        .filter(|(name, _)| *name == "location")
                        .map(|(_, rest)| {
                            found.push(Location {
                                header: rest.trim().into(),
                                ..Location::default()
                            });
                            found.len() - 1
                        }),
                );
            }
            ';' => {
                if let Some(Some(index)) = open.last() {
                    found[*index].own.push(text.into());
                }
            }
            _ => {
                open.pop();
            }
        }
    }
    found
}

/// Everything in `config` that could serve a file without the login.
fn login_faults(config: &str) -> Vec<String> {
    let code = nginx_code(config);
    let mut faults = Vec::new();
    for line in code.lines() {
        let names_it = line
            .split([' ', '\t', ';', '{', '}'])
            .any(|word| word.trim_matches(QUOTES) == "auth_basic");
        if names_it && line != LOGIN {
            faults.push(format!("not `{LOGIN}`: {line}"));
        }
    }
    for (text, _) in statements(&code) {
        let words: Vec<_> = text
            .split_whitespace()
            .map(|word| word.trim_matches(QUOTES))
            .collect();
        match words.as_slice() {
            ["satisfy", "all"] => {}
            ["satisfy" | "allow" | "include", ..] | ["auth_request", "off"] => {
                faults.push(format!("opens the login: {text}"));
            }
            _ => {}
        }
    }
    for location in plan_locations(config) {
        let own = |want: &str| {
            location
                .own
                .iter()
                .any(|d| format!("{d};").starts_with(want))
        };
        if !location.only_redirects() && !(own(LOGIN) && own("auth_basic_user_file /")) {
            faults.push(format!("no login in `location {}`", location.header));
        }
    }
    faults
}

/// The nginx example asks for the login in every location that is not a bare redirect.
#[test]
fn every_served_plan_location_requires_a_login() {
    assert_eq!(login_faults(PLAN_NGINX), Vec::<String>::new());
    let served = plan_locations(PLAN_NGINX)
        .iter()
        .filter(|location| !location.only_redirects())
        .count();
    assert_eq!(served, 4);
}

/// Each edit that switches, widens or drops the login is refused.
#[test]
fn the_login_check_refuses_every_way_round_the_login() {
    let added = |line: &str| {
        assert!(PLAN_NGINX.contains("location / {"));
        PLAN_NGINX.replacen("location / {", &format!("location / {{\n    {line}"), 1)
    };
    let mut edits: Vec<String> = [
        "auth_basic off;",
        r#"auth_basic "off";"#,
        "auth_basic 'off';",
        r#"auth_basic "other";"#,
        "auth_basic $realm;",
        "auth_basic\n    off;",
        "limit_except GET { auth_basic off; }",
        "auth_request off;",
        "satisfy any;",
        "satisfy\n    any;",
        "allow all;",
        "allow 127.0.0.1;",
        "include open.conf;",
        "satisfy any; # closed",
        r#"add_header X-Note "a #b"; satisfy any;"#,
    ]
    .map(added)
    .into();
    let logins: Vec<_> = PLAN_NGINX.match_indices(LOGIN).map(|(at, _)| at).collect();
    assert_eq!(logins.len(), 4);
    for at in logins {
        let mut without = PLAN_NGINX.to_string();
        without.replace_range(at..at + LOGIN.len(), "");
        edits.push(without);
    }
    for location in [
        "location /open/ { alias /srv/plan/; }",
        "location /open/ { return 301 /; if ($arg_x) { root /srv; } }",
    ] {
        edits.push(format!("{PLAN_NGINX}\n{location}\n"));
    }
    for edit in edits {
        assert!(!login_faults(&edit).is_empty(), "accepted:\n{edit}");
    }
}

/// A trailing comment and wider spacing leave the login as it is.
#[test]
fn a_trailing_comment_or_wider_spacing_keeps_the_login() {
    let edit = PLAN_NGINX
        .replace(LOGIN, "auth_basic   \"plangraph\";  # the site's login")
        .replace("satisfy all;", "satisfy  all; # never `auth_basic off;`");
    assert_eq!(login_faults(&edit), Vec::<String>::new());
}
