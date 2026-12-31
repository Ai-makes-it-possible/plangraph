use super::fixture::{check_rows, result, Fixture};
use pg_worker_core::executable_test_support::write_private_executable;
use std::fs;

/// Validate recognizable work-place declarations before full setup proposes repairs.
#[test]
fn general_setup_refuses_unreadable_site_and_broken_header() {
    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({}));
    let site = fixture.home.path().join("site.toml");
    let run = || result(&mut fixture.cli(&["setup", "apply", "--dry-run"]));
    fs::remove_file(&site).unwrap();
    let absent = run();
    check_rows(&absent.1, "rust-build");
    fs::write(&site, "[unrelated]\nvalue = [\n").unwrap();
    assert_eq!(run(), absent);
    let assert_invalid = || {
        let (code, rows) = run();
        assert_eq!(code, 1, "{rows}");
        check_rows(&rows, "invalid-site-config");
        assert!(!rows.contains("rust-build"), "{rows}");
    };
    fs::remove_file(&site).unwrap();
    fs::create_dir(&site).unwrap();
    assert_invalid();
    fs::remove_dir(&site).unwrap();
    for broken in [
        "[work_places",
        "[\"work_places",
        "['work_places",
        "[work_places]\nbuild_root = [",
        "work_places.build_root = [",
    ] {
        fs::write(&site, broken).unwrap();
        assert_invalid();
    }
}

#[test]
fn malformed_multiline_values_do_not_hide_root_work_places() {
    let fixture = Fixture::new();
    let site = fixture.home.path().join("site.toml");
    for body in [
        "values = [\n  [\"a\" \"b\"],\n]\n",
        "values = [\n  [1, 2],\n",
        "values = [\n  1,\n  [\"a\" \"b\"],\n",
        "notes = '''\n[unrelated]\n''' stray\n",
    ] {
        fs::write(&site, format!("{body}work_places.build_root = {{\n")).unwrap();
        let (code, rows) = result(&mut fixture.cli(&["setup", "apply"]));
        assert_eq!(code, 1, "{body:?}: {rows}");
        check_rows(&rows, "invalid-site-config");
        assert!(!fixture.home.path().join(".config").exists());
    }
}

#[test]
fn unrelated_malformed_multiline_values_leave_general_repairs_available() {
    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({}));
    write_private_executable(
        fixture.home.path().join("dpkg-query"),
        b"#!/bin/sh\nexit 1\n",
    );
    let site = fixture.home.path().join("site.toml");
    fs::remove_file(&site).unwrap();
    let run = || result(&mut fixture.cli(&["setup", "apply", "--dry-run"]));
    let absent = run();
    check_rows(&absent.1, "rust-build");
    for body in [
        "values = [\n  [\"work_places\" \"b\"],\n]\n",
        "values = [\n  [\"work_places\"],\n",
        "values = [\n  [1, 2],\n[unrelated]\nwork_places.build_root = {\n",
        "notes = '''\n[work_places]\n''' stray\n",
    ] {
        fs::write(&site, body).unwrap();
        assert_eq!(run(), absent, "{body:?}");
        assert!(!fixture.settings.exists());
        assert!(!fixture.settings.with_file_name("rust-build.env").exists());
    }
}

#[test]
fn general_apply_refuses_unclosed_nested_array_before_any_repairs() {
    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({}));
    let probe = fixture.record_package_probe();
    let site = fixture.home.path().join("site.toml");
    let rust = fixture.settings.with_file_name("rust-build.env");
    let apply = || fixture.cli(&["setup", "apply"]);
    fs::write(&site, "values = [\n  [1, 2],\nwork_places.build_root = {\n").unwrap();
    let (code, rows) = result(&mut apply());
    assert_eq!(code, 1, "{rows}");
    check_rows(&rows, "invalid-site-config");
    assert!(!probe.exists());
    assert!(!rust.exists());
    assert!(!fixture.settings.exists());

    fs::write(&site, "values = [\n  [\"work_places\"],\n").unwrap();
    let (_, rows) = result(&mut apply());
    assert!(probe.is_file(), "{rows}");
    assert!(rust.is_file(), "{rows}");
    assert!(!fixture.settings.exists());
}

#[test]
fn general_apply_rejects_malformed_top_level_work_places_before_repairs() {
    let fixture = Fixture::new();
    let site = fixture.home.path().join("site.toml");
    // Without a fixture registry, dispatch stops before probing the system even if preflight fails.
    for broken in [
        "[\"work_places\".",
        "[unrelated]\nvalue = 1\n[\"work_places\".]",
        "[['work_places'.",
        "[\"work\\u005fplaces\".",
        "\"work_places = {",
        "'work_places = {",
        "\"work_places\". = {",
        "work_places = {",
        "values = [\n  [1, 2],\n]\n\"work_places\". = {",
        "values = [\n[\"work_places\".",
    ] {
        fs::write(&site, broken).unwrap();
        let (code, rows) = result(&mut fixture.cli(&["setup", "apply"]));
        assert_eq!(code, 1, "{broken:?}: {rows}");
        check_rows(&rows, "invalid-site-config");
        assert!(!fixture.home.path().join(".config").exists());
    }
}

#[test]
fn general_apply_ignores_malformed_work_places_lookalikes() {
    let fixture = Fixture::new();
    let site = fixture.home.path().join("site.toml");
    let apply = || result(&mut fixture.cli(&["setup", "apply"]));
    fs::remove_file(&site).unwrap();
    let absent = apply();
    check_rows(&absent.1, "setup host refused missing or invalid registry");
    for unrelated in [
        "[unrelated]\nwork_places = {",
        "[unrelated]\n\"work_places\".root = [",
        "[[unrelated]]\nwork_places = {",
        "[unrelated.\"work_places\".\nvalue = [",
        "unrelated.work_places = {",
        "\"work_places_extra\" = {",
        "values = [\n  [\"work_places\"],\n]\nother = [",
        "notes = '''\n[\"work_places\".\n'''\nother = [",
    ] {
        fs::write(&site, unrelated).unwrap();
        assert_eq!(apply(), absent, "{unrelated:?}");
    }
}
