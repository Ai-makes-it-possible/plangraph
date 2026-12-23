# Sonnet-first independent review routing

- plan_source. D-7461 supersedes D-7362, D-7363 and the Helium-first implementation described under this key. D-7465 selects Sol for Claude-written heads.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 9c0b8a00de1958cff77f4094cca8d1f302b65c36c3fc16f034217984810fa08c
- tree SHA-256. cb8a6e9bbc951b06ac47c530a690cb063462f02d0705bd1192c5e530fd590422
- evidence_after_deploy. Capture the deployed revision, one ordinary route per writer family, one explicit pair route, and a scheduled probe receipt with routing alarm state.

## Slice 1. Restore native review routing

D-7461 lowers the ordinary independent-family minimum to one at every risk tier. A card with `required_review_pair: true` requests two distinct outside families. Preserve the existing Keeper gates for sensitive cards, including router-only close, witnessed non-Anthropic coverage, refusal of missing seats and waivers, and limits on CLI-reported seats. Exact-head checks, required repository access, privacy, context limits, quota and witness admission still apply. Oversize reviews need the same coverage on each manifest scope. The same independence rule applies when admitting a seat, issuing a review approval or preparing a GO row.

Ordinary review routes prefer the direct Claude subscription with model `claude-sonnet-5-6` at high effort. Keep the leg ID `claude-sonnet-5-5-high` for identity and quota continuity. The next candidate is the native `gpt-6.2-sol-medium` seat, which leads for a Claude-written head when OpenAI is outside the writer set and the leg is admitted. Honor admission on all fallbacks. Retire Argon from the review order and retain the configured fallback legs after Sonnet and Sol. Preserve the Claude quota interlock for non-review roles.

Sensitive seat selection uses Keeper coverage and retains eligible legs that cover writer parts together. Route admission still excludes the writers' families. The native Sol launch preserves plain Codex output for Keeper and reads the session ID from the startup header. The fresh rollout must agree on the model and working directory across every turn context, including after compaction. The stored witness binds the session and serving model to the final attempt and any reviewed head and scope. A missing or mismatched witness leaves the scope available for a spare family. Split join receipts preserve this provenance.

The selected route, launch arguments, registry family and direct CLI completion witness must agree on Sonnet 5.6. Already recorded Sonnet 5.5 witnesses keep their historical identity. A queued CLI selector that loses its eligible leg advances through the fallback chain. Classify the selector’s missing-leg diagnostic as unavailable during a queued reroute. Refuse any pinned leg or harness selector combined with an explicit pair. Deadline expiry and other parameter refusals retain their original handling.

The systemd sweep runs the Rust `pg-spawnd review-probe` wrapper around the existing review probe transport. Redact the complete stderr stream at exit before sending it to the journal so wrapped credentials are handled together. Raise one alarm per active cause under the spawner's state `alerts` directory. The thresholds are four consecutive sweeps with every route refused and a nonempty trailing 24-hour window with every review launch refused. An unusable sweep leaves both cause records and the sweep counter unchanged. Quota-limited and host-refused launches count. Queued records and previews are excluded. An empty 24-hour window preserves the launch alarm. Queue each newly active cause through the watchdog outbox. Recovery clears the relevant active alarm.

A local `plangraph review --seats` cuts a clean detached checkout of the requested head. The direct Claude seat uses Read, Grep and Glob, without a stamp or a build, including when its launch profile uses sandbox settings. Launch preparation retains the existing build-placement admission. The run record carries the admitted tool policy for each attempt so seat evidence can store a witnessed exact-head verdict without a test report. A card with `expected_test` retains the stamped test path. The CLI accepts `--required-review-pair`, and GO input and merge-gate facts carry the card’s `required_review_pair` flag.

Use Rust for implementation and tests. D-7358 permits up to ten changed Python lines for the compatibility changes in slice 1. Record the line count and use `Part-Of: plangraph:REVIEW-ROUTE-HELIUM-FIRST` and `Decision: D-7358` in the initial slice commit.

A saved review attempt is named by repository, base, head, parts and items, and every saved seat of the same head counts whichever dispatch made it: a saved dissent blocks that head for good, so a new head is the way out, a saved PASS of the same scope stays valid, and an excluded family's saved PASS does not count while its dissent does. A line marked `FINDING`, or starting `HIGH`, `MED` or `LOW`, that holds a path with a line number is a finding with the severity it names.

## Slice 2. Port the review route selector to Rust

`PLACEMENT-R11-ROUTING-PORT` moves review ordering, family filtering and seat selection out of the Python planner and onto the Rust route shared by preview, launch and queued reroute. Reuse the admitted leg model and the existing sensitive eligibility, reservation, witness and refusal contracts. Switch the compatibility callers and delete the superseded Python once the Rust path is authoritative. This slice stays open after the urgent routing change. Move the legacy Keeper verdict threshold and offline compatibility defaults under the shared policy before closing the remaining work.

## Acceptance

| Row | Evidence |
| --- | --- |
| E1 | `route --role review` returns Sonnet 5.6 high as the sole seat for an admitted GPT-written head with ordinary coverage. |
| E2 | The same command returns Sol medium as the sole seat for an admitted Claude-written head. |
| E3 | An explicit pair returns two distinct eligible families; an unfillable pair refuses without booking. |
| E4 | Launch and witness regressions cover the new model through the direct Claude harness and preserve the previous-generation receipt. |
| E5 | Queued reroute tests cover missing selector legs, unrelated parameter refusals and expiry. |
| E6 | Probe tests prove four-sweep and 24-hour alarms, incomplete sweeps, routing delivery, deduplication and recovery without invoking a model. |
| E7 | The full Rust port proves parity through real routing entry points before removing the compatibility selector. |
| E8 | The review CLI launches a file-only Claude fixture from a detached exact head with a dirty caller and no stamp, and stores the head-bound verdict. |
| E9 | A high-risk auth card with a GPT writer routes one eligible non-Anthropic seat. The compatibility picker retains Sol and Muse when each covers a different writer part. |
| E10 | A native Sol attempt with matching Codex turn contexts passes an exact-head scope and survives receipt compaction. Keeper can cite its plain-text verdict. A missing or mismatched rollout yields no vote and a spare can supply coverage. |
| E11 | A provider stop on either direct Sonnet 5.6 or Antigravity Sonnet 5.5 uses the selected harness's quota key and leaves the other subscription eligible. |
