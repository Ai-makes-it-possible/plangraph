use super::*;

#[test]
fn a_ready_digest_has_its_exact_predecessor_and_card_before_publication() {
    let home = Home::new();
    let old = "11111111-1111-1111-1111-111111111111";
    session(&home, "review-0001", old);
    session(&home, "review-0002", "ended");
    transcript(&home, "ended", &[answer("ended")]);
    let card = home.write(
        "private/handoff.card.md",
        "# review card · review-0001 · 2026-10-31T11:05Z\n",
    );
    let early = message("taken before the verified card");
    let late = message("taken after the verified card");
    transcript(
        &home,
        old,
        &[
            queue("enqueue", "01:00.000", &early),
            queue("dequeue", "01:01.000", ""),
            json!({"type":"user", "message":{"content":early}}),
            answer("early"),
            queue("enqueue", "06:00.000", &late),
            queue("dequeue", "06:01.000", ""),
            json!({"type":"user", "message":{"content":late}}),
            answer("late"),
        ],
    );
    home.program("bin/claude", "#!/bin/sh\nprintf '[]\\n'\n");
    let output = home
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["resume-digest", "--role", "review", "--tree"])
        .arg(home.root.path())
        .env("XDG_STATE_HOME", home.path("xdg-state"))
        .env("CLAUDE_CODE_SESSION_ID", "unpublished")
        .env(
            "PLANGRAPH_READY_DIGEST",
            json!(["review", old, card]).to_string(),
        )
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let page = String::from_utf8_lossy(&output.stdout);
    assert!(page.contains("taken after the verified card"), "{page}");
    assert!(!page.contains("taken before the verified card"), "{page}");
}

#[test]
fn a_ready_digest_uses_the_requesting_sessions_card_after_a_later_handover() {
    let home = Home::new();
    let old = "11111111-1111-1111-1111-111111111111";
    session(&home, "review-0001", old);
    let card = home.write(
        "frozen/handoff.card.md",
        "# review card · review-0001 · 2026-10-31T11:05Z\n",
    );
    home.write(
        "routing/launch/sessions/review-0002.json",
        &json!({
            "session_name":"review-0002", "session_id":"asking", "cwd":"/work",
            "predecessor_session_id":old, "predecessor_card":card, "card":home.path("work/handoff.card.md")
        })
        .to_string(),
    );
    carded(&home, "review", "review-0003", "10");
    let text = message("taken between these two cards");
    transcript(
        &home,
        old,
        &[
            queue("enqueue", "06:00.000", &text),
            queue("dequeue", "06:01.000", ""),
            json!({"type":"user", "message":{"content":text}}),
            answer("after"),
        ],
    );
    home.program("bin/claude", "#!/bin/sh\nprintf '[]\\n'\n");
    let carried = page(&home, "review", "asking");
    assert!(
        carried.contains("taken between these two cards"),
        "{carried}"
    );
}

#[test]
fn ready_digest_previews_before_publication_and_replays_after_verified_stop() {
    let home = Home::new();
    let old = "11111111-1111-1111-1111-111111111111";
    session(&home, "review-0001", old);
    session(&home, "review-0002", "ended");
    transcript(&home, "ended", &[answer("ended")]);
    let directory = "routing/launch/ready-fixture";
    let card = home.write(
        &format!("{directory}/review.card.md"),
        "# review card · review-0001 · 2026-10-31T11:05Z\n",
    );
    let pair = json!(["review", old, card]).to_string();
    let binding = home.write(&format!("{directory}/digest.json"), &pair);
    let early = queue(
        "enqueue",
        "06:00.000",
        &message("already queued for the predecessor"),
    );
    transcript(&home, old, std::slice::from_ref(&early));
    home.program("bin/claude", "#!/bin/sh\nprintf '[]\\n'\n");
    let read = || {
        let output = home
            .command(env!("CARGO_BIN_EXE_plangraph"))
            .args(["resume-digest", "--role", "review", "--tree"])
            .arg(home.root.path())
            .env("XDG_STATE_HOME", home.path("xdg-state"))
            .env("CLAUDE_CODE_SESSION_ID", "unpublished")
            .env("PLANGRAPH_READY_DIGEST", &pair)
            .env("PLANGRAPH_READY_DIGEST_FILE", &binding)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let first = read();
    assert!(
        first.contains("already queued for the predecessor"),
        "{first}"
    );
    assert!(
        first.contains("Preview") && first.contains("run the same command again"),
        "{first}"
    );
    transcript(
        &home,
        old,
        &[
            early,
            queue("enqueue", "07:00.000", &message("late queued order")),
        ],
    );
    let before_stop = read();
    assert!(before_stop.contains("Preview"), "{before_stop}");
    home.write(
        &format!("{directory}/digest.stopped"),
        "22222222-2222-2222-2222-222222222222",
    );
    let wrong_stop = read();
    assert!(wrong_stop.contains("Preview"), "{wrong_stop}");
    assert!(
        !wrong_stop.contains("Predecessor stop verified."),
        "{wrong_stop}"
    );
    home.write(&format!("{directory}/digest.stopped"), old);
    let after_stop = read();
    assert!(after_stop.contains("late queued order"), "{after_stop}");
    assert!(!after_stop.contains("Preview"), "{after_stop}");
}
