# WEB-SAVE-PROOF

- plan_source. Batch brief ui-14, part 1. No keeper item holds it; its commits cite `plangraph:PG-ANSWER-UI`.
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 87ab947a123313208fa7de4f534f9ba534950ddf4b9f24b3bc4f69cdad6bf887
- tree SHA-256. dfe1550031a29cb2f4d4103f760e7f8ff14c8816e169ec5c44ea10aea6e8c3e5
- evidence_after_deploy. The owner repeats a save through the deployed login after rollout.

## Objective

The owner can rely on "saved": the answer is in the keeper, stays over reloads and restarts, is stored once
and is read back by the command an agent uses.

## Decision sources

- Owner, batch brief ui-14: prove a save over the whole way that we own.
- `docs/specs/PG-ANSWER-UI.md`: the doors, the stored rows, the repeat rule.

## Tests

- E1, E2 `rust/plangraph-cli/tests/owner_web/kept.rs`, run in the first UI shard and locally:
  `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --features web-save-proof --test owner_web -- --exact kept::a_save_is_kept --nocapture`.
  Real browser, built page, a test proxy that does what `deploy/keeper-proxy/nginx.conf` does, the service
  behind its unix socket as a process of its own, the real keeper daemon on a scratch PostgreSQL.
- E1 The UI shard runs the prebuilt executable with its checked dist and Chromium. The fixture
  starts its own PostgreSQL and Keeper inside the existing build jail. The launcher confirms the
  proof is present and active before running it and streams diagnostics within the same deadline.
- E2 One part cannot be the installed command: `plangraph owner serve` admits only a peer of another user id,
  and a second user id needs root. The test serves with the library's `bind` and `serve` and admits its own
  user; it also starts the real binary on the same configuration and sees that it closes the test's user.

## Non-goals

The login proxy itself, TLS between the proxies, the publisher's timers.

## Acceptance

E1: in the browser an answer is saved, stays after a reload and after a restart of service and keeper, is
printed by `plangraph owner answers`, and a change leaves one answer in effect. E2: with the keeper down the
page says the outcome is not known, and the repeat stores it once; so does a lost reply.

## Dispatch prerequisites

hold: none
