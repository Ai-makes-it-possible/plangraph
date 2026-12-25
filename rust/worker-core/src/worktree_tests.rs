#[test]
fn keeper_style_card_ids_make_valid_branches() {
    let id = super::AttemptId::new("demo:E2E-1", 2);
    let branch = id.branch();
    assert!(branch.starts_with("attempt/demo_E2E-1-"), "{branch}");
    assert!(!branch.contains(':'));
    assert_eq!(
        super::AttemptId::parse_branch(&branch).map(|a| a.branch()),
        Some(branch)
    );
}

use super::*;
use crate::testutil::{commit_all, repo, write};

#[test]
fn branch_roundtrip() {
    let id = AttemptId::new("card-1", 2);
    let seg = safe_segment("card-1");
    assert!(seg.starts_with("card-1-"), "{seg}");
    assert_eq!(id.branch(), format!("attempt/{seg}/2"));
    // A parsed id equals the id that produced the branch, and re-renders
    // the very same branch (the segment is kept verbatim, never re-hashed).
    let back = AttemptId::parse_branch(&id.branch()).unwrap();
    assert_eq!(back, id);
    assert_eq!(back.branch(), id.branch());
    let nested = AttemptId::parse_branch("attempt/a/b/7").unwrap();
    assert_eq!((nested.card.as_str(), nested.n), ("a/b", 7));
    for bad in [
        "main",
        "attempt/x",
        "attempt//1",
        "attempt/x/y",
        "feature/x/1",
    ] {
        assert_eq!(AttemptId::parse_branch(bad), None, "{bad}");
    }
}

#[test]
fn every_key_gets_a_hash_suffix_and_one_safe_segment() {
    for key in [
        "c1",
        "card-1",
        "A_b.c",
        "x.y-z",
        "",
        "a/b",
        "../x",
        "..",
        "-rf",
        "a b",
        ".hidden",
        "x..y",
        "a.lock",
        "tr.",
        "/abs",
        "e\u{301}",
        "a\nb",
        "x".repeat(200).as_str(),
    ] {
        let s = safe_segment(key);
        let (head, h) = s.rsplit_once('-').unwrap();
        assert_eq!(h.len(), HASH_LEN, "{s}");
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()), "{s}");
        assert!(!head.is_empty(), "{s}");
        assert!(
            s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')),
            "{key:?} -> {s}"
        );
        assert!(!s.contains("..") && !s.starts_with(['-', '.']), "{s}");
        assert!(!s.ends_with('.') && !s.ends_with(".lock"), "{s}");
        assert!(s.len() <= SEGMENT_MAX + HASH_LEN + 1, "{s}");
        assert_ne!(s, key, "{key:?} must always be suffixed");
    }
}

#[test]
fn a_key_equal_to_anothers_rewritten_form_does_not_collide() {
    let rewritten = safe_segment("a/b");
    // The literal key that equals the rewritten form of "a/b".
    assert_ne!(safe_segment(&rewritten), rewritten);
    assert_ne!(
        AttemptId::new("a/b", 1).branch(),
        AttemptId::new(rewritten.clone(), 1).branch()
    );
    assert_ne!(
        AttemptId::new("a/b", 1).dir_name(),
        AttemptId::new(rewritten, 1).dir_name()
    );
}

#[test]
fn distinct_keys_never_share_a_segment() {
    let keys = ["a/b", "a_b", "a b", "a\\b", "../a", "..a", "a/b/"];
    let segs: std::collections::HashSet<String> = keys.iter().map(|k| safe_segment(k)).collect();
    assert_eq!(segs.len(), keys.len(), "{segs:?}");
    let (x, y) = (AttemptId::new("a/b", 1), AttemptId::new("a_b", 1));
    assert_ne!(x.branch(), y.branch());
    assert_ne!(x.dir_name(), y.dir_name());
}

#[test]
fn traversal_card_stays_inside_workroot_and_attempt_namespace() {
    let (repo_dir, base) = repo();
    let root = tempfile::tempdir().unwrap();
    let id = AttemptId::new("../../evil", 1);
    assert!(id.branch().starts_with("attempt/") && !id.branch().contains(".."));
    let dest = root.path().join(id.dir_name());
    assert_eq!(dest.parent().unwrap(), root.path());
    let w = create(repo_dir.path(), &base, &dest, &id).unwrap();
    assert_eq!(
        git(&w.path, &["branch", "--show-current"]).unwrap(),
        id.branch()
    );
    // The branch parses back to the same segment, so the janitor and the
    // probe address the same worktree.
    let back = AttemptId::parse_branch(&id.branch()).unwrap();
    assert_eq!(back.branch(), id.branch());
    assert_eq!(back.dir_name(), id.dir_name());
}

#[test]
fn create_list_remove() {
    let (repo_dir, base) = repo();
    let wt_root = tempfile::tempdir().unwrap();
    let root = wt_root.path().canonicalize().unwrap();
    let id1 = AttemptId::new("c1", 1);
    let id2 = AttemptId::new("c1", 2);
    let w1 = create(repo_dir.path(), &base, &root.join("w1"), &id1).unwrap();
    create(repo_dir.path(), &base, &root.join("w2"), &id2).unwrap();
    assert_eq!(w1.head, base);
    assert_eq!(
        git(&w1.path, &["branch", "--show-current"]).unwrap(),
        id1.branch()
    );

    let mut listed = list(repo_dir.path()).unwrap();
    listed.sort_by_key(|w| w.id.clone());
    assert_eq!(listed.len(), 2, "main worktree is not an attempt");
    assert_eq!(listed[0].id, id1);
    assert_eq!(listed[1].id, id2);

    write(&w1.path, "f.txt", "x");
    commit_all(&w1.path, "work");
    remove(repo_dir.path(), &w1.path).unwrap();
    assert!(!w1.path.exists());
    assert_eq!(list(repo_dir.path()).unwrap().len(), 1);
    // branch survives removal
    let br = git(repo_dir.path(), &["branch", "--list", &id1.branch()]).unwrap();
    assert!(br.contains(&id1.branch()));
}

#[test]
fn create_twice_same_branch_fails() {
    let (repo_dir, base) = repo();
    let root = tempfile::tempdir().unwrap();
    let id = AttemptId::new("c", 1);
    create(repo_dir.path(), &base, &root.path().join("a"), &id).unwrap();
    assert!(create(repo_dir.path(), &base, &root.path().join("b"), &id).is_err());
}

#[test]
fn option_like_base_is_refused() {
    let (repo_dir, _) = repo();
    let root = tempfile::tempdir().unwrap();
    // `-f` would otherwise be parsed as `git worktree add --force` and the
    // worktree silently start from the main checkout's HEAD instead of the base.
    let dest = root.path().join("w");
    let id = AttemptId::new("c", 1);
    assert!(create(repo_dir.path(), "-f", &dest, &id).is_err());
    assert!(!dest.exists());
    assert!(git(repo_dir.path(), &["branch", "--list", &id.branch()])
        .unwrap()
        .is_empty());
}
