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

/// The nginx example asks for the login in every location that is not a bare redirect.
#[test]
fn every_served_plan_location_requires_a_login() {
    let config: String = include_str!("../../../../deploy/nginx/plan-page.conf.example")
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .map(|line| format!("{line}\n"))
        .collect();
    let blocks = config
        .split("location ")
        .skip(1)
        .map(|block| block.split('}').next().unwrap());
    let mut protected = 0;
    for block in blocks {
        if block
            .lines()
            .any(|line| line.trim_start().starts_with("return 301 "))
        {
            continue;
        }
        assert!(block
            .lines()
            .any(|line| line.trim_start().starts_with("auth_basic \"")));
        assert!(block
            .lines()
            .any(|line| line.trim_start().starts_with("auth_basic_user_file /")));
        for open in ["satisfy any", "auth_basic off", "allow all"] {
            assert!(!block.contains(open), "{open}: {block}");
        }
        protected += 1;
    }
    assert_eq!(protected, 4);
}
