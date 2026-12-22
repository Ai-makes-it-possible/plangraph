# CODEX-NATIVE-QUOTA-OBSERVATION

- plan_source. Supplied `plangraph:CODEX-NATIVE-QUOTA-OBSERVATION` epoch 0 contract, pipeline-plan-1109, 22 December 2026. D-7041 and D-7444.
- base commit. `c8e0c8ee0`.
- card SHA-256. 2330a26ad6bd7102bb568517dcc84a9d004065d3ed1a541877b17b3c8b0188da
- tree SHA-256. 5d2f3a14d57f61175bf1823cbceca4496a4f738457cb2a64e20a18ac63dff0e1
- evidence_after_deploy. Record report-only output, the authorized per-host switch changes, the received event and envelope ages, and one `plangraph feed --once --dry-run --live-facts` decision from each of the two incident workers named in the item. Both decisions must be free of `quota_stale`.

## Objective

Feed the center snapshot with the newest native Codex quota observation from each writer host so live feeder decisions can use fresh quota.

## Decision sources

The incident in the supplied item traces an old Codex observation inside a fresh center envelope to the stopgap `pg-quota-facts-push.timer` and its OmniRoute DB input. The deployed publisher is `libexec/pg-quota-facts-push.sh`, listed at `docs/site-scripts-inventory.md:53`. Its script and timer are site-managed and absent from the base tree. The Python reader in that path is `src/plangraph/routing_support/quota_snapshots.py::fetch_snapshot_rows`. The existing Rust adapter also calls it via `rust/plangraph-cli/src/feeder/adapters.rs::quota_snapshots`.

The item authorizes only the event timestamp, `rate_limits.limit_id`, and the `used_percent`, `window_minutes`, and `resets_at` fields of `rate_limits.primary`. The provider is the literal `codex`. Use the decoded event time as `created_at`, `100 - used_percent` as numeric `remaining_percentage`, and `resets_at` as `next_reset_at` in UTC epoch seconds. Encode the positive integer duration as `window_key`: use `daily` and `weekly` for those exact spans, whole days or hours as `Nd` or `Nh`, and other durations as `Nm`. The center reader accepts duration keys as strings in `rust/plangraph-cli/src/feeder/quota.rs::window`; the pool uses the day and hour forms in `rust/plangraph-cli/src/feeder/pool.rs::window_seconds`. Preserve fractional event time, including when ranking two events within one second. Use the opaque account binding approved in Q2 as `connection_id`. At 100 percent usage the mapped remaining percent is zero. The event supplies no separate exhaustion flag.

`docs/specs/FEEDER-QUOTA-CENTER-SNAPSHOT-READ.md` owns local-versus-center precedence and receiver freshness, as implemented by `rust/plangraph-cli/src/feeder/quota.rs::rows_for_host` and `center_rows`. The native source extends the stopgap's DB-only input. `docs/specs/FEEDER-QUOTA-PUSH-TIMER.md` owns replacement push transport and scheduling and will need to carry this native input when it replaces the stopgap. Coordinate the shared quota dispatch and documentation paths at integration. `docs/specs/THROUGHPUT-TELEMETRY.md` E4 owns DB history export. Its attestor scope records the D-7358 default, `account-level estimate only`. A native observation supplies no throughput campaign attribution.

## State and ownership

The writer account owns the session directory and the optional private observation file. Run the local scan as that account in its home-relative `.codex/sessions` directory. Accept regular JSONL rollout files at the root and under the normal year/month/day layout. Skip links. Stream complete records within the scheduled publication deadline. Inspect the JSON framing and deserialize only the allowed fields, skipping other values. Candidate selection is by decoded event timestamp across files, independent of filename, append order and modification time. Evaluate the newest matching Codex event before projecting its primary window. A missing source, missing matching event, unusable newest event or incomplete scan produces zero rows and a fixed reason. Identical copies at the same timestamp collapse. Different values at the same newest timestamp produce an ambiguous-observation reason. Treat an unterminated append as incomplete and exclude it from selection. Invalid timestamps on identifiable matching events prevent a newest result for that host. Validate finite percentage in `[0,100]`, representable positive window duration, and a representable reset after the observation. Refuse future observations. Keep filenames, raw values from parser errors, session IDs, usage counters and message text out of outputs and diagnostics.

The center publisher remains the sole writer of the center envelope. For each tick, its original DB-derived envelope is the input to composition. Accept only eligible current inputs from the enabled writer hosts under Q1 and Q2. Validate each input's approved account binding and row shape, and reconstruct the allowlisted row instead of passing through extra fields. Keep the envelope's original `observed_at`. For an identical provider/account/window key, keep the newest event timestamp, collapse exact duplicates and diagnose conflicting ties. Use full timestamp precision when ordering. Report an invalid or missing host contribution without blocking independently valid inputs. An invalid base envelope or failed output write leaves the previous publication intact. Compose one full envelope before handing it to the existing transport. Retrying starts from the current DB-derived envelope and cannot append duplicates or reset the age of observations.

The DB projection keeps one row per provider, connection and window (`src/plangraph/routing_support/quota_snapshots.py:159`). The feeder requires a usable newest row in every retained window of an account and takes the minimum remaining percentage (`rust/plangraph-cli/src/feeder/quota.rs:186`, `rust/plangraph-cli/src/feeder/quota.rs:194`, `rust/plangraph-cli/src/feeder/quota.rs:210`). In E2, once a valid native primary row wins its key for a verified Codex account, omit DB rows for that account's other windows only when their parsed observation age is strictly greater than the largest effective `quota_max_age_seconds` of the workers receiving the envelope. Use one composition time and the reader's timestamp parsing and whole-second age rule. Require the winning native row to be within the smallest effective recipient observation limit at composition time. Obtain both limits from reviewed site inputs before enabling omission. With missing limits or no qualifying native winner, keep the DB rows subject to normal same-key merging. Keep fresh sibling windows, rows with unparseable or future timestamps, and rows for other providers or accounts. This source merge supplies no synthetic readings for other windows. Each receiving feeder still applies its own freshness limits as described in `docs/writer-feeder.md:226` and `docs/writer-feeder.md:234`.

## Call paths

- **E1** Proposed default, `plangraph quota native-observe`, runs on each writer host via the existing dispatch from `rust/plangraph-cli/src/main.rs:370` to `rust/plangraph-cli/src/feeder/quota.rs::run_status`. Its report mode prints the would-be rows and uses a fixed diagnostic for an empty result. Show a missing account binding as a diagnostic and omit `connection_id` in the report until approved. With the explicit per-host write switch, approved binding and configured destination, the same projection writes the private row artifact atomically. An empty or failed scan yields no usable handoff for that tick. The delivery wrapper must use this tick's result and cannot reuse an earlier artifact after a failed or empty scan.
- **E2** Proposed default, `plangraph quota native-merge`, runs in the center publisher after `fetch_snapshot_rows` has fed the DB-derived envelope and before snapshot delivery. Its explicit inputs are that envelope, the per-host normalized row artifacts from Q1, and the smallest and largest recipient observation limits for the same-account omission rule. It validates and merges using the same native module. The deployment owner wires this command into the site-managed stopgap, serializes composition with the current publication pass, and directs the existing push to the composed output. A lost or disabled host contributes no rows. Disable the host's switch and omit its input to roll back that host. Disable native composition at the stopgap to restore DB-only publication.
- **E3** `plangraph feed --once --dry-run --live-facts` reaches the existing `PLANGRAPH_QUOTA_FACTS` resolution in `rust/plangraph-cli/src/feeder/sources.rs:303` and the center fallback in `rust/plangraph-cli/src/feeder/quota.rs::rows_for_host`. The worker applies its own observation and envelope age limits.

## Reuse

Keep the existing quota CLI entry point, DB input, envelope, delivery transport and worker reader. From the new child module, use `rust/plangraph-cli/src/feeder/quota.rs::identity`, `window`, `observed` and `stamp_ns` for grouping and ordering, and the parent module's `rust/plangraph-cli/src/feeder/quota.rs::stamp` for receiver-compatible age checks. Reuse the public `rust/worker-core/src/run/record_io.rs::atomic_write_private_in_existing_dir` for private output in a destination directory owned by the caller. The same Rust projection serves report and write modes.

## Tests

Use Rust fixtures in temporary session and output directories. Each named test is new in an existing file. The quota CLI on the base lacks the new subcommands and the base publisher cannot drive a reader with native observations.

| Test | Entry and acceptance | File | Test label |
| --- | --- | --- | --- |
| X1 `native_quota_x1_projects_newest_event_only` | E1 B1 | `rust/plangraph-cli/tests/quota_status.rs` | new |
| X2 `native_quota_x2_reports_unusable_sessions` | E1 B2 | `rust/plangraph-cli/tests/quota_status.rs` | new |
| X3 `native_quota_x3_round_trips_center_reader` | E2 E3 B3 | `rust/plangraph-cli/src/feeder/quota/tests.rs` | new |
| X4 `native_quota_x4_gates_writes_and_preserves_publication` | E1 E2 B4 | `rust/plangraph-cli/tests/quota_status.rs` | new |

## Non-goals

The Python source stays frozen under D-7207. This item covers native observation and composition. The push timer item owns tracked push unit replacement. Site rollout owns production timer wiring and activation. Feeder admission policy and throughput history stay with their existing owners.

## Acceptance

Run the card's check command. It runs the `quota_status` integration target and `feeder::quota::tests` library tests, verifies that X1–X4 passed, and retains the existing quota status and center freshness regressions.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two files disagree in file order and event time within one second. The newer Codex event alone yields the exact allowlisted row, primary window, original observation time and reset. A later unrelated limit is ignored. Synthetic sensitive fields and text are absent from both output streams. Include the flat and date-sharded layouts. | X1 |
| B2 | E1 | Missing, empty and malformed input, an invalid newest primary reading and a conflicting timestamp yield an empty row set with named reasons. A trailing partial record does not supersede the latest complete event. | X2 |
| B3 | E2 E3 | Use a fresh DB envelope with an old primary row and a stale sibling window on the same verified Codex account, with no other usable Codex account in the refusal cases. Confirm that a key-only overlay is refused as `quota_stale`, then merge the fresh native primary through E2 and assert that the unchanged reader returns its remaining percentage. A fresh sibling with lower remaining quota stays in the envelope and limits the account. A sibling exactly at the largest recipient observation limit stays, and one a second older is omitted. If recipient limits differ, retain an intermediate-age window that the more permissive reader still considers current, and check the stricter reader's refusal. With no fresh native winner, keep the stale DB sibling and its refusal. With an unparseable or future sibling timestamp, retain the row and let the reader refuse. Preserve unrelated provider and account rows as unchanged JSON values. Show that a fresh envelope still refuses once the native observation ages out. Cover duplicate, older and fresher same-key inputs. | X3 |
| B4 | E1 E2 | Report-only leaves both destinations untouched. An enabled writer yields the same rows, a disabled or failed writer supplies none, and retry yields the same composition. An invalid envelope or failed publication preserves prior bytes. An invalid host contribution cannot enter the published envelope. | X4 |
| B5 | E2 E3 | Before enabling omission, verify the shared account binding and effective recipient observation limits. Confirm each retained window of the account is usable under both incident workers' active policies. After authorized rollout both workers give a live-facts dry-run decision without `quota_stale`. Record source event age and envelope age separately. | Post-deploy evidence |

## Open questions

- **Q1. How should the stopgap receive enabled hosts' normalized observations?** Default: authorized writer-host jobs write one private artifact per enabled host and the existing site publisher receives those artifacts over the approved host link. Option: use one bounded center-initiated collection per enabled host and per existing publication tick, under the same approved host-link authority. For either option, validate the site script and unit paths with the deployment owner before wiring. Keep a missing or failed contribution visible and pass only normalized rows to the center.
- **Q2. Which opaque binding may identify each native subscription?** Default: the deployment owner supplies an explicit per-host alias mapping, reusing the same alias for hosts known to share a subscription and a matching gateway identity only when the equivalence is verified. Option: approve a single shared alias after confirming that all enabled writers use one subscription. Same-account DB window omission applies only to verified matches under E2. A missing or unverified binding permits report-only for the allowlisted observation and cannot enter the center snapshot.

These defaults are proposals for approval. If the approved transport or identity changes the tracked write set, amend the card and tree before dispatch. The site-managed files are outside this card and require the rollout owner's wiring.

## Documentation coverage

The existing changed Rust paths are present in `docs-map.d/unmapped.json` on the base. The new source requires `rust/plangraph-cli/src/feeder/quota/native_observation.rs -> docs/writer-feeder.md`. `docs-map.d/<fragment>.map` stands for the one canonical filename derived from that source path per `CONTRIBUTING.md:518`. Resolve that placeholder in the dispatched scope. Leave the historical inventory entries as they are, since this rule covers only the new module.
