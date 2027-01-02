//! A decision permits a live start only by its own row: the host, the commit and the release.

use super::feeder_safety_support::Feeder;
use super::grant::{self, git, row};
use super::live::{assert_stays_dry, live_computer, scheduled, ON, SETTING};

/// The one computer that may start, with its setting on and the fixture's grant in place.
fn permitted() -> Feeder {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder
}

/// A commit on top of the checkout that origin's main does not have.
fn unpublished(feeder: &Feeder) -> String {
    git(
        &feeder.at(""),
        &["commit", "--allow-empty", "-qm", "not released"],
    );
    grant::head(feeder)
}

/// A string that only looks like a decision id starts no writer.
#[test]
fn a_decision_that_is_not_in_the_log_stays_dry() {
    let feeder = permitted();
    feeder.write(SETTING, ON.replace("D-7711", "D-9999"));
    assert_stays_dry(&feeder, "decision_missing");
}

/// A row that a later one retires, or that says it is withdrawn, permits nothing.
#[test]
fn a_withdrawn_decision_stays_dry() {
    for retirement in [
        None,
        Some("This supersedes D-7711."),
        Some("This withdraws D-7710 and D-7711."),
    ] {
        let feeder = permitted();
        let granted = format!("Feeder-Live: fixture-writer {}", grant::head(&feeder));
        let rows = match retirement {
            Some(retirement) => row("D-7711", &granted) + &row("D-7712", retirement),
            None => row("D-7711", &format!("Withdrawn. {granted}")),
        };
        grant::publish(&feeder, &rows);
        assert_stays_dry(&feeder, "decision_withdrawn");
    }
}

/// Live admission sees the Keeper withdrawal even when the old log still grants starts.
#[test]
fn keeper_grant_overrides_the_log_and_can_be_withdrawn() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    let feeder = permitted();
    feeder.write(
        ".config/plangraph/site.toml",
        "[keeper]\ndecision_source = \"keeper\"\n",
    );
    let grant = row(
        "D-7711",
        &format!("Feeder-Live: fixture-writer {}", grant::head(&feeder)),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    feeder.write(
        "keeper-url",
        format!("http://{}", listener.local_addr().unwrap()),
    );
    let responses = [
        grant.clone() + &row("D-7712", "This supersedes D-7710 and D-7711."),
        grant,
    ];
    let server = std::thread::spawn(move || {
        for document in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /v1/decision_document "));
            while !line.trim().is_empty() {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            let body = serde_json::json!({"source":"keeper", "partial":false, "withheld":0, "document":document});
            let body = body.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    assert_stays_dry(&feeder, "decision_withdrawn");
    let (_, admitted) = scheduled(&feeder);
    assert_eq!(admitted["decision"], "spawned", "{admitted}");
    server.join().unwrap();
}

/// Only one exact token in the decision cell of the row grants, and only for this computer.
#[test]
fn a_row_without_a_grant_for_this_computer_stays_dry() {
    let feeder = permitted();
    let head = grant::head(&feeder);
    let elsewhere = format!(
        "| D-7711 | plangraph | Live starts. | operator | Feeder-Live: fixture-writer {head} |\n"
    );
    for (rows, held_by) in [
        (row("D-7711", "Live starts."), "decision_grants_no_start"),
        (elsewhere, "decision_grants_no_start"),
        (
            row(
                "D-7711",
                &format!("Feeder-Live: fixture-writer {}", &head[..12]),
            ),
            "decision_grants_no_start",
        ),
        (
            row("D-7711", &format!("Feeder-Live: other-host {head}")),
            "decision_names_another_host",
        ),
    ] {
        grant::publish(&feeder, &rows);
        assert_stays_dry(&feeder, held_by);
    }
}

/// The installed release must hold the granted commit and be a release from main.
#[test]
fn a_release_without_the_granted_commit_stays_dry() {
    let feeder = permitted();
    let later = unpublished(&feeder);
    let granted = format!("Feeder-Live: fixture-writer {later}");
    grant::publish(&feeder, &row("D-7711", &granted));
    assert_stays_dry(&feeder, "granted_commit_not_in_release");

    grant::install_release(&feeder, &later);
    assert_stays_dry(&feeder, "installed_release_not_on_main");

    std::fs::remove_file(feeder.at(grant::RECEIPT)).unwrap();
    assert_stays_dry(&feeder, "installed_release_unknown");
}

/// A receipt whose binary was replaced does not say what is installed.
#[test]
fn a_replaced_binary_leaves_the_release_unknown() {
    let feeder = permitted();
    feeder.write(".local/bin/plangraph", "#!/bin/sh\nexit 1\n");
    assert_stays_dry(&feeder, "installed_release_unknown");
}

/// A log that cannot be read, or that no setting names, permits nothing.
#[test]
fn an_unreadable_decision_log_stays_dry() {
    let feeder = permitted();
    std::fs::rename(feeder.at("log-origin.git"), feeder.at("gone")).unwrap();
    assert_stays_dry(&feeder, "decision_unreadable");
    feeder.write("fixture.env", "");
    assert_stays_dry(&feeder, "decision_log_unconfigured");
}

/// A release that moved on from the granted commit keeps the permission.
#[test]
fn a_later_release_on_main_keeps_the_grant() {
    let feeder = permitted();
    let later = unpublished(&feeder);
    git(
        &feeder.at(""),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    grant::install_release(&feeder, &later);
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
}
