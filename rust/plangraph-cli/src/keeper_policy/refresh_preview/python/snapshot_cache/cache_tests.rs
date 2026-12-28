//! Which generation the cache keeps, whom it answers, and how many it holds.
use super::*;
use std::sync::Weak;

fn head(number: u64, mark: &str) -> Head {
    Head(number, Some(format!("hash{number}")), Some(mark.into()))
}

fn generation(head: Head, reader_start: Instant) -> Generation {
    Generation {
        head,
        reader_start,
        body: vec![b'b'; 1024],
        file: vec![b'f'; 1024],
        signature: None,
        views: Views::default(),
        reads: Default::default(),
    }
}

fn build<'a>(cache: &'a Cache, head: &Head) -> Build<'a> {
    let Admission::Build(build) = cache.admit(head) else {
        panic!("{head:?} must build")
    };
    build
}

fn ago(seconds: u64) -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(seconds))
        .unwrap()
}

#[test]
fn a_generation_overtaken_by_a_commit_is_kept() {
    let cache = Cache::default();
    let (first, second) = (head(1, "m"), head(2, "m"));
    let started = Instant::now();
    let overtaken = build(&cache, &first);
    let required = Required::new(&first);
    assert!(cache.finished(&first).is_none());
    assert!(matches!(cache.admit(&second), Admission::Wait(_)));
    overtaken.finish(generation(first.clone(), started));
    assert_eq!(cache.completed(&required).unwrap().head, first);
    assert!(cache.completed(&Required::new(&second)).is_none());
    assert!(cache.finished(&second).is_none());
    let next = build(&cache, &second);
    next.finish(generation(second.clone(), Instant::now()));
    // Direct reads require the event head and deployment revision to match.
    assert_eq!(cache.finished(&second).unwrap().head, second);
    assert!(cache.finished(&head(2, "other")).is_none());
    assert!(cache.finished(&first).is_none());
    let Admission::Hit(kept) = cache.admit(&second) else {
        panic!("the kept head must hit")
    };
    assert_eq!(kept.head, second);
}

#[test]
fn a_build_with_an_older_read_never_replaces_the_kept_generation() {
    let cache = Cache::default();
    let kept = head(2, "m");
    build(&cache, &kept).finish(generation(kept.clone(), Instant::now()));
    // An older reader at the same event number, then a lower event number.
    for (next, late, start) in [
        (head(2, "other"), head(2, "other"), ago(30)),
        (head(3, "m"), head(1, "m"), Instant::now()),
    ] {
        let own = build(&cache, &next).finish(generation(late.clone(), start));
        assert_eq!(own.head, late);
        let held = cache.recent(&next, Duration::from_secs(60)).unwrap();
        assert_eq!(held.head, kept, "{late:?}");
    }
}

#[test]
fn a_waiter_accepts_a_newer_generation_and_never_an_older_one() {
    let cache = Cache::default();
    let new_mark = head(5, "new");
    let pinned_before = Instant::now();
    let required = Required::new(&new_mark);
    // Captured after the read, but its reader pinned before it: the older mark stays refused.
    build(&cache, &new_mark).finish(generation(head(5, "old"), pinned_before));
    assert!(cache.completed(&required).is_none());
    std::thread::sleep(Duration::from_millis(2));
    build(&cache, &new_mark).finish(generation(head(5, "newer"), Instant::now()));
    assert_eq!(cache.completed(&required).unwrap().head, head(5, "newer"));

    let older = Cache::default();
    build(&older, &head(4, "new")).finish(generation(head(4, "new"), Instant::now()));
    assert!(older.completed(&required).is_none());

    let newer = Cache::default();
    build(&newer, &head(6, "new")).finish(generation(head(6, "new"), pinned_before));
    assert_eq!(newer.completed(&required).unwrap().head.0, 6);

    // A forked event at the observed number is left to the lineage check.
    let fork = Head(6, Some("other".into()), Some("new".into()));
    assert!(newer.completed(&Required::new(&fork)).is_none());
    let bound = Duration::from_secs(60);
    assert!(newer.recent(&fork, bound).is_none());
    assert!(newer.recent(&head(6, "new"), bound).is_some());
    assert!(matches!(newer.admit(&fork), Admission::Lineage));
}

#[test]
fn max_age_is_counted_from_the_reader_start() {
    let bound = Duration::from_secs(60);
    for (age, served) in [(59, true), (61, false)] {
        let cache = Cache::default();
        let kept = head(1, "m");
        build(&cache, &kept).finish(generation(kept, ago(age)));
        let later = head(2, "m");
        assert_eq!(cache.recent(&later, bound).is_some(), served, "{age}");
    }
}

#[test]
fn many_requests_keep_one_generation_alive() {
    let cache = Cache::default();
    let mut built: Vec<Weak<Generation>> = Vec::new();
    let mut answers = 0;
    for commit in 1..=50 {
        let current = head(commit, "m");
        let running = build(&cache, &current);
        let overtaking = head(commit, "other-mark");
        assert!(matches!(cache.admit(&overtaking), Admission::Wait(_)));
        built.push(Arc::downgrade(
            &running.finish(generation(current.clone(), Instant::now())),
        ));
        for _ in 0..20 {
            answers += usize::from(cache.recent(&current, Duration::from_secs(60)).is_some());
            answers += usize::from(cache.completed(&Required::new(&current)).is_some());
        }
    }
    assert_eq!(answers, 50 * 40);
    let alive: Vec<_> = built.iter().filter_map(Weak::upgrade).collect();
    assert_eq!(alive.len(), 1);
    // The cache and this upgrade: no answered request holds the graph any longer.
    assert_eq!(Arc::strong_count(&alive[0]), 2);
}
