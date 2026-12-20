# LE-RENDER-UNIT-REPO-VERSION-NEVER-INSTALLED

- plan_source — Supplied keeper digest for `plangraph:LE-RENDER-UNIT-REPO-VERSION-NEVER-INSTALLED`. Router decisions checked in the data ledger at `fd59ea8b`.
- base commit — `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256 — `d14f0c4a2a0f78a52c76e0b43076f30852a9beaae07d59cf21392fafb038678d`.
- tree SHA-256 — `f76643e2ce1fe78e7df70884bb06de1ac4506b812b89da2e61aa8d49bb361282`.
- evidence_after_deploy — Attach the resolved render unit, installed trusted revision, first-cycle result and matching gated and served page stamps under a fresh router GO.

## Objective

Make the D-6811 render-host repair repeatable from the released repository with a Rust installer and a verified first render.

## Decision sources

- D-6807 authorized the train that carried the gated unit. D-1850 explains the legacy override. D-6811 subsequently records a successful manual install: the repository unit was loaded, the two superseded drop-ins were removed, the knowledge-graph drop-in was retained, and the exported page used the recorded gated head. The remaining deliverable is the repeatable installer. See `router/docs/decisions-log.md:427`, `:431` and `:5171` in the router data ledger.
- The source of each install is the exact reviewed full commit named in the deploy GO. Follow, export and check use `PLANGRAPH_TRUSTED_SRC`, and live-follow's GitHub lookup uses `PLANGRAPH_GH_TOKEN_FILE` (`deploy/systemd/render.env.example:12`, `:23`). The keeper renderer invoked by ExecStart uses `PG_TOKEN_FILE` for its client, as recorded by D-6811 and documented at `src/plangraph/keeper/cli.py:4`. Preserve both settings verbatim, along with every other env entry except the installer-owned `PLANGRAPH_TRUSTED_SRC`. The gate's exported head supplies the render tree and page stamp (`deploy/systemd/plangraph-render.service:10-28`, `router/DECISIONS.md:224`).
- During staging require nonempty `PLANGRAPH_LIVE_TREE`, `PLANGRAPH_OUT`, `PLANGRAPH_REPO`, `PLANGRAPH_GH_TOKEN_FILE` and `PG_TOKEN_FILE` in the existing render environment. Name any missing key without printing values. An absent trusted-source entry is expected on a legacy install. Preserve optional state and alert settings, comments, and modes.

## State and ownership

- Resolve the service account home with `host_sync::Env::from_process`, as the existing env installer does. Here `USER_UNITS` is `HOME/.config/systemd/user`, the env file is `HOME/.config/plangraph/render.env`, and `INSTALL` is `HOME/.local/share/plangraph/render-install`. Install `USER_UNITS/plangraph-render.service`, and control the existing `plangraph-render.timer` through the user manager without changing its file or enablement. Under `USER_UNITS` remove only `plangraph-render.service.d/z8-deploy-auto-539ef09d.conf` and `plangraph-render.service.d/live-sync-z7-2d61e281.conf`, both named in D-6811. Retain `plangraph-render.service.d/kg.conf` and all other drop-ins. Point the env entry at `INSTALL/trusted/FULL_HEAD/src`, retaining the previous revision directory. The render installer owns this data root independently of the routing data checkout (`rust/plangraph-cli/src/host_sync.rs::resolve_data_dir`).
- Hold a nonblocking exclusive `pg_worker_core::lockfile::try_lock` on `INSTALL/install.lock` through recovery and apply. Use an owner-only install root and reject symlinks or unsafe managed paths. Back up the four managed files into a private `INSTALL/backups/TXN_ID` directory, with a create-new transaction ID and stable names `unit`, `env`, `z8` and `z7`. Write `INSTALL/pending.json` atomically before the first active change. Its version-1 object has `version`, `txn_id`, `head`, `timer_was_active` and `files`; each of the four static file keys maps to `{present, mode}` with null mode for absence. Recovery derives paths from the fixed file keys and validated transaction ID. It never accepts a path from the marker.
- Stage and validate source, env edit and backup before interrupting the timer. Stop an active timer, wait for any in-flight oneshot to finish, publish staged files with same-directory replacement, then move the two superseded drop-ins out of the manager directory. Daemon-reload, start the oneshot once, and read back its new invocation result and page stamp against the gated export. On failure, including interrupted apply, restore the saved files, absence and modes, reload and restore the prior timer active state. Keep the marker until verification and timer restoration succeed or rollback succeeds. A retry always recovers an interrupted transaction first. A successful rerun verifies and reuses the same trusted revision. See D-6811 and `deploy/systemd/plangraph-render.service:14`.

## Call paths

Add `host-sync --install-render REPO FULL_HEAD [--dry-run]` to `rust/plangraph-cli/src/host_sync.rs::run_cli`, allowing the flag only as the last argument. Require a lowercase 40-digit object ID that resolves to that exact commit via `git rev-parse --verify HEAD_ID^{commit}` and is already reachable from the release checkout's local tracking ref for main using `git merge-base --is-ancestor`. The scoped deploy GO names that exact commit. This verb neither fetches nor selects a review or branch head. Read the unit blob from the commit and enumerate `src/` with `git ls-tree -r -z`; read each enumerated blob by object ID with `git cat-file blob`. Accept regular file modes only, check paths stay under the staged source root, and require the follow module to be present before publication. Apply runs as the render service account. Preview runs the same read-only validation and reports an outstanding recovery without creating files, locking or changing units. Return nonzero on incomplete install, restoration or verification. The manifest's first-run criterion remains the consumer (`deploy/manifest.toml:296`).

## Reuse

Use host-sync's atomic staging and recovery conventions (`rust/plangraph-cli/src/host_sync.rs`, `rust/plangraph-cli/src/host_sync_release/rollout_restore.rs`). Deploy the unit's existing follow/export/render/check chain from `deploy/systemd/plangraph-render.service` as checked in. Keep its in-place publication of the bind-mounted HTML file.

## Tests

- `render_install_uses_tracked_source_and_preserves_live_settings` drives the host-sync verb with a fixture Git tree, untracked and dirty live files, existing env and three drop-ins, and a fake user systemd. Assert exact reviewed unit bytes and tracked source, one trusted-source env entry, preservation of the runtime settings and unrelated drop-in, private backup of both obsolete files, reload before one start, and matching export and page stamps.
- `render_install_restores_previous_unit_after_failed_start_or_stamp` exercises both a failed oneshot and a success exit with a mismatched stamp. Assert previous files, active timer status and reloaded configuration are restored and the command fails. Exercise an interrupted transaction and dry-run through the same verb. `render_install_refuses_a_missing_required_setting_before_mutation` removes each required key in turn and checks that the refusal identifies the key and leaves all file bytes and timer state unchanged. The base has no installer dispatch (`rust/plangraph-cli/src/host_sync.rs::run_cli`).

## Non-goals

Keep changes inside the installer and its documentation and Rust tests. Live-follow check selection and the nginx authorization finding have their own scope under D-6811. Timer cadence remains the repository cadence.

## Acceptance

Run the `host_sync_render` integration target. Under a fresh D-id, attach the resolved unit and drop-in readback, installed trusted source revision, relevant env key presence with values omitted, timer state, oneshot result, gated export SHA and matching published stamp. Record a failed freshness check separately if the last gated SHA is older than the reviewed install source.
