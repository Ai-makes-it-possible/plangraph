use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

/// A minimal complete page with a marker that names the publish it came from. As in a real build,
/// the asset is named by its content.
fn files(marker: &str) -> Files {
    Files::from([
        (
            "index.html".into(),
            format!("<html>{marker}</html>").into_bytes(),
        ),
        (format!("assets/a-{marker}.js"), marker.as_bytes().to_vec()),
    ])
}

fn go(_: Step) -> io::Result<()> {
    Ok(())
}

fn served(site: &Path) -> String {
    fs::read_to_string(site.join("current/index.html")).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn batches_are_private_in_pending_and_kept_releases() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    let mut pending = files("one");
    let name = super::super::web_batches::FILE;
    pending.insert(name.into(), b"{}".to_vec());
    let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    publish(&site, "abc", &pending, &|step| {
        if step == Step::Written {
            let releases = site.join("releases");
            let staged = names(&releases).remove(0);
            assert_eq!(mode(releases.join(staged).join(name)), 0o640);
        }
        Ok(())
    })
    .unwrap();
    let kept = fs::canonicalize(site.join("current")).unwrap();
    publish(&site, "abc", &pending, &go).unwrap();
    assert_eq!(mode(kept.join(name)), 0o640);
}

#[test]
fn batches_with_a_weak_pending_mode_stop_the_switch() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    publish(&site, "abc", &files("one"), &go).unwrap();
    let mut pending = files("two");
    let name = super::super::web_batches::FILE;
    pending.insert(name.into(), b"{}".to_vec());
    let result = publish(&site, "abc", &pending, &|step| {
        if step == Step::Written {
            let releases = site.join("releases");
            let staged = names(&releases).remove(0);
            fs::set_permissions(
                releases.join(staged).join(name),
                fs::Permissions::from_mode(0o644),
            )?;
        }
        Ok(())
    });
    assert!(result.unwrap_err().to_string().contains(name));
    assert_eq!(served(&site), "<html>one</html>");
}

#[test]
fn a_release_is_reached_through_a_relative_link_and_holds_only_files() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    assert_eq!(publish(&site, "abc", &files("one"), &go).unwrap(), None);
    let link = fs::read_link(site.join("current")).unwrap();
    let id = names(&site.join("releases")).remove(0);
    assert_eq!(link, Path::new("releases").join(&id));
    assert!(id.ends_with("-abc"), "{id}");
    assert_eq!(served(&site), "<html>one</html>");
    for (path, mode) in [
        (site.clone(), 0o755),
        (site.join("releases"), 0o755),
        (site.join("current/assets"), 0o755),
        (site.join("current/assets/a-one.js"), 0o644),
    ] {
        let found = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(found, mode, "{}", path.display());
    }
}

#[test]
fn a_stop_after_each_step_leaves_one_complete_release_served() {
    for stopped in [
        Step::Written,
        Step::Checked,
        Step::Synced,
        Step::Named,
        Step::Linked,
        Step::Switched,
    ] {
        let root = tempfile::tempdir().unwrap();
        let site = root.path().join("site");
        publish(&site, "abc", &files("old"), &go).unwrap();
        let stop = |step| {
            if step == stopped {
                Err(io::Error::other("stopped"))
            } else {
                Ok(())
            }
        };
        assert!(publish(&site, "abc", &files("new"), &stop).is_err());
        let expected = if stopped == Step::Switched {
            "<html>new</html>"
        } else {
            "<html>old</html>"
        };
        assert_eq!(served(&site), expected, "{stopped:?}");

        publish(&site, "abc", &files("next"), &go).unwrap();
        assert_eq!(served(&site), "<html>next</html>");
        assert_eq!(names(&site), ["current", "releases"], "{stopped:?}");
        assert!(
            names(&site.join("releases"))
                .iter()
                .all(|name| !name.starts_with('.')),
            "{stopped:?}"
        );
    }
}

#[test]
fn the_fourth_release_removes_the_first_and_ids_are_never_reused() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    let mut ids = Vec::new();
    for marker in ["1", "2", "3", "4"] {
        publish(&site, "abc", &files(marker), &go).unwrap();
        ids.push(fs::read_link(site.join("current")).unwrap());
    }
    let kept: Vec<_> = names(&site.join("releases"))
        .into_iter()
        .map(|name| Path::new("releases").join(name))
        .collect();
    assert_eq!(kept, ids[1..]);
}

/// A clock that went backwards must not cost a reader the release it is still loading.
#[test]
fn the_release_served_before_the_switch_is_kept_whatever_its_age() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    publish(&site, "abc", &files("before"), &go).unwrap();
    let before = fs::read_link(site.join("current")).unwrap();
    for name in ["99990101-a", "99990102-b", "99990103-c"] {
        fs::create_dir(site.join("releases").join(name)).unwrap();
    }
    publish(&site, "abc", &files("after"), &go).unwrap();
    assert!(site.join(before).join("index.html").is_file());
    assert_eq!(served(&site), "<html>after</html>");
    assert_eq!(names(&site.join("releases")).len(), 3);
}

#[test]
fn an_incomplete_page_or_a_missing_asset_is_never_switched_to() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    publish(&site, "abc", &files("good"), &go).unwrap();
    for page in [
        "<html>cut",
        r#"<html><script src="./assets/gone.js"></script></html>"#,
    ] {
        let mut bad = files("bad");
        bad.insert("index.html".into(), page.into());
        assert!(publish(&site, "abc", &bad, &go).is_err(), "{page}");
        assert_eq!(served(&site), "<html>good</html>");
    }
    assert!(publish(&site, "abc", &Files::new(), &go).is_err());
}

#[test]
fn a_linked_site_or_releases_folder_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let site = root.path().join("site");
    symlink(&elsewhere, &site).unwrap();
    assert!(publish(&site, "abc", &files("x"), &go).is_err());
    fs::remove_file(&site).unwrap();
    fs::create_dir(&site).unwrap();
    symlink(&elsewhere, site.join("releases")).unwrap();
    assert!(publish(&site, "abc", &files("x"), &go).is_err());
    assert!(names(&elsewhere).is_empty());
}

#[test]
fn each_release_carries_the_assets_of_the_releases_that_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    let assets = || names(&site.join("current/assets"));
    publish(&site, "abc", &files("1"), &go).unwrap();
    publish(&site, "abc", &files("2"), &go).unwrap();
    assert_eq!(assets(), ["a-1.js", "a-2.js"]);
    publish(&site, "abc", &files("3"), &go).unwrap();
    publish(&site, "abc", &files("4"), &go).unwrap();
    // The first release is gone, and its asset does not live on through its successors.
    assert_eq!(assets(), ["a-2.js", "a-3.js", "a-4.js"]);
}

#[test]
fn one_asset_name_with_two_contents_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let site = root.path().join("site");
    publish(&site, "abc", &files("same"), &go).unwrap();
    let mut other = files("same");
    other.insert("assets/a-same.js".into(), b"other".to_vec());
    assert!(publish(&site, "abc", &other, &go).is_err());
    assert_eq!(
        fs::read_to_string(site.join("current/assets/a-same.js")).unwrap(),
        "same"
    );
}

/// One reading of "what the page names" for the build and the release.
#[test]
fn the_release_check_follows_the_addresses_of_the_page() {
    for (page, complete) in [
        (r#"<script src="./assets/a-1.js?v=2"></script>"#, true),
        (r#"<script src="assets/gone.js"></script>"#, false),
        ("<link href='./assets/gone.css'>", false),
        // What a script of the old page writes is no address of the page.
        (r#"<script>a('<a href="' + url + '">')</script>"#, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut release = files("1");
        release.insert("index.html".into(), format!("<html>{page}</html>").into());
        let published = publish(&root.path().join("site"), "abc", &release, &go);
        assert_eq!(published.is_ok(), complete, "{page}: {published:?}");
    }
}
