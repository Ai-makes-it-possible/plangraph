# PHASE-HOSTS-RUST-1

plan_source: supplied keeper digest for plangraph:PHASE-HOSTS-RUST-1 and D-7266 and rule 3.1
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 98739113aec089e6d1a3f46632ce9795e975e591b4654bd67dca78d42303d2c6
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Attach one reviewed revision and deployed/read-only validation per folded capability, with a protected queue record for any surviving delta.

## Objective

Reconcile the historical hosts Rust umbrella to protected-main delivery and deployment evidence for all seven folded capabilities.

## Decision sources

D-5876 records historical PR #866 and the phase branch; D-5837 lists folded keys as evidence. D-5840 and D-5894 carry the phase authority and high-tier review premise. Apply D-7266 and `AGENTS.md::Branches and landing` for every surviving delta. Read PR #866's recorded head and disposition from the forge before attempting reconciliation. The pinned base already contains the core host tools, so verify exact coverage and deployed state before assuming any pending delivery.

## State and ownership

The attended merger owns one evidence packet for the umbrella. Map each folded key to its implementation path, main commit and live or read-only evidence. Preserve historical review artifacts and require their exact diff coverage before reusing them. Submit any residual work to the orchestrator for a scoped follow-up through the protected queue with the strict review tier for destructive hygiene, spawn transport and overflow. Require two witnessed non-writer families for a strict surviving part and its required delta review. An unknown PR or artifact stays unproved.

## Call paths

Use the original PR head only as a source of provenance. Map FLEET-SERIES-SAMPLER to `rust/worker-core/src/fleet_series.rs` and the bounded sample test, PACKAGE-HOST-BALANCER to `pg-package-host`, CODEX-HOST-READINESS to `pg-host-readiness`, REPO-CONFIG-DRIFT-ALARM to `rust/pg-repo-sync/src/drift.rs`, REPOS-IN-SYNC-RS-S1 to `pg-repo-sync`, HOST-DISK-HYGIENE to `pg-disk-hygiene` dry-run, and SPAWNER-HOST-OVERFLOW-AUTO to `rust/worker-core/src/host_overflow.rs`. Check registered install paths through `deploy/manifest.toml` where declared. Use inventory-defined fixtures or existing installed read-only checks; use recorded approved launch evidence for host transport.

## Reuse

Use the installed tools and [Fleet series history](../fleet-series.md) and [Package host readiness](../host-tools.md#package-host-readiness), `docs/placement-rules.md::Host readiness consumer contract`, and the existing tests below. Preserve actual completed slice dependencies. Keep folded capabilities in the evidence packet.

## Tests

Run the baseline Rust tests for bounded history, fresh/stale readiness, protected-worktree refusal, and ambiguity preventing a duplicate overflow launch. Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-repo-sync --test drift --test sync --test refresh --test preserve` for clean and wrong-identity behavior and sync/refresh/preservation parity. For PACKAGE-HOST-BALANCER run `pg-package-host --registry "$HOST_REGISTRY" --state "$SPAWN_STATE"` without `--spawn`, against the authorized fresh read-only inventory or an isolated ready-host fixture. `pg-package-host.rs::run` calls `package_placement::choose` for this mode. Require exit 0, JSON `host` equal to the expected eligible fixture or inventory ID, a nonempty `reason`, and the expected `refusals` for excluded hosts. With all hosts excluded, require exit 5, `host: null` and `reason: "queue: no host admits"` (`package_placement.rs::choose`). Required red-to-green evidence is from the original reviewed delta or any separately approved residual fix.

## Non-goals

Replaying PR #866 wholesale, duplicating landed Rust tools, reviving a per-PR GO or executing destructive hygiene for this readback.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test fleet_series --test host_readiness --test disk_hygiene --test host_overflow`, then `cargo test --locked --manifest-path rust/Cargo.toml -p pg-repo-sync --test drift --test sync --test refresh --test preserve` and the PACKAGE-HOST-BALANCER read-only check above. Close only after all seven rows identify verified main and deployment evidence and any residual strict changes clear current queue and review gates.
