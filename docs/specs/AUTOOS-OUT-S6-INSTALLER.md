# AUTOOS-OUT-S6-INSTALLER

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title ff97b2fae6ef6b3407160dc1a715757e8d8b4320269a72e1261b1e8f50eb5750
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. d26fd22f6466165954467b61ef028ad4615949f80f6dfe21c5760f29dc45fe24
- tree SHA-256. 829990e125d250e6b5291271bb7b09fb323207ebb4dc4fa7d17a51fd1e75ee29
- evidence_after_deploy. Attach fresh-fixture, consent and repeat-run proof. Any real package-manager run is separately authorized.

## Objective

Make Linux and WSL bootstrap use a consent-gated Rust package installer that finishes and verifies a fresh installation.

## Decision sources

Closed PR #868 supplies the package selection and installer reference. D-7207 supersedes its Python permission. `deploy/bootstrap.sh:131` constructs arguments for the existing AutoOS setup branch with `--yes`. The entry must only do that after explicit apply consent. `deploy/README.md:62` identifies the two maintained bootstrap entry points. Preserve the current bootstrap's independent catalog, watchdog, enrollment and Omnigraph flows.

## State and ownership

The operator owns package-manager privilege and apply consent. Dry-run and check perform detection only and leave no installer lock, package modification or bootstrap registration. Apply serializes the operation per target user, verifies each successful step, and stops on failure. A retry detects already-installed verified components. Require additional explicit consent for the reference's unpinned vendor installers if they remain selected. Download with bounded time and size, HTTPS-only redirects and private temporary regular files. Clean temporary files on all outcomes and run no streamed script.

## Call paths

Add native `plangraph install --only ...` with dry-run, check and explicit apply modes at `rust/plangraph-cli/src/port_commands.rs::dispatch`. Route Linux bootstrap and PowerShell's selected WSL distro to the same installed Rust executor. Check consent and selections before package manager preparation. Preserve diagnostics distinguishing drift, bad invocation, execution/verification failure and successful completion. Require a Linux/WSL branch in the Rust implementation and explicit unsupported-platform output elsewhere.

- E1. Installed package CLI.
- E2. Linux and Windows bootstrap package handoff.
- E3. Bootstrap registration after installation.
- E4. Installed CLI invalid invocation.

## Reuse

Use `rust/worker-core/src/host_command.rs::capture` for bounded commands. `deploy/requirements-host.json` owns declared groups. Exercise existing CLI integration conventions under `rust/plangraph-cli/tests/cli.rs`. Translate the applicable archived Python test cases into Rust fixtures. Keep existing Python files read-only.

## Tests

- X1. E1, changed. cargo target install::install_with_consent_and_recheck. Asserts B1's observable result. File rust/plangraph-cli/tests/install.rs — new.
- X2. E2, changed. cargo target bootstrap_install::bootstrap_forwards_consent_to_target_platform. Asserts B2's observable result. File rust/plangraph-cli/tests/bootstrap_install.rs — new.
- X3. E3, changed. cargo target bootstrap_omnigraph::bootstrap_registers_after_required_install. Asserts B3's observable result. File rust/plangraph-cli/tests/bootstrap_omnigraph.rs — changed.
- X4. E4, changed. cargo target cli::install_validates_invocation. Asserts B4's observable result. File rust/plangraph-cli/tests/cli.rs — changed.


## Non-goals

Native Windows package installation, live package changes in this slice, and AutoOS vendor setup remain outside the port.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Invoke the real CLI with package manager and download fixtures. Cover fresh install, repeat, drift-only checks, missing consent, missing dependency, timeout and verification failure. Compare fixture writes and command order. | X1 |
| B2 | E2 | Drive Linux and Windows/WSL bootstrap against owned fixtures. Check argument propagation, no package call without consent, correct target distro, fatal package errors and no false completion. | X2 |
| B3 | E3 | Drive the real bootstrap's existing Omnigraph flow with a Rust installer fixture and ensure a failing required package step precedes registration. | X3 |
| B4 | E4 | Call the installed CLI with invalid install options, check usage and assert no state creation. Keep checks for unshipped commands in the same fixture. | X4 |

Map Haiku 5 and MiMo Pro 4, 6, 7 to failing-first assertions or documented non-reproductions after Q1. Keep review, CI and GO evidence attached. Disposable fake-host acceptance proves the entry points. Record real fresh-host proof only when separately authorized.

Run the card check. Test rows X1, X2, X3, X4 appear in the card command and tree.

The PR #868 slices share the CLI declaration, command dispatch, CLI tests and command catalog. Rebase each slice against the current contents and merge the additions by command, including any landed S3 registration. S2 and S5 also share the setup manifest.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which findings export supplies the four bodies? Default: attach the original bodies before dispatch and bind them to failing assertions. Option B: obtain owner-approved substitute evidence if the archive cannot be recovered.
- Q2. What is the consent UI at the existing bootstrap entry points? Default: an explicit apply switch forwarded to Rust, with preview available unattended. Option B: an interactive confirmation plus an explicit noninteractive switch. Preserve automation only after the owner selects the contract.
