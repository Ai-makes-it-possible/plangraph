# DEPLOY-F3-DISK-HYGIENE-INSTALLABLE

- plan_source — Supplied keeper digest for `plangraph:DEPLOY-F3-DISK-HYGIENE-INSTALLABLE`. Reused the spec at `bc5ac40e0`. Router decisions checked in the data ledger at `fd59ea8b`.
- base commit — `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256 — `f4e97323fcd9abba0154cb33cac73254b67d3fab763b56f3e0be054e82298e60`.
- tree SHA-256 — `04b3fb8cc5c4f97941e960ad2aa4ea2b90be87951d88766f686da278eca3b54b`.
- evidence_after_deploy — Attach the two designated workers' release receipts and clean, read-only checks. Attach the WSL system-unit readback and the old-timer disposition under a scoped deploy approval.

## Objective

Prove that the disk-hygiene user timer and the WSL cache guard system timer can be installed from main on the assigned workers using the existing installers, without hand-editing configuration or unit files.

## Decision sources

- D-6658 is the original dry-run refusal. D-6688 and D-6689 record the merged preparation. D-6795 raised the priority after a disk-full incident. D-6845 recorded partial rollout at the time. Keep D-6842 as keeper-linked priority context; it grants no installation. See the decision ledger at `router/docs/decisions-log.md:393`, `:396`, `:443`, `:549`, `:550` and `:579`. Current application follows the main-to-merge-queue route in D-7266 and D-7267, the live-step approval in rule 5.9 and scheduled publication for existing user deployments from D-7029 and D-7280. D-7207 governs new Rust code and Rust tests.
- The original claim that the binaries and environment generation were absent is historical. Commit `18dd87c0e` added the install preparation. On this base, both crates mark their binaries in `rust/worker-core/Cargo.toml:17` and `rust/pg-spawnd/Cargo.toml:9`. The manifest declares `pg-disk-hygiene` for all applicable workers as a user unit and `pg-wsl-cache-guard` for WSL as a system unit (`deploy/manifest.toml:124`, `:325`, `:391`). The host policy's named Windows-memory entry supplies a positive floor, default 20480 MiB. Preserve these scopes, selectors and the operator's effective floor (`rust/plangraph-cli/src/host_sync_wsl.rs::floor`).
- The disk service consumes `PG_REPO`, `PG_WORKTREES` and `PG_PINS`. Its explicit environment file order is `plangraph.env`, `host-link.env`, legacy disk settings, then disk-service settings. The last file wins on overlapping keys. The guard uses the explicit system environment file and the privileged program named by its ExecStart. Use the same root binary predicate as the installer: a regular non-symlink file owned by root, with an executable bit and no group or other write bits (`deploy/systemd/pg-disk-hygiene.service:6`, `deploy/systemd/pg-wsl-cache-guard.service:6`, `rust/plangraph-cli/src/host_sync_wsl.rs::check_root_binary`).

## State and ownership

Host-sync publishes the user release. Its disk environment installer preserves an existing service-specific or legacy file. The privileged operator owns the guard's root copy, environment and system units. The guard installer preserves an existing floor file, so report malformed existing settings for the owner instead of rewriting them. A fresh pins file and usable configured worktree roots belong to the worker setup. The process reader is separately promoted and verified through the existing host-sync procedure. The deploy check reads metadata and configuration. A first-cycle release receipt and guard sample supply runtime proof under separate approval. Incomplete installations stay visible on repeated checks (`rust/plangraph-cli/src/host_sync_env.rs::install`, `rust/plangraph-cli/src/host_sync_wsl.rs::install`, `docs/host-tools.md:119`, `deploy/systemd/README.md:319`).

## Call paths

- Reuse scheduled host-sync publication for the user release, `host-sync --install-env disk-hygiene` for missing user settings, and the authorized root promotion plus `host-sync --install-wsl-guard POLICY HOST` for the system family. The guard applies only when configured for Windows memory on a WSL worker. Record the guard as inapplicable on a native-Linux worker and still check its disk family. Use current registry assignments, including the two hosts named by the keeper. `rust/plangraph-cli/src/host_sync.rs::run_cli`, `rust/plangraph-cli/src/host_sync_wsl.rs::run`, `rust/plangraph-cli/src/land/deploy_derive.rs::unit_family`.
- Extend explicit `land-train deploy-host --op check` for the named guard unit or timer. The current checker follows absolute paths but checks only generic executability and presence of a referenced value, so it can accept an unsafe root binary or a nonnumeric or zero floor. Resolve the unit's explicit env file and ExecStart path in the same system root and additionally validate the effective `PG_WSL_FREE_MB` as a positive `u64`. Use `MISSING binary` for the existing predicate failure and `MISSING env PG_WSL_FREE_MB` for missing or invalid values, preserving sorting and the failing exit code. Keep generic disk-family checks, including variable references and paths. A repo unit template and complete prerequisite check can pass before the units are copied. Read back actual installed unit and timer state as separate deploy evidence. The explicit system check grants no access to user-unit install or restart paths. `rust/plangraph-cli/src/land/deploy_host.rs::Step::check`, `::run_cli`, `rust/plangraph-cli/src/land/deploy_host_check.rs::load_explicit`, `::check_command`, `::check_unit`.

## Reuse

Share the guard installer's root binary predicate and positivity rule. Use the existing environment parser and finding format. Inject the system root and file metadata through a Rust fixture seam below CLI dispatch, with the real root and real metadata fixed in production. Retain existing installer parsing and systemd validation. Update the runbook's existing operator section with the explicit check, host eligibility and timer readback. D-7029's scheduled disk release procedure and D-7280's controller-only bootstrap remain separate from the guard's privileged enrollment. `rust/plangraph-cli/src/host_sync_wsl.rs::check_root_binary`, `::tests::installed_guard_unit_verifies_with_root_binary_at_the_documented_path`, `rust/plangraph-cli/src/host_sync_plan.rs:298`, `deploy/systemd/README.md:332`.

## Tests

- `released_disk_and_guard_units_are_checkable_on_fixture_host` exercises `Step::check` with the repository unit bytes, the installed user binary, the shared disk environment installer, and the guard installer's fixture filesystem and metadata. Assert the effective paths resolve, both families are clean, and the fake command runner sees no service starts, timer changes or process-inventory call. Exercise legacy settings and precedence when both disk files exist. Keep the existing guard unit verification and successful floor preservation cases.
- `guard_dry_run_refuses_a_wrong_owner_or_missing_floor` exercises the same check with a missing, zero, negative, nonnumeric and overflowing floor, and with owner, symlink, directory, write-mode and execute-mode failures on an otherwise present root path. Assert exact findings, including when checking by timer name. Existing generic checks admit a writable executable and a zero floor. Keep the CLI's existing integration coverage for missing file, key and path diagnostics (`rust/plangraph-cli/tests/deploy_host_check.rs::the_host_install_dry_run_checks_environment_keys_and_paths`).

## Non-goals

Cleanup policy, capability enrollment, the systemd deployment manager, site policy and the live cutover stay with their existing owners. The spec adds a Rust read-only preflight, with the existing installers as the mutation paths.

## Acceptance

Run the card's Rust checks on Linux with systemd tooling. Record the clean preflight for each applicable family, release identity and configured pins. Under a separately authorized deploy step, verify the guard's root binary against the same released artifact, check its effective positive floor, read the unit and timer scopes and first completed sample, then retire the superseded site-local WSL timer only after the replacement is verified. Check legacy disk-clean timer overlap on the other designated worker and record its disposition. A site prerequisite or unapproved live cutover remains pending.
