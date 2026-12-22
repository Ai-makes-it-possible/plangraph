# Sonnet-first independent review routing

- plan_source. D-7461 supersedes D-7362, D-7363 and the Helium-first implementation described under this key.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. a725adb1033e0545121ffc9978928676bde5686173623de7efb85f94c87b78ff
- tree SHA-256. 3e16bd3b01fe4ed698b104ae7c7a83cc32b34768bb47630021b8e1ed92b78b4e
- evidence_after_deploy. Capture the deployed revision, one ordinary route per writer family, one explicit pair route, and a scheduled probe receipt with routing alarm state.

## Slice 1. Restore native review routing

D-7461 requires one reviewer family outside every writer family at every risk tier. Only a card with `required_review_pair: true` requires two distinct outside families. Exact-head checks, required repository access, privacy, context limits, quota and witness admission still apply. Oversize reviews need the same coverage on each manifest scope. The same independence rule applies when admitting a seat, issuing a review approval or preparing a GO row.

Ordinary review routes prefer the direct Claude subscription with model `claude-sonnet-5-6` at high effort. Keep the leg ID `claude-sonnet-5-5-high` for identity and quota continuity. The next candidate is the native `gpt-6.2-sol-medium` seat, which leads for a Claude-written head when OpenAI is outside the writer set and the leg is admitted. Honor admission on all fallbacks. Retire Argon from the review order and retain the configured fallback legs after Sonnet and Sol. Preserve the Claude quota interlock for non-review roles.

The selected route, launch arguments, registry family and direct CLI completion witness must agree on Sonnet 5.6. Already recorded Sonnet 5.5 witnesses keep their historical identity. A queued CLI selector that loses its eligible leg advances through the fallback chain. Classify the missing-leg diagnostic and the two selector precedence diagnostics as unavailable only during a queued reroute. Deadline expiry and other parameter refusals retain their original handling.

The systemd sweep runs the Rust `pg-spawnd review-probe` wrapper around the existing review probe transport. Raise one alarm per active cause under the spawner's state `alerts` directory. The thresholds are four consecutive sweeps with every route refused and a nonempty trailing 24-hour window with every review launch refused. Recovery clears the relevant active alarm.

Use Rust for implementation and tests. D-7358 permits up to ten changed Python lines for the compatibility changes in slice 1. Record the line count and use `Part-Of: plangraph:REVIEW-ROUTE-HELIUM-FIRST` and `Decision: D-7358` in the commit.

## Slice 2. Port the review route selector to Rust

Move review ordering, family filtering and seat selection out of the Python planner and onto the Rust route shared by preview, launch and queued reroute. Reuse the admitted leg model and the existing reservation, witness and refusal contracts. Switch the compatibility callers and delete the superseded Python once the Rust path is authoritative. This slice stays open after the urgent routing change.

## Acceptance

| Row | Evidence |
| --- | --- |
| E1 | `route --role review` returns Sonnet 5.6 high as the sole seat for an admitted GPT-written high-risk head. |
| E2 | The same command returns Sol medium as the sole seat for an admitted Claude-written head. |
| E3 | An explicit pair returns two distinct eligible families; an unfillable pair refuses without booking. |
| E4 | Launch and witness regressions cover the new model through the direct Claude harness and preserve the previous-generation receipt. |
| E5 | Queued reroute tests cover all three selector availability refusals, an unrelated parameter refusal and expiry. |
| E6 | Probe tests prove four-sweep and 24-hour alarms, deduplication and recovery without invoking a model. |
| E7 | The full Rust port proves parity through real routing entry points before removing the compatibility selector. |
