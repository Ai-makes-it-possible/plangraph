# WEB-SAVE-PROOF

- plan_source. Batch brief ui-14, part 1. No keeper item holds it; its commits cite `plangraph:PG-ANSWER-UI`.
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. aa2a4428d31226292a5eebe3f1b33b2e3729642df3a58973233fe40aa792e43d
- tree SHA-256. 5960f7850928733285e91d578653554260d146e068796d90d0a56fe649dda3b4
- evidence_after_deploy. One answer of the test login on the test item, saved on the live page, printed by
  `plangraph owner answers --test` and absent from `plangraph owner answers`.

## Objective

The owner can rely on "saved": the answer is in the keeper, stays over reloads and restarts, is stored once
and is read back by the command an agent uses. The same way can be tried in production without the owner's name.

## Decision sources

- Owner, batch brief ui-14: prove a save over the whole way that we own; a test login for one item that can
  never speak for the owner.
- `docs/specs/PG-ANSWER-UI.md`: the doors, the stored rows, the repeat rule.

## State and ownership

- E3 `owner-web.toml` takes `test_login` and `test_key`, both or neither. `test_login` differs from
  `owner_login` also without regard to letter case; else the service does not start. Unset by default.
- E4 Rows of the test login are keeper messages of trace `owner-test`, to `owner-log`, which no session
  reads, with `kind: "test"`, `login` of the test login and `words` in place of `text`. Every reader of the
  owner's answers asks for `owner-answer` and never sees them. Its `msg_id` is derived apart from the owner's.

## Call paths

- E3 `serve.rs::admit` names who asks: owner, test or other. A `POST` of the test login passes only for
  `/next/api/answer` with the page's `Host` and `Origin`; `store.rs::handle` then gives it to
  `test_login.rs`, never to the owner's functions. The request's `key` and the item's key both equal
  `test_key`, so an old name or a moved item is refused.
- E3 `GET state` of the test login: `can_write: true`, its own answer of `test_key`, an empty order,
  `can_undo: false`, `test_key`. Nothing of the owner's rows is read for it.
- E4 `plangraph owner answers --test [--since SEQ] [--key KEY] [--json]` prints these rows; `--take` with
  `--test` is refused, and `--take` of their number says it is no answer in effect.
- E5 In production: an open question that waits for the owner is the test item; it is named in `test_key`.

## Reuse

The write, repeat, conflict and read-back path of `requests.rs` (`Session::write`, `repeat`, `prepare`) with a
second body type; the item rules of `store.rs` (`check_open`, `check_choice`, `question_digest`).

## Tests

- E3, E4 `rust/plangraph-cli/tests/owner_web/probe.rs`, against the stub keeper, in CI: each refusal
  (another item, an old name, order, undo, later, more, history, missing, double and joined `Remote-User`,
  foreign origin), what the test login sees, the commands, the two configuration refusals.
- E1, E2 `rust/plangraph-cli/tests/owner_web/kept.rs`, run by hand:
  `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test owner_web -- --ignored --exact kept::a_save_is_kept --nocapture`.
  Real browser, built page, a test proxy that does what `deploy/keeper-proxy/nginx.conf` does, the service
  behind its unix socket as a process of its own, the real keeper daemon on a scratch PostgreSQL.
- E1 Why by hand: it needs the built page, a Chromium, PostgreSQL server tools and psycopg in one job, which
  the Rust jobs of CI do not have.
- E2 One part cannot be the installed command: `plangraph owner serve` admits only a peer of another user id,
  and a second user id needs root. The test serves with the library's `bind` and `serve` and admits its own
  user; it also starts the real binary on the same configuration and sees that it closes the test's user.

## Non-goals

The login proxy itself, TLS between the proxies, the publisher's timers.

## Acceptance

E1: in the browser an answer is saved, stays after a reload and after a restart of service and keeper, is
printed by `plangraph owner answers`, and a change leaves one answer in effect. E2: with the keeper down the
page says the outcome is not known, and the repeat stores it once; so does a lost reply. E3-E4: the test
login's refusals hold by test.

## Dispatch prerequisites

hold: none
