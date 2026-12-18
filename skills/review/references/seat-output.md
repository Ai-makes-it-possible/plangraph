# CLI and legacy merge-delta output

## Ordinary CLI seat

For `plangraph review` without the explicit PASS/FAIL binding, end with
`HEAD: <full sha>`, then `TEST-GAMING: no` or `TEST-GAMING: yes`, then
`VERDICT: PASS` or `VERDICT: REQUEST_CHANGES`, each on its own line.

## CLI binding

Use this binding only when the launcher explicitly supplies it. If native `ACCEPT` and
transport `PASS` are both mandatory, report the incompatible consumers to the launcher
and request a compatible seat.

Give a changed-path citation and real `FILES READ:` paths. End with the full `HEAD:` SHA,
then one `VERDICT: PASS` or `VERDICT: FAIL`, each on its own line. The final line is exactly one
`TEST_GAMING: no` or `TEST_GAMING: yes`, with an underscore. A PASS requires `TEST_GAMING: no`.
If producer instructions disagree, report the conflict to the launcher. Keep to the
binding's format and treat refusals as missing evidence.

## Legacy merge-delta approval

Only a legacy merge-delta approval ends with consecutive `HEAD: <full sha>` and
`VERDICT: PASS` lines. For a blocking legacy merge-delta finding end with
`HEAD: <full sha>` then `VERDICT: REQUEST_CHANGES`. Withhold approval.

## Seat result and corrections

Use the exact full head, without shortening or redaction. Report incompatible
instructions to the launcher. Preserve the verdict, severity and evidence as emitted by the seat.

In force when item G3 lands. Emit the single Rust grammar supplied with the seat.
The driver consumes its typed result after the old parsers and their callers are retired.
Keep proof checks separate. Allow one correction on a resumable seat only for a listed
format error. A verdict change or added citation requires a full review.
