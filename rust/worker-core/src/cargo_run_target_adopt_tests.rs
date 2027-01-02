use super::*;

/// The donor's receipt is removed while its lease is still held, so a fast check that recreates
/// the numbered slot in between cannot lose a receipt of its own. Donor locking is unix only.
#[cfg(unix)]
#[test]
fn the_donor_receipt_is_gone_while_its_lease_is_still_held() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let slot = cargo_pool::pool_root(&primary).unwrap().join("slot-2");
    fs::create_dir_all(slot.join("debug")).unwrap();
    let receipt = cargo_pool::lease_file_path(&slot).unwrap();
    fs::write(&receipt, b"{}").unwrap();
    let dir = tmp.path().join("run");
    let mut seen = None;
    let took = adopt_with(&primary, &dir, |old| {
        let gone = !cargo_pool::lease_file_path(old).unwrap().exists();
        let locked = try_exclusive_lease(old).unwrap().is_none();
        seen = Some((gone, locked));
    });
    assert!(took && dir.join("debug").is_dir());
    assert_eq!(seen, Some((true, true)), "receipt gone, donor lock held");
    assert!(!receipt.exists());
}
