use super::*;

/// The donor's receipt is removed before its lease is released, so a fast check that recreates
/// the numbered slot in between cannot lose a receipt of its own. Donor locking is unix only.
#[cfg(unix)]
#[test]
fn the_donor_receipt_is_gone_while_its_lease_is_still_held() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let slot = cargo_pool::pool_root(&primary).unwrap().join("slot-2");
    fs::create_dir_all(slot.join("debug")).unwrap();
    drop(try_exclusive_lease(&slot).unwrap().unwrap());
    let receipt = cargo_pool::lease_file_path(&slot).unwrap();
    assert!(
        receipt.exists(),
        "a stale receipt stands before the adoption"
    );
    let dir = tmp.path().join("run");
    let mut seen = None;
    let took = adopt_with(&primary, &dir, |old| {
        seen = Some(!cargo_pool::lease_file_path(old).unwrap().exists());
    });
    assert!(took && dir.join("debug").is_dir());
    assert_eq!(seen, Some(true));
    assert!(!receipt.exists());
}
