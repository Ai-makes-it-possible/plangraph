use super::*;
use sha2::{Digest, Sha256};

/// Check the exact distributions referenced by the rendered page.
#[test]
fn vendored_libraries_have_the_pinned_digests() {
    let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor");
    for (file, size, digest) in [
        (
            "elk.bundled.js",
            1_606_238,
            "b0745abd7f23cd91690a1587e377edbe19fd7233c783300290936720546216d4",
        ),
        (
            "cytoscape.min.js",
            435_328,
            "9c2a3bf2592e0b14a1f7bec07c03a54f16dedf32af9cd0af155c716aa6c87bc3",
        ),
    ] {
        let bytes = fs::read(vendor.join(file)).unwrap();
        assert_eq!(bytes.len(), size);
        assert_eq!(format!("{:x}", Sha256::digest(bytes)), digest);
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
    fs::create_dir_all(cfg.export().join("vendor")).unwrap();
    fs::create_dir(&cfg.out).unwrap();
    for library in GRAPH_LIBRARIES {
        for name in [library.file, library.licence] {
            fs::write(cfg.export().join("vendor").join(name), name).unwrap();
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
    let page = format!(
        "<html>{} {}</html>",
        GRAPH_LIBRARIES[0].url, GRAPH_LIBRARIES[1].url
    );
    fs::write(&input, &page).unwrap();
    fs::write(&served, "previous bytes").unwrap();
    let existing = fs::File::open(&served).unwrap();

    assert_eq!(publish(&cfg, &input, false).unwrap(), None);
    assert_eq!(fs::read_to_string(&served).unwrap(), page);
    for library in GRAPH_LIBRARIES {
        for file in [library.file, library.licence] {
            assert_eq!(
                fs::read_to_string(cfg.out.join("lib").join(file)).unwrap(),
                file
            );
        }
    }

    assert_eq!(publish(&cfg, &input, true).unwrap(), None);
    let text = fs::read_to_string(&served).unwrap();
    for library in GRAPH_LIBRARIES {
        let hash = format!("{:x}", Sha256::digest(library.file.as_bytes()));
        assert!(text.contains(&format!("lib/{}?v={}", library.file, &hash[..12])));
        assert!(!text.contains(library.url));
    }
    use std::io::Read;
    let mut original = String::new();
    (&existing).read_to_string(&mut original).unwrap();
    assert_eq!(original, text);

    let duplicate = page.replace("</html>", &format!(" {}</html>", GRAPH_LIBRARIES[0].url));
    fs::write(&input, &duplicate).unwrap();
    assert!(publish(&cfg, &input, true).unwrap().is_some());
    assert_eq!(fs::read_to_string(&served).unwrap(), duplicate);
    for invalid in ["", "<html>interrupted render"] {
        fs::write(&input, invalid).unwrap();
        assert!(publish(&cfg, &input, true).is_err());
        assert_eq!(fs::read_to_string(&served).unwrap(), duplicate);
    }
}

/// The nginx example protects each served asset with the page's authentication rules.
#[test]
fn graph_libraries_share_plan_page_authentication() {
    let config = include_str!("../../../../deploy/nginx/plan-page.conf.example");
    let blocks = config
        .split("location ")
        .skip(1)
        .map(|block| block.split('}').next().unwrap());
    let mut protected = 0;
    for block in blocks {
        if !block
            .lines()
            .any(|line| line.trim_start().starts_with("alias "))
        {
            continue;
        }
        assert!(block
            .lines()
            .any(|line| line.trim_start().starts_with("auth_basic \"")));
        assert!(block.contains("auth_basic_user_file "));
        assert!(!block.contains("satisfy any"));
        protected += 1;
    }
    assert_eq!(protected, 2);
}
