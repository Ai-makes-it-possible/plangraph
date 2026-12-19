# LE-RENDER-UNIT-REPO-VERSION-NEVER-INSTALLED

- plan_source — Supplied keeper digest for `plangraph:LE-RENDER-UNIT-REPO-VERSION-NEVER-INSTALLED`. Router decisions checked in the data ledger at `fd59ea8b`.
- base commit — `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256 — `4e9a8f691c0699c7e5cb02648a93bb7add6d9090a4c1d7ed197a49bb89594f79`.
- tree SHA-256 — `f76643e2ce1fe78e7df70884bb06de1ac4506b812b89da2e61aa8d49bb361282`.
- evidence_after_deploy — Attach the resolved render unit, installed trusted revision, first-cycle result and matching gated and served page stamps under a fresh router GO.

## Objective

Make the D-6811 render-host repair repeatable from the released repository with a Rust installer and a verified first render.

## Decision sources

- D-6807 authorized the train that carried the gated unit. D-1850 explains the legacy override. D-6811 subsequently records a successful manual install: the repository unit was loaded, the two superseded drop-ins were removed, the knowledge-graph drop-in was retained, and the exported page used the recorded gated head. The remaining deliverable is the repeatable installer. See `router/docs/decisions-log.md:427`, `:431` and `:5171` in the router data ledger.
- The source of each install is the exact reviewed full commit named in the deploy GO. The base unit and trusted `src/` come from that commit's tracked tree. Follow, export and check use `PLANGRAPH_TRUSTED_SRC`. The export's gated head supplies the render tree and page stamp. Preserve the existing `PG_TOKEN_FILE` setting in `render.env` as D-6811 required for the live renderer. `deploy/systemd/plangraph-render.service:10`, `:13`, `:24`, `:28`, `deploy/systemd/render.env.example:9`, `router/DECISIONS.md:224`.

## State and ownership

- Install into the service account's user unit directory, the existing render environment, and an installer-owned revision directory under the account's Plangraph data directory. Prepare a private backup of the previous unit, environment, and exact superseded drop-ins, recording which files were originally absent. Preserve other env entries and file modes and keep backup metadata and contents private. Use a versioned trusted directory so a loaded old unit and an interrupted transaction can still resolve its previous source. Refuse symlink targets or unsafe paths in installer-owned destinations. Make the change under one installer lock.
- Stage and validate the source, unit, env edit and backup before altering active files. Pause an active timer for the transaction and remember its state. Publish the staged files with atomic same-directory replacement, then move only the two files named by D-6811 to the backup. Daemon-reload, start the oneshot once, and read back both its result and the published build stamp against the gated state selected by export. A failure restores the saved files and timer state and reloads the old configuration. Keep a durable pending marker until all steps succeed or restoration succeeds. A retry recovers an interrupted change before starting a new install. A repeated successful install reuses the verified trusted copy and preserves existing overrides. See the manual rollback in D-6811 and the retained page behavior in `deploy/systemd/plangraph-render.service:14`.

## Call paths

Add `host-sync --install-render REPO FULL_HEAD` to `rust/plangraph-cli/src/host_sync.rs::run_cli`. Run it as the render service account only after the deploy GO. With the same operands, `--dry-run` validates inputs and prints the proposed changes without creating files or restarting the timer or unit. Return nonzero on incomplete install, restoration, or first-cycle verification, with the stage and recovery location in the receipt. The existing deploy manifest's `plangraph-render` first-run criterion remains the consumer (`deploy/manifest.toml:296`).

## Reuse

Use host-sync's atomic staging and recovery conventions (`rust/plangraph-cli/src/host_sync.rs`, `rust/plangraph-cli/src/host_sync_release/rollout_restore.rs`). Deploy the unit's existing follow/export/render/check chain from `deploy/systemd/plangraph-render.service` as checked in. Keep its in-place publication of the bind-mounted HTML file.

## Tests

- `render_install_uses_tracked_source_and_preserves_live_settings` drives the host-sync verb with a fixture Git tree, untracked and dirty live files, existing env and three drop-ins, and a fake user systemd. Assert exact reviewed unit bytes and tracked source, one trusted-source env entry, preservation of the runtime settings and unrelated drop-in, private backup of both obsolete files, reload before one start, and matching export and page stamps.
- `render_install_restores_previous_unit_after_failed_start_or_stamp` exercises both a failed oneshot and a success exit with a mismatched stamp. Assert previous files, active timer status and reloaded configuration are restored and the command fails. Exercise an interrupted transaction and dry-run through the same verb. The base has no installer dispatch (`rust/plangraph-cli/src/host_sync.rs::run_cli`).

## Non-goals

Keep changes inside the installer and its documentation and Rust tests. Live-follow check selection and the nginx authorization finding have their own scope under D-6811. Timer cadence remains the repository cadence.

## Acceptance

Run the `host_sync_render` integration target. Under a fresh D-id, attach the resolved unit and drop-in readback, installed trusted source revision, relevant env key presence with values omitted, timer state, oneshot result, gated export SHA and matching published stamp. Record a failed freshness check separately if the last gated SHA is older than the reviewed install source.
