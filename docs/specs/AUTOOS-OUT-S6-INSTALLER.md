# AUTOOS-OUT-S6-INSTALLER

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title ff97b2fae6ef6b3407160dc1a715757e8d8b4320269a72e1261b1e8f50eb5750
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 9b33a41db58ec2baab0a2d4ca77fb1d866ee84bbc179ec2d2919b624ff0eb4d0
- tree SHA-256. cc58d6cdf299c33ac10b8bfcdc59c52ffbd28d2af41351c95e8c4b21d394ab3c
- evidence_after_deploy. Attach fresh-fixture, consent and repeat-run proof. Any real package-manager run is separately authorized.

## Objective

Make Linux and WSL bootstrap use a consent-gated Rust package installer that finishes and verifies a fresh installation.

## Decision sources

Closed PR #868 supplies the package selection and installer reference. D-7207 supersedes its Python permission. `deploy/bootstrap.sh:131` constructs arguments for the existing AutoOS setup branch with `--yes`. The entry must only do that after explicit apply consent. `deploy/README.md:62` identifies the two maintained bootstrap entry points. Preserve the current bootstrap's independent catalog, watchdog, enrollment and Omnigraph flows. `rust/plangraph-cli/src/setup.rs::run_selected` and `docs/host-tools.md:50` govern file and artifact components such as sccache. The new executor owns system package-manager actions and uses no duplicate setup manifest or file installer.

## State and ownership

The operator owns package-manager privilege and apply consent. Dry-run and check perform detection only and leave no installer lock, package modification or bootstrap registration. Apply serializes the operation per target user, verifies each successful step, and stops on failure. A retry detects already-installed verified components. Require additional explicit consent for the reference's unpinned vendor installers if they remain selected. Download with bounded time and size, HTTPS-only redirects and private temporary regular files. Clean temporary files on all outcomes and run no streamed script.

## Call paths

Add native `plangraph install [--only LIST] (--dry-run | --check | --yes)` for system packages at `rust/plangraph-cli/src/port_commands.rs::dispatch`. Route Linux bootstrap and PowerShell's selected WSL distro to the same installed Rust executor. Check consent and selections before package manager preparation. Preserve diagnostics distinguishing drift, bad invocation, execution/verification failure and successful completion. Require a Linux/WSL branch in the Rust implementation and explicit unsupported-platform output elsewhere.

- E1. Installed package CLI.
- E2. Linux and Windows bootstrap package handoff.
- E3. Bootstrap registration after installation.
- E4. Installed CLI invalid invocation.

## Reuse

Use `rust/worker-core/src/host_command.rs::capture` for bounded commands. Share the apply, check and dry-run mode vocabulary from `rust/plangraph-cli/src/setup.rs` while leaving its file and artifact dispatch intact. `deploy/requirements-host.json` owns package selection. Retain the existing `autoos_components.core` and `autoos_components.agents` keys and pinned members, including delegated capabilities. Extend the schema additively and select only the entries classified as native packages here.

Put an injectable command runner and single-hop download transport behind an internal Rust installer function. Production injects the real runner and transport with fixed command resolution and no fixture flags or environment override. The installer validates the scheme before each request and resolves each redirect itself. A test transport returns a redirect location or bounded byte stream without a connection. Assert no second transport call for an HTTPS-to-HTTP redirect, successful bounded HTTPS redirect, rejection on time and size exhaustion, and temporary-file cleanup. The runner records package invocations and can fail any step; bootstrap fixture tests capture the Rust arguments at the existing installed CLI boundary. Exercise existing CLI integration conventions under `rust/plangraph-cli/tests/cli.rs`. Translate the applicable archived Python test cases into Rust fixtures. Keep existing Python files read-only.

## Tests

- X1. E1, changed. cargo target install::install_with_consent_and_recheck. Asserts B1's observable result. File rust/plangraph-cli/tests/install.rs — new.
- X2. E2, changed. cargo target bootstrap_install::bootstrap_forwards_consent_to_target_platform. Asserts B2's observable result. File rust/plangraph-cli/tests/bootstrap_install.rs — new.
- X3. E3, changed. cargo target bootstrap_omnigraph::bootstrap_registers_after_required_install. Asserts B3's observable result. File rust/plangraph-cli/tests/bootstrap_omnigraph.rs — changed.
- X4. E4, changed. cargo target cli::install_validates_invocation. Asserts B4's observable result. File rust/plangraph-cli/tests/cli.rs — changed.
- Not in the card yet, carried from `skills/host-setup`: a regression check for the W3b work-disk step (`skills/host-setup/references/windows.md`). It must fail against a block that reads the UUID twice, where the read for the check returns a UUID and the next read returns nothing. It must also fail when a different ext4 image with `discard` is mounted on `/mnt/wsl/pgwork`, and no `<img>.uuid` is written when no UUID is read.


## Non-goals

Native Windows package installation, live package changes in this slice, and AutoOS vendor setup remain outside the port.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Invoke the real CLI with package manager and download fixtures. Cover fresh install, repeat, drift-only checks, missing consent, missing dependency, timeout and verification failure. Test the HTTPS-to-HTTP refusal, HTTPS redirect and byte cap through the injected transport. Compare fixture writes and package invocation order. | X1 |
| B2 | E2 | Drive Linux and Windows/WSL bootstrap against owned fixtures. Check argument propagation, no package call without consent, correct target distro, fatal package errors and no false completion. | X2 |
| B3 | E3 | Drive the real bootstrap's existing Omnigraph flow with a Rust installer fixture and ensure a failing required package step precedes registration. | X3 |
| B4 | E4 | Call the installed CLI with invalid install options, check usage and assert no state creation. Keep checks for unshipped commands in the same fixture. | X4 |

Map Haiku 5 and MiMo Pro 4, 6, 7 to failing-first assertions or documented non-reproductions after Q1. Keep review, CI and GO evidence attached. Disposable fake-host acceptance proves the entry points. Record real fresh-host proof only when separately authorized.

Run the card check. Test rows X1, X2, X3, X4 appear in the card command and tree. Also run the existing requirements and bootstrap regressions unchanged. `tests/test_spawner_catalog_db.py::test_deploy_requirements_and_bootstrap_scripts` pins the group keys, member compatibility and script checks. The watchdog and enrollment suites cover the preserved bootstrap doors independently of Rust test selection.

The PR #868 slices share the CLI declaration, command dispatch, CLI tests and command catalog. Rebase each slice against the current contents and merge the additions by command, including any landed S3 registration. S2 and S5 also share the setup manifest.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which findings export supplies the four bodies? Default: attach the original bodies before dispatch and bind them to failing assertions. Option B: obtain owner-approved substitute evidence if the archive cannot be recovered.
- Q2. What is the consent UI at the existing bootstrap entry points? Default: an explicit apply switch forwarded to Rust, with preview available unattended. Option B: an interactive confirmation plus an explicit noninteractive switch. Preserve automation only after the owner selects the contract.
