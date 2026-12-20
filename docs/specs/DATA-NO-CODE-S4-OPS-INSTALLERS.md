# DATA-NO-CODE-S4-OPS-INSTALLERS

plan_source: supplied keeper digest and router rule 6.2a
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 211e96c80b80863f24e7dc18f1f9630bb54cc5943c2bb1e20ef4977102fd4c4e
tree SHA-256: 94c6e3add07bd42d3b0089e7db9cacdab2557aad69b335268863a31af4a31b9a
evidence_after_deploy: Record installer check, command-name and unit readback per affected role before paired cleanup.

## Objective

Retire executable installer logic from the data checkout by moving active host setup to the one Rust installer and removing retired installers after caller verification.

## Decision sources

The digest calls for INSTALLER-HOST-PACKAGES and the SU-CORE manifest. Router rule 6.2a (D-4660 and D-5950) requires backup readiness before data retirement and an archived read-only data repository at the end. Use the current `setup/manifest.toml` and `rust/plangraph-cli/src/setup.rs::run_selected` as the installer entry. The current manifest has only environment, build and cache entries. Read the installer consolidation item before activation and use its manifest as soon as it lands. D-7207 freezes Python. The operator's parity rule requires reading the old code and its tests before porting an active behavior.

## State and ownership

Installer components use explicit host roles and platform from the site profile and the existing deploy manifest for unit file and binary ownership. Plan and check are read-only. Apply stages file writes, preserves existing site settings, retains ownership and permissions, and reports what is already correct. A failed step leaves its predecessors verifiable and never enables a half-installed unit. Restore only files and unit state changed by that step on failure. Retrying converges. Host-specific values and environment stay in site configuration.

## Call paths

Inventory the data checkout's tracked `router/ops` and installer commands under `router/bin` from one recorded tree. Include explicit interpreter invocation of files without executable mode, unit Exec fields, timers, setup/handoff docs and live installed consumers. Use one disposition per path. The base candidates and verification steps are:

| Legacy path | Installer disposition and verification |
| --- | --- |
| `router/ops/install-host-watchdog` | Reuse the deploy manifest's watchdog family and existing Rust install transaction. Prove unit files, enablement, intended role and repeated apply match current behavior. Retire the wrapper after readback. |
| `router/ops/oom/install.sh`, `oom/earlyoom`, `oom/oom-notify`, `oom/oom-score-helper`, and their units | Reuse the checked-in earlyoom regex configuration and existing component where available. Port active setup, notification and scoring behavior to the OOM installer component and Rust entry points. Verify the old owner/UID and PID identity safeguards, mode and unit-state rollback. A notification or helper without consumers can be retired with negative caller evidence. |
| `router/ops/mcp-shared/repoint.py`, `smoke.py`, `loopback.cjs`, and paired units | Verify installed consumers and current endpoint management. Retire a superseded repoint operation with readback of the replacement. For active entry points retain the existing names via the native installation and move the behavior to the MCP installer component. Preserve atomic file edits, eligible-server conditions, path/mode behavior, protocol initialization and a real smoke result. |
| `router/bin/install-delegation-block` | Check current instruction deployment for the same section. Port any still-used entry to a setup component with dry-run, idempotent replacement, backup and a local apply mode. Distributed provisioning delegates to existing host inventory orchestration. |
| `router/ops/systemd` and `router/ops/retired` | Map timers, services and drop-ins to the canonical deploy family or retiring item. Verify old Exec targets have no live consumers before deletion. |
| Other tracked JSON, instructions and reference files | Record consuming owner and transfer configuration or documentation to its owning system, or delete with consumer evidence. Record each path in the inventory. |

Activate via the existing `plangraph setup apply/check --component` dispatcher, with packages and service changes declared through its manifest. After host readback shows the Rust binaries responding through the original command names, delete the old scripts and affected tests in the paired data-repo change. Preserve tests covering independent capabilities. Require backup readiness and host-package installer definitions before removal.

## Reuse

Use `rust/plangraph-cli/src/setup.rs::run_selected`, `deploy/manifest.toml`, `deploy/earlyoom/prefer.regex` and `deploy/earlyoom/avoid.regex`. The data baseline supplies `router/ops/mcp-shared/repoint.py::transform`, `router/ops/oom/oom-score-helper::apply`, `router/ops/mcp-shared/test_repoint.py`, `router/tests/test_oom_score_helper.py`, and the watchdog, recycle and repoint suites. Use the existing Rust unit installer and package adapters instead of a new shell or Node runner.

## Tests

Rust setup contracts drive planned/apply/check behavior with a fake package and unit service, exercising roles and platform filtering, no writes in dry-run, repeated applies, missing packages, and compensation when files install but unit start fails. Carry each original case with its source test ID into the Rust fixture inventory. Include unchanged unrelated MCP entries, atomic replacement and modes, delegation-block backups, retired timers with no executing reference, and OOM identity reuse and forged-session negative cases. The paired repository inventory check fails on any executable legacy path lacking a disposition or a test row for live behavior.

## Non-goals

The archive itself, moving rule and decision data, or introducing parallel host setup commands.

## Acceptance

Run the Rust installer parity tests and record every covered legacy path and its test or retirement evidence. Attach one passing plan/check and command-name readback per affected role. Coordinate shared deploy-manifest edits with DUP-GATES before either candidate is activated. Remove old executables and their ported tests only after that readback and attach both repository revisions.
