# WRITER-CLONE-POOLED-WARM-TARGET

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 68b4f977adbdcc1f6f65ae187ddb1a60d2fc84daa6855f4f7e16d174b48aab60 identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 47868551193a36f389edd9125e02ec03c46f752486d60bbd6de6570e5018a120
- tree SHA-256. 234e73b8cb3ff3b3ada28c519c2ee0ef4503ae4587a7a4f19d8fc0d3ecc12af6
- evidence_after_deploy. Compare matched cold and warm plangraph-cli checks before and after under the same toolchain and writer load. Report target and build paths, slot waits, peak pool bytes, fallback/refusal counts and compile work per round.

## Objective

Give manually launched and run-native writer clones exclusive, reusable Cargo pool slots across their review and fix rounds.

## Decision sources

- The supplied observations describe private clones, an empty compiler wrapper and one cold/warm comparison. Treat them as leads for a paired baseline, using the evidence-acquisition skill. The installed session launcher can inherit a target or select a shared primary (`session/cargo_env.rs::target_env`). Native launch already creates a per-run pooled path and reclaims it at terminal outcome (`native_writer_cargo.rs::end_cargo_target`). The two reuse specs establish precedence for shared placement and retention.
- Resolve the existing validated build mount, canonical repo and checkout identity and stable writer identity. Use the actual assigned slot path for both `CARGO_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR`, keeping the configured primary as the placement hint. Existing child tooling must use that lease, avoiding a second lease or fallback to a private checkout target. Bound job counts through `cargo_pool_command.rs::configure_build_command`.
- Open question. What is the operator entry for independent interactive clones? Default option is to enter the existing `pg-spawnd hand-run` foreground or transient-unit command, or the managed writer session, before tool work. The other option is an approved extension to the current launcher for direct shell entry, re-scoped before dispatch. Clone creation alone cannot hold a live process lease for a later independent shell.
- Open question. What is the saturation policy? Default option is bounded wait or named capacity refusal with the existing pool limits. The other option is an approved host-specific increase through the existing slot configuration, measured against headroom. Retain one exclusive assignment per live writer. An unleased private target is outside either option.

## State and ownership

Keep one durable writer-to-slot binding across resume and fix rounds while the checkout identity remains valid. The live launcher or native supervisor holds the exclusive lease for actual users, and the ownership record covers the handoff gap between rounds. Reopen the same verified slot on resume. On crash, preserve the binding until the existing terminal or stale-ownership checks establish that no process owns it. Release failed starts and completed owners, keeping reusable contents under normal cache policy. Enforce mount identity, non-overlap and admission in the existing pool. Reaping must skip currently bound and live leased slots and retain warmed output on ordinary sweeps. Pressure cleanup can reclaim eligible idle capacity under the current trim owner and must report the reason.

## Call paths

- E1. Manually started clones enter `pg-spawnd hand-run` for foreground and transient-unit jobs (`hand_run.rs::execute`, `run_unit_child`) or the writer session launcher (`session/mod.rs::run`, `session/cargo_env.rs::launch_env`). The unit child acquires ownership after forwarding inputs. The independent clone command prepares checkout objects.
- E2. Native writer and fix rounds acquire a lease through `native_writer_cargo.rs::lease_cargo_slot` and propagate both Cargo paths through the existing launch adapters.
- E3. Pool owner and trim entry paths use `cargo_pool.rs::acquire_slot_with` and the existing cap/admission and trim path.

## Reuse

Use `cargo_pool.rs::acquire_slot_with`, `SlotLease`, `cargo_pool_trim.rs` and `shared_target.rs` for existing lock, eviction and content policy. Read the stable-slot and duplicate-build specs before touching cleanup. Use the existing build environment and resource helpers, and keep `rust_build.rs` as the owner of compiler and job settings. Capture paired first/next-round checks with exact revision, package, command, host class, cache state, slot wait and result counts. Distinguish warm target reuse from compiler-cache requests.

## Tests

- X1. E1, changed. cargo target hand_run::hand_started_writer_clone_reuses_its_leased_cargo_target. Asserts B1's result that a foreground or transient-unit writer and the next round use the same target/build directories and preserve a warm marker.
- X4. E1, changed. cargo target fleet_launch_parity::fleet_launch_parity. Asserts B1's result that a resumed managed writer session reuses its original bound slot.
- X2. E2, changed. cargo target native_writer::run_native_fix_round_reuses_live_writer_cargo_slot. Asserts B2's result that independent native writer runs get different exclusive targets while the same writer's next round gets the prior slot.
- X3. E3, changed. cargo target cargo_pool::writer_binding_survives_trim_and_releases_terminal_capacity. Asserts B3's result that routine trim skips active and between-round bindings, while terminal reuse and capacity refusal use the existing pool.

## Non-goals

No second pool, compiler-wrapper policy change, unmanaged checkout cleanup, or changes to review target isolation.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Hand-started writer clone rounds share one managed warm slot. | X1 X4 |
| B2 | E2 | Native writer rounds reuse their assignment under concurrent admissions. | X2 |
| B3 | E3 | Slot caps, trim safety and recovery apply to writer slots. | X3 |
| S1 | E1 E2 | Paired host samples show real Cargo reuse and report concurrency and disk guardrails. | judged: requires warmed real builds / both launch paths record stable slots and comparable checks with observed cache behavior / private paired build logs and inventory |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
