# DEPLOY-INSTALL-UNITS

- plan_source. `plangraph:DEPLOY-INSTALL-UNITS`, D-6826, D-7014. SHA-256 b94ba9c3c48d4784eb797f10e578496975db22b55fef78f0f2873988b5e2187b (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 7e626c02c7dfd5ba010c1216c4ffadd27bb0a5634cf6b3df05bfadbcada06d34
- tree SHA-256. 61a0ad04e13f1957dfe4af26a3839a1e8890bf5e52102229b658cbee7a369d9b
- evidence_after_deploy. On the keeper host after one release that changes the projector: `unit-activation.json` in the state folder names family `plangraph-projector` with a new time, and `systemctl --user show -p ActiveEnterTimestamp plangraph-projector` is after the install.

## Dispatch prerequisites

- Held at dispatch false

## Objective

After a release, a unit family whose definition or program changed is made to run the new one: the service behind a timer is started once, and a long-running service on the restart list is restarted. The result is recorded only after it succeeded, so a failure is retried by the next cycle.

Already on `main`, do not rebuild: unit files are copied, reloaded and enabled from the manifest at every release (`host_sync_release/units.rs`); a family with a missing env or config file is withheld and named (`unit_preconditions.rs`). Missing: an active service is never restarted, a timer service is not started after a change, and nothing records which revision a family runs.

## Decision sources

- Decided: a family's revision is the SHA-256 over each of its unit files (name and bytes at the released commit) and over the released digest of each `~/.local/bin` binary an `ExecStart` line names. A family whose `ExecStart` names none also takes the release commit.
- Decided: the record is `<state>/unit-activation.json`, one entry `{revision, activated_at}` per family, written family by family after its action succeeded. A missing entry, another revision or an unreadable file means act.
- Decided: only families this release installed, enabled and did not withhold or hold are acted on. A withheld family gets no record.
- Decided: a family with a timer and a `Type=oneshot` service runs `systemctl --user start SERVICE` once and waits at most 10 minutes for the job. A job that fails or has not ended is a failed start. `plangraph-host-sync` is skipped, because it is the running job.
- Decided: a long-running service is restarted only when its family is in the constant `RESTART_ON_CHANGE`. It is a constant, not a manifest key, because an installed older release refuses unknown manifest keys. Every other long-running family gets a record and no restart; `plangraph-keeper` keeps its guarded restart (`plangraph keeper-restart`), and `claude-daemon` is never restarted, because it holds sessions.
- Decided: a restart is successful only when the service is still `active` 10 seconds later.
- Decided: a failed start or restart prints `FAIL unit activation FAMILY: REASON`, writes no record and does not fail or roll back the release. A failed `daemon-reload` fails the install as today, before any record.

## State and ownership

- `host_sync_release/unit_apply.rs` (new) owns the revision, the record and the two actions. Publishing and enabling stay in `units.rs`.
- The release receipt is unchanged, so its check of installed units stays as it is.

## Call paths

- E1. `units::install` ends by calling `unit_apply::apply`, for a new release and for the `SAME release` path.
- E2. In the rollout cycle, a release that is already receipted calls `apply` with the receipt's unit records before `finish_cycle`, so a failure of an earlier cycle is retried.

## Open points

- O1. Which long-running services may a release restart by itself? Options: (a) only `plangraph-projector`; (b) also the Keeper, through its guarded restart; (c) every long-running family except `claude-daemon`. Default (a), because a restart of the others can break running work.

## Reuse

- `unit_plan` (family selection, `Activation`), `units::query`, `land::deploy_host::Sys`, `deploy_manifest::stamp::{committed_blob, sha256_bytes}`, `atomic::write`.

## Non-goals

- Restarting processes that no unit owns, or busy runs (`--apply-release-restart` stays).
- System-scope, template and rendered units.
- Wiring the unused journal in `deploy_manifest/install.rs`.

## Tests

In `rust/plangraph-cli/tests/host_sync_rollout/unit_apply.rs`, with the existing rollout fixture and its fake `systemctl`. All fail today: nothing restarts, starts or records.

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::unit_apply::a_changed_timer_family_starts_its_service_once. Asserts B1's single start and the record. A start job that is accepted and then fails leaves no record, and the next cycle starts it again.
- X2. E2, changed. cargo target plangraph-cli::host_sync_rollout::unit_apply::a_failed_restart_is_retried_by_the_next_cycle. Asserts B2's two cycles with unit files already equal.
- X3. E1, changed. cargo target plangraph-cli::host_sync_rollout::unit_apply::an_equal_record_does_nothing_and_an_unreadable_one_acts. Asserts B3's two cases.
- X4. E1, changed. cargo target plangraph-cli::host_sync_rollout::unit_apply::a_withheld_family_and_a_failed_reload_leave_no_record. Asserts B4's missing env file and reload failure.
- X5. E1, changed. cargo target plangraph-cli::host_sync_rollout::unit_apply::the_keeper_and_unlisted_services_are_not_restarted. Asserts B5's calls.

## Acceptance

Command for X1 to X5: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_sync_rollout -- unit_apply`. The whole `host_sync_rollout` test must pass.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A changed timer family runs once and is recorded. | X1 |
| B2 | E2 | A failed restart is retried and then recorded. | X2 |
| B3 | E1 | An equal record does nothing; a missing or broken one acts. | X3 |
| B4 | E1 | A withheld family or failed reload has no record. | X4 |
| B5 | E1 | The Keeper and services off the list are not restarted. | X5 |
| B6 | E1 | The projector runs the new release on the keeper host. | judged: needs a live release / the record and a start time after the install / `unit-activation.json` and `systemctl --user show` |
