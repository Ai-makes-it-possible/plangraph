# CLAUDE-LEGS-SPAWNABLE-OFF-BY-DEFAULT

- plan_source. Supplied keeper digest for `plangraph:CLAUDE-LEGS-SPAWNABLE-OFF-BY-DEFAULT`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `c707f1f48c7381825358b8ce535db904a45347e82efb22ac3d0b6c139efd3827`.
- tree SHA-256. `1ad63a2a6edd6afa6a4dacd7d45ee187a1d5f92dfd49018530da4b43184f4a94`.
- evidence_after_deploy. Read back the deployed catalog, default route omissions and one owner-authorized explicit dry run per family including the selected model and effort. A live launch requires ordinary role and host admission.

## Objective

Expose owner-gated native CLI legs for Claude Opus, Sonnet and Haiku with automatic routing disabled by default.

## Decision sources

Use the supplied owner instruction of December 14 for making native launches available. Router rule 3.23a (D-5206) bars Opus writers, rule 3.20 governs Claude session roles, and D-7209 gates Claude helpers while the two named primary models are served. Preserve the current, separately approved conditional direct Sonnet fallback already present in `src/plangraph/planner/legs.py::claude_fallback_legs` and `CLAUDE_WRITER_LEGS`. Resolve the existing high-Sonnet spelling as one record with role-specific historical policy. The new owner opt-in must not expand that automatic fallback. The AgY entries and the author identity records in `catalog/ai-registry.json:227` are distinct surfaces.

## State and ownership

Keep model IDs and allowed efforts on native leg records in `catalog/ai-registry.json`. Test low, medium and high for each family with the installed CLI, declare only serving pairs, and record refused pairs without silently translating effort. Require the brief's Opus-high pair to be shown as serving before closure. Preserve the existing separately governed Sonnet xhigh fallback. Use stable leg names `<model>-<effort>` and `owner-default-off` as the absence-of-opt-in reason. Put the owner-maintained list of enabled native leg IDs under a dedicated `native_claude_legs` site config key. A missing list is empty. Malformed or unrecognized entries fail with an actionable error. `--leg` is a one-request opt-in to that bounded disabled reason only. A model-only selector resolves its high leg if enabled, or the only enabled effort when exactly one is present. Refuse ambiguous choices and include the available leg spellings. A catalog miss continues through the existing legacy path, except malformed native IDs or recognized native models which get a native refusal.

## Call paths

Use the installed Rust applet at `rust/pg-spawnd/src/main.rs` and its command dispatch in `run_query_cli.rs`. Handle catalog, explicit spawn and disabled-status projection before compatibility fallthrough. Route can see only site-enabled native candidates that pass existing role rules, readiness, tool access and provider constraints. Until a role has explicit automated Claude authorization, the enabled leg remains selectable only through an approved explicit request. The preexisting Sonnet policy yields one candidate even if the native row is also enabled. Pass the selected model and effort into the existing Claude session launcher and lane gate, with no automatic model fallback for a refused explicit leg.

Use the same Rust dispatch for `tools/plangraph-spawn`. Add `plangraph spawn-cli` as the source bridge that forwards to the installed dispatch and supplies the source checkout's module path to the existing adapter. The Python entry retains its shebang and `sys` import, deletes the old delegation and uses one literal call line that propagates the Rust CLI's exit status. The default line-policy grammar in `rust/pg-policy/src/line_policy/port_invocation.rs::validate` does not accept the top-level exit wrapper needed by that entry. Require an operator decision scoped to this exact bridge line on the comparison base before that call-site change. Existing CLI verbs, environment, argv and exit codes survive fallback through `plangraph.spawner.cli`. This work also requires CLAUDE-LANE-ADMISSION or equivalent target-side enforcement before operator-enabled writer launch.

## Reuse

Keep `rust/pg-spawnd/src/session/mod.rs::run` and the existing session argv and launch records. Reuse the installed applet's compatibility fallthrough. Reuse the existing site and catalog decoders where they can read the added native fields. Keep generated gateway surfaces stable because these legs invoke the local CLI.

## Tests

`claude_native_legs_are_catalogued_but_default_route_omits_them` verifies the default off status, distinct AgY identities and preserved authorized Sonnet fallback. `claude_explicit_leg_uses_exact_model_effort_in_dry_run` runs source and installed entry points against a recording launcher. Include config enablement, unsupported or ambiguous effort, unknown model, missing harness, selected host, and unchanged non-Claude CLI argv. `claude_opt_in_cannot_override_role_authority` attempts an Opus writer and a disabled or unavailable fallback and verifies zero launches. An explicitly authorized request passes through the usual lane gate.

## Non-goals

Broadening Claude role authorization, changing the Agent hook or proxy/gateway routing, enabling Claude at any site, or adding a second process runner.

## Acceptance

Run the card check and verify all named CLI fixtures execute. On an enrolled host, use the supported effort matrix from the installed CLI and retain default-route and explicit dry-run outputs.
