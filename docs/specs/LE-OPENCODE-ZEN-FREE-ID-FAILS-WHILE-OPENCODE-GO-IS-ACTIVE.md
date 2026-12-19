# LE-OPENCODE-ZEN-FREE-ID-FAILS-WHILE-OPENCODE-GO-IS-ACTIVE

- plan_source. Keeper item `plangraph:LE-OPENCODE-ZEN-FREE-ID-FAILS-WHILE-OPENCODE-GO-IS-ACTIVE`; D-7207 and D-4196.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 844fd26201a4e5f2681161ad9e3d26ce9705b86d4fed9644d739f4d81537027c
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. One SubQ review in the affected pipeline returns a verdict on the final resolved ID. Record requested and served identities and any refusal without account data.

## Objective

Use a registered Go twin for an active-Go review driving a Zen free ID, or refuse the leg before launch with a named reason. Recognize the specific provider diagnostic after launch and try the next admitted leg when allowed. The incident brief supplies the observed failure and 11 empty reviews. The base already includes a SubQ Go leg at `src/plangraph/planner/legs.py:238`; the regression must cover legacy or explicit Zen IDs as well.

## Decision sources

- Use the effective launch identity and existing registered counterpart, not the model suffix as an authority. Match the OpenCode Zen free provider/model in the admitted catalog and require a Go model bound to the same registered model and allowed for the review role. Preserve the admitted fragment/effort only if the twin supports it, otherwise refuse. Never rewrite an unrelated provider or a paid Zen model.
- The current account projection takes active values of 1 or null under D-4196. See `src/plangraph/spawner/opencode_isolation.py:46-118`.
  DEFAULT use the effective child account's supported read-only activation result, with unknown refusing targeted Zen free IDs while allowing eligible non-Zen fallbacks. Alternative use the active database row after checking it against the effective client behavior. Credential bytes remain in the current isolation boundary.
- Record `leg_unavailable` with a stable subreason for missing Go twin or Go-only provider response. Match the exact diagnostic from the failed child error event or stderr, scoped to the attempt's OpenCode identity. A valid verdict, cancellation, auth or quota preserves normal outcome precedence. Do not match review text.

## State and ownership

Read activation once for each real launch attempt and revalidate after alias resolution. A pre-launch refusal writes a leg skip with reason and uses normal reservation cleanup. Retry follows the existing ordered eligible legs and pinned/no-fallthrough policy; a saved outcome from one attempt does not block a separate account. Dry-run renders the same identity or refusal without copying credentials.

## Call paths

- Canonical ownership must cover ordinary CLI and API together. `src/plangraph/spawner/launch_spec.py` and `spawner/target.py::resolve_launch_target` already share some model rules with `planner/legs.py`, while the legacy runner reaches that helper independently. DEFAULT attach the single Rust resolver at OR-REGISTRY-RECONCILE-RUST-DISPATCH's model/launch boundary when it lands. Alternative first land the isolated Go-reader and model resolver with all Python production callers moved in that same checkpoint. D-7207 requires the port and deletion of any replaced Python, preserving the D-4196 isolation contract.
- Participate in `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, supervisor `review_retry.rs::hook_with_group` and ordinary CLI `rust/plangraph-cli/src/review_fallback.rs::recover`. Route the typed signal through `rust/worker-core/src/outcome/markers.rs` and the existing fallback path before no-verdict classification. Shared restart/outcome files must be sequenced with the supervisor item.

## Reuse

Reuse installed catalog and capability facts, the existing OpenCode credential isolation, typed unavailable and retry outcomes, and review adapter fixtures. Keep the provider catalog and route priorities distinct from the launch mapping.

## Tests

- `go_active_review_resolves_zen_free_or_refuses_named` drives ordinary CLI and API launch with active, inactive and unreadable activation, registered and absent twins, and paid/control variants. Assert the final child model and that refusal makes no child. The base maps other counterparts but has no activation-aware check at these doors.
- `go_only_diagnostic_retries_next_review_leg` runs a failing fake OpenCode child through both recovery owners. Assert exact typed reason, one eligible fallback, and no extra launch when pinned. Good verdict, quota, auth and diagnostic prose are controls. The base retry hook has no exact Go-only reason before the empty-review branch.

## Non-goals

Changing subscription activation, provider credentials, review ordering or live catalog deployment are outside this task.

## Acceptance

Confirm the activation authority and dependency checkpoint above, then finalize the closed Rust/legacy deletion inventory and target `opencode_go_review_admission`. Keep prerequisite checks and real OpenCode deployment in the owning run.
