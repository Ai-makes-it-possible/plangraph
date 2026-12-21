# LE-CODING-VM-DISK-FULL-FROM-LANE-AND-REVIEW-CARGO-TARGETS

- plan_source. Supplied keeper digest for `plangraph:LE-CODING-VM-DISK-FULL-FROM-LANE-AND-REVIEW-CARGO-TARGETS`.
- base commit. `38e38aaee`.
- card SHA-256. e425b3acef6f2891d13a4c7323e88ee799195ae353d286bfc8197b321b9baa01
- tree SHA-256. 2c9594dbf324aebe109bd2c8649abddc652dae1b14bce66fdc69ecc52c471cef
- evidence_after_deploy. On the authorized worker canary, record one ordinary workday of free space on the affected filesystem, redirect/refusal counts, private target accounting and any stop receipt. Compare the minimum with 30 GiB.

## Objective

Apply a configured disk admission floor to Rust-building runs and stop the verified fastest-growing build at the hard floor.

## Decision sources

D-6954/D-6959 explain the historical load and private targets. D-6967 retains load-balanced admission, with workstation first for heavy work. Use the item’s 30 GiB admission and 3 GiB hard-floor defaults for the affected controller worker profile. Sample the admitted Cargo mount as well as the constrained worktree/root mount when they differ. `rust/worker-core/src/work_disks.rs::mounted_space_before` already samples mount space. The cold-private-target placement spec owns creation and reclaim; this item adds accounting and emergency behavior to that same path.

### Open questions

- Q1. Which signal should terminate a build? Default: request supervisor cancellation and use its bounded escalation on the verified run group. Alternative: allow a direct supervisor-owned kill after the hard-floor observation with equivalent identity proof.
- Q2. How should the guard attribute a shared target’s growth when several builds are present? Default: report ambiguous growth and stop only a uniquely attributed run. Alternative: approve supervisor-level per-build I/O telemetry before enabling stops for shared pools.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

Use filesystem identity and canonical target paths, counting shared allocations once and private targets on the same device against the same budget. Compare two bounded samples before ordering growth. Select a verified active Rust build on that device only. Match run ID, current process identity and its owning supervisor again before stop; keep a stable receipt for repeat ticks or a dead/reused PID. Unknown or ambiguous ownership yields a visible refusal; preserve ordinary cleanup and admission protections.

## Call paths

E1. Native implement and review launch use the same mount-floor rule before start and let ordinary host placement consider another worker on `disk_low`. Preserve the immediate child-side check on writer turns. B1. The hygiene unit samples aggregate pressure and active target growth. X1. At the hard floor it sends one stop to the owning supervisor, reports run ID and remeasures free space. Safe idle cleanup can still run if policy allows.

## Reuse

Use `rust/worker-core/src/disk_hygiene.rs::cargo_targets` and the configured disk watermark observations. Keep signal and identity checks at the existing supervisor boundary. `rust/pg-spawnd/src/launch.rs:211` is the prepared launch seam. Coordinate overlapping target-scope changes with the cold-private-target spec.

## Tests

- E1 · changed · `rust/pg-spawnd/tests/placement_spawn.rs` · `rust_build_admission_redirects_below_profile_floor`. Use fixture worker mount samples immediately below and at the floor for both roles. Assert refusal with mount detail and placement on another eligible worker.
- B1 · new · `rust/worker-core/src/bin/pg_disk_hygiene/build_pressure.rs` · `allocated_disk_counts_live_private_and_shared_targets_once`. Drive hygiene with two distinct private allocations and shared alias paths and verify aggregate charge and private over-cap output.
- X1 · new · `rust/worker-core/src/bin/pg_disk_hygiene/build_pressure.rs` · `hard_disk_floor_stops_the_verified_fastest_build_once`. Fixture two growth intervals and fake supervisor control. Check chosen run, duplicate tick behavior and refusal on identity change or ambiguous attribution.

## Non-goals

Keep Cargo target isolation and idle-reclaim policies. The emergency path applies to verified builds only.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Move the new hard-floor handling and its tests into the pressure module to keep the oversized hygiene entry file from growing.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
