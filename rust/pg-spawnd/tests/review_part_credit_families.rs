//! Book, join and credit one split review through the daemon and the installed outbox.
#![cfg(target_os = "linux")]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "common/part_credit.rs"]
mod fixture;
#[path = "common/part_credit_retries.rs"]
mod retries;
#[path = "../../test_support/review_gateway.rs"]
mod review_gateway;
#[path = "../../test_support/review_registry.rs"]
mod review_registry;
#[path = "../../test_support/python.rs"]
#[allow(dead_code)]
mod test_python;

use fixture::{Review, ITEMS, PRIMARY, SPARE};
use pg_worker_core::{
    review_split::{validate_review_join, SeatVerdict},
    run::record_io::{atomic_write_private, create_private_dir},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// The items of the requests, in delivery order, when every family passed.
fn passed_items(requests: &[Value]) -> Vec<&str> {
    let mut items: Vec<_> = requests
        .iter()
        .filter(|request| {
            let families = request["families"].as_array().unwrap();
            families.iter().all(|row| row["verdict"] == "PASS")
        })
        .filter_map(|request| request["key"].as_str())
        .collect();
    items.sort_unstable();
    items
}

fn held(reason: &str) -> Value {
    json!({"demo:ONE":reason,"demo:TWO":reason})
}

/// The one family a default review books is enough for every covered item.
#[test]
fn default_split_review_publishes_one_family_credit_for_every_item() {
    let mut review = Review::start();
    review.release(PRIMARY, "pass");
    let joined = review.dispatch(false, 60);
    assert_eq!(joined["verdict"], "PASS", "{joined}");
    assert_eq!(joined["required_review_pair"], false);
    assert!(joined["part_credit_gap"].is_null(), "{joined}");
    let requests = review.requests();
    assert_eq!(
        passed_items(&requests),
        [ITEMS[0].0, ITEMS[1].0],
        "{joined}"
    );
    for request in &requests {
        let families = request["families"].as_array().unwrap();
        assert_eq!(families.len(), 1, "{request}");
        assert_eq!(families[0]["family"], "anthropic");
    }
}

/// A card pair still holds every item when only one of its families votes.
#[test]
fn pair_split_review_with_one_voting_family_holds_every_item() {
    let mut review = Review::start();
    review.release(PRIMARY, "pass");
    review.release(SPARE, "fail");
    let joined = review.dispatch(true, 60);
    assert_eq!(joined["required_review_pair"], true, "{joined}");
    assert_eq!(joined["passed"], false, "{joined}");
    assert!(review.requests().is_empty(), "{joined}");
    assert_eq!(
        joined["part_credit_gap"]["items"],
        held("insufficient_item_coverage"),
        "{joined}"
    );
}

/// Leave a spare running on scopes the slower primary then covers.
fn primary_passes_beside_a_running_spare() -> Review {
    let mut review = Review::start();
    let first = review.dispatch(false, 2);
    assert!(
        !review.running(SPARE).is_empty(),
        "no spare started: {first}"
    );
    review.release(PRIMARY, "pass");
    let pending = review.dispatch(false, 60);
    assert!(review.running(PRIMARY).is_empty(), "{pending}");
    assert!(!review.running(SPARE).is_empty(), "{pending}");
    assert_eq!(pending["verdict"], "PENDING", "{pending}");
    assert!(review.requests().is_empty(), "{pending}");
    assert_eq!(
        pending["part_credit_gap"]["items"],
        held("review_pending"),
        "{pending}"
    );
    review
}

/// Once the spare has ended, the next pass credits each item, and a further one adds nothing.
fn credits_once(mut review: Review) {
    credits_once_keeping(&mut review);
}

fn credits_once_keeping(review: &mut Review) {
    review.wait_ended(SPARE);
    let joined = review.dispatch(false, 60);
    assert_eq!(joined["verdict"], "PASS", "{joined}");
    assert!(joined["part_credit_gap"].is_null(), "{joined}");
    let items = [ITEMS[0].0, ITEMS[1].0];
    assert_eq!(passed_items(&review.requests()), items, "{joined}");
    let listed = joined["seats"].as_array().unwrap();
    let leg = pg_worker_core::review_text::review_leg;
    assert!(
        listed.iter().any(|seat| leg(seat)["id"] == SPARE),
        "{joined}"
    );
    let again = review.dispatch(false, 60);
    assert!(again["part_credit_gap"].is_null(), "{again}");
    assert_eq!(review.requests().len(), items.len(), "{again}");
}

#[test]
fn credit_follows_a_spare_that_passes() {
    let review = primary_passes_beside_a_running_spare();
    review.release(SPARE, "pass");
    review.wait_ended(SPARE);
    let requests = {
        let mut review = review;
        credits_once_keeping(&mut review);
        review.requests()
    };
    let mut families = requests
        .iter()
        .flat_map(|request| request["families"].as_array().unwrap());
    assert!(
        families.any(|row| row["family"] == "deepseek"),
        "{requests:?}"
    );
}

#[test]
fn credit_follows_a_spare_that_fails() {
    let review = primary_passes_beside_a_running_spare();
    review.release(SPARE, "fail");
    credits_once(review);
}

#[test]
fn credit_follows_a_spare_that_is_stopped() {
    let mut review = primary_passes_beside_a_running_spare();
    review.stop(SPARE);
    credits_once(review);
}

/// The spare's finding reaches the Keeper as a block, with no PASS for that item before it.
#[test]
fn a_spare_finding_blocks_without_an_earlier_pass() {
    let mut review = primary_passes_beside_a_running_spare();
    review.release(SPARE, "finding");
    review.wait_ended(SPARE);
    let joined = review.dispatch(false, 60);
    assert_eq!(joined["verdict"], "REQUEST_CHANGES", "{joined}");
    let requests = review.requests();
    let blocked: Vec<_> = requests
        .iter()
        .filter(|request| request["key"] == ITEMS[0].0)
        .collect();
    assert_eq!(blocked.len(), 1, "{requests:?}");
    assert!(
        !passed_items(&requests).contains(&ITEMS[0].0),
        "{requests:?}"
    );
}

fn hash(value: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(value).unwrap()))
}

/// Replace this pass's publication by what the two-family release stored for the same votes:
/// the old identity, both items held, no request and nothing queued.
fn store_old_hold(review: &Review, joined: &Value) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let root = review.path();
    let parts = root.join("state/review-parts");
    let mut full = review.history(joined);
    fs::remove_dir_all(parts.join(full["key"].as_str().unwrap())).unwrap();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("outbox") && path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        }
    }
    for entry in fs::read_dir(root.join("proof")).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let membership = full["membership"].as_object_mut().unwrap();
    membership.remove("coverage");
    let membership = full["membership"].clone();
    let roster = hash(&full["roster"]);
    let identity = hash(&json!([
        membership["repository"],
        membership["base"],
        membership["head"],
        membership["manifest_digest"],
        roster
    ]));
    full["key"] = json!(identity);
    full["requests"] = json!([]);
    full["holds"] = held("insufficient_item_coverage");
    let compact = json!({"version":1,"key":identity,"locator":"full.json","digest":hash(&full)});
    let directory = parts.join(&identity);
    create_private_dir(&directory).unwrap();
    let proof = root
        .join("proof")
        .join(format!("{roster}-{}.json", hash(&membership)));
    [
        (directory.join("full.json"), full),
        (directory.join("compact.json"), compact),
        (directory.join("requests.json"), json!([])),
        (proof, json!([])),
    ]
    .into_iter()
    .map(|(path, value)| {
        let bytes = serde_json::to_vec(&value).unwrap();
        atomic_write_private(&path, &bytes).unwrap();
        (path, bytes)
    })
    .collect()
}

fn unchanged(files: &[(std::path::PathBuf, Vec<u8>)]) -> bool {
    files
        .iter()
        .all(|(path, bytes)| fs::read(Path::new(path)).unwrap() == *bytes)
}

/// A hold stored under the two-family rule does not stand in the way of the one-family credit.
#[test]
fn a_stored_two_family_hold_resumes_into_one_credit() {
    let mut review = Review::start();
    review.release(PRIMARY, "pass");
    let first = review.dispatch(false, 60);
    let old = store_old_hold(&review, &first);
    review.forget_requests();
    let resumed = review.dispatch(false, 60);
    assert!(resumed["part_credit_gap"].is_null(), "{resumed}");
    let items = [ITEMS[0].0, ITEMS[1].0];
    assert_eq!(passed_items(&review.requests()), items, "{resumed}");
    assert!(unchanged(&old), "the stored hold changed");
    let again = review.dispatch(false, 60);
    assert_eq!(again["part_credit_history"], resumed["part_credit_history"]);
    assert!(again["part_credit_gap"].is_null(), "{again}");
    assert_eq!(review.requests().len(), items.len(), "{again}");
    assert!(unchanged(&old), "the stored hold changed");
}

/// The answer `plangraph review` would check.
fn checked(joined: &Value) -> SeatVerdict {
    let head = joined["manifest"]["head"].as_str().unwrap();
    validate_review_join(joined, head, &["openai".into(), "gpt-5".into()]).unwrap()
}

#[test]
fn a_running_spare_the_route_left_out_stays_listed_and_pending() {
    let mut review = Review::start();
    review.dispatch(false, 2);
    review.drop_spare_from_route();
    review.release(PRIMARY, "pass");
    let joined = review.dispatch(false, 60);
    assert!(!review.running(SPARE).is_empty(), "{joined}");
    assert_eq!(joined["verdict"], "PENDING", "{joined}");
    assert_eq!(checked(&joined), SeatVerdict::Pending, "{joined}");
    assert!(review.requests().is_empty(), "{joined}");
}

#[test]
fn a_finding_of_a_spare_the_route_left_out_blocks() {
    let mut review = Review::start();
    review.dispatch(false, 2);
    review.drop_spare_from_route();
    review.release(PRIMARY, "pass");
    review.release(SPARE, "finding");
    review.wait_ended(PRIMARY);
    review.wait_ended(SPARE);
    let joined = review.dispatch(false, 60);
    assert_eq!(joined["verdict"], "REQUEST_CHANGES", "{joined}");
    assert_eq!(checked(&joined), SeatVerdict::RequestChanges, "{joined}");
    assert!(
        !passed_items(&review.requests()).contains(&ITEMS[0].0),
        "{joined}"
    );
}

#[test]
fn a_running_spare_is_a_review_even_when_the_route_has_no_verdict() {
    let mut review = Review::start();
    review.dispatch(false, 2);
    review.drop_spare_from_route();
    review.release(PRIMARY, "fail");
    let joined = review.dispatch(false, 60);
    assert!(!review.running(SPARE).is_empty(), "{joined}");
    assert_eq!(joined["verdict"], "PENDING", "{joined}");
}

/// Wait until the first dispatch has its seats running.
fn seats_running(review: &Review) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while review.running(PRIMARY).is_empty() {
        assert!(std::time::Instant::now() < deadline, "no seat started");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn two_dispatches_at_once_admit_one_seat_per_slot_and_give_one_result() {
    let review = Review::start();
    let first = review.begin(60);
    seats_running(&review);
    let second = review.begin(60);
    std::thread::sleep(std::time::Duration::from_millis(500));
    review.release(PRIMARY, "pass");
    let (first, second) = (Review::finish(first), Review::finish(second));
    assert_eq!(first["verdict"], "PASS", "{first}");
    assert_eq!(second["verdict"], "PASS", "{second}");
    let slots = review.saved_attempts();
    assert_eq!(slots.len(), 3, "{slots:?}");
    assert!(
        slots.iter().all(|attempts| attempts.len() == 1),
        "{slots:?}"
    );
}

/// The review lock ends with the process that holds it, and the saved slots carry on.
#[test]
fn a_dispatch_after_a_killed_holder_goes_on_from_the_saved_slots() {
    let mut review = Review::start();
    let _lost = review.begin(60);
    // Two changed files and the integration scope: all three seats of the first slot.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while review.saved_attempts().len() < 3 || review.running(PRIMARY).len() < 3 {
        assert!(std::time::Instant::now() < deadline, "seats did not start");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let saved = review.saved_attempts();
    review.restart();
    // The next daemon is admitted at once and waits for the saved seats instead of new ones.
    let joined = review.dispatch(false, 2);
    assert_eq!(joined["verdict"], "PENDING", "{joined}");
    let now = review.saved_attempts();
    assert!(
        saved.iter().all(|slot| now.contains(slot)),
        "{now:?} {joined}"
    );
}

/// A client of the released version sends no protocol and is turned away before any seat.
#[test]
fn a_released_client_is_told_to_update_and_no_seat_starts() {
    let mut review = Review::start();
    let request = review.request(false, 5);
    let reply = review.raw(request);
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("update plangraph on this computer"),
        "{reply}"
    );
    assert!(review.saved_attempts().is_empty());
    assert!(review.running(PRIMARY).is_empty());
}
