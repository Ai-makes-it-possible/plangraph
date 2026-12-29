use super::*;

/// A follower that arrives before completion shares the first encoder's result.
#[test]
fn snapshot_views_share_pending_encode() {
    let views = Views::default();
    let View::Build(encoder) = views.get("view") else {
        panic!("first lookup must build")
    };
    let View::Wait(follower) = views.get("view") else {
        panic!("second lookup must wait")
    };
    assert!(Arc::ptr_eq(&encoder, &follower));
    let body = views
        .finish("view".into(), encoder, Ok(Arc::from(&b"body"[..])))
        .unwrap();
    let observed = follower.wait(Instant::now()).unwrap().unwrap();
    assert!(Arc::ptr_eq(&body, &observed));
}

/// Evict by retained bytes and serve an oversized response without retaining it.
#[test]
fn snapshot_views_enforce_byte_budget() {
    let views = Views::default();
    assert_eq!(BYTES, 64 * 1024 * 1024);
    let body: Body = vec![0; 33 * 1024 * 1024].into();
    for key in ["first", "second"] {
        let View::Build(work) = views.get(key) else {
            panic!("new view must build")
        };
        views
            .finish(key.into(), work, Ok(Arc::clone(&body)))
            .unwrap();
    }
    assert!(matches!(views.get("first"), View::Build(_)));
    assert!(matches!(views.get("second"), View::Hit(_)));
    drop(body);

    let View::Build(work) = views.get("large") else {
        panic!("new view must build")
    };
    let large = views
        .finish("large".into(), work, Ok(vec![0; BYTES + 1].into()))
        .unwrap();
    assert_eq!(large.len(), BYTES + 1);
    assert!(matches!(views.get("large"), View::Build(_)));
    assert!(matches!(views.get("second"), View::Hit(_)));
}

/// Two callers for one generation share the same compressed allocation and exact identity bytes.
#[test]
fn snapshot_full_gzip_is_built_once() {
    use flate2::read::GzDecoder;
    use std::io::Read;

    let identity = b"{\"items\":[]}";
    let views = Views::default();
    let mut build_time = Duration::ZERO;
    let first = views.full_gzip(identity, &mut build_time).unwrap();
    let mut hit_time = Duration::ZERO;
    let second = views.full_gzip(identity, &mut hit_time).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(hit_time, Duration::ZERO);
    let mut decoded = Vec::new();
    GzDecoder::new(&first[..])
        .read_to_end(&mut decoded)
        .unwrap();
    assert_eq!(decoded, identity);
}
