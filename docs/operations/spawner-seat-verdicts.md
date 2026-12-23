# Route seat verdicts

A review that the `pg-spawnd` daemon starts counts at landing with no step by hand. This is on when the daemon has `PG_URL`, `PG_TOKEN_FILE` (a `router` or `spawner` token) and `PG_REVIEWER_TOKEN_DIR` (one `reviewer-<family>.token` for each serving family). Deploy `pg-spawnd` and `plangraph` together: the daemon calls `plangraph keeper-outbox`.

A seat can vote when it has an item key and its card names the head in `diff_ref`; a card with no named head judges no commit and is not admitted. Split parts, shadow seats and a native writer's own review seat never vote this way.

1. Before launch the daemon asks the Keeper to admit the seat (`keeper-outbox seat-admit`) and saves the reply in `request.verdict_binding`. When the item is not in review, or the Keeper has no such item, no verdict can count: the seat starts without admission and the record says why in `seat_verdict_skipped`. When the Keeper refuses the admission of an item in review (the head must be its verified commit) or cannot be reached, the seat is not started and the record says `seat_admission_refused`.
2. When the run has ended, the daemon takes one decision and saves it in `seat-verdict.json` of the run directory, before any request. A vote needs a completed run with exit 0, the admitted head in one `HEAD:` line, a checked verdict, a serving witness with a normal finish, a family that is independent of the writers, and at least one finding line (`SEVERITY path:line - text`) on a path of the reviewed change. A pass also needs a `FILES READ:` line that names such a path, `TEST-GAMING: no`, and a `TESTS:` line where the leg can run tests. A blocking finding turns a pass into a request for changes.
3. Without a vote the file holds `no_vote` with the reason, and nothing is sent. An empty answer and a pass with no finding are such cases.
4. A vote is bound and posted with `keeper-outbox seat-verdict`. The Keeper's answer, a receipt or a refusal, is saved in `seat-verdict-delivery.json`. While the Keeper cannot be reached the same request is sent again, at most every five minutes. A daemon restart continues from the markers in `<state>/seat-verdicts`.

A saved decision is never replaced. When it differs from what the run record now says, nothing is sent and the delivery file says `held`.

The Python spawner keeps its own verdict path, described in [the spawner guide](../SPAWNER.md#writer-result-finalization).
