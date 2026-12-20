# CLAUDE-LEGS-SPAWNABLE-OFF-BY-DEFAULT

- plan_source. Supplied keeper digest for `plangraph:CLAUDE-LEGS-SPAWNABLE-OFF-BY-DEFAULT`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `18a7f067efff54afe35dc0fbf43b06cd58f488f44816cda7609191a4c2b59a6e`.
- tree SHA-256. `53cb975c72bde2b6b22c940b0d2d674410c213661580c514ca05ec7c14d74bc5`.
- evidence_after_deploy. Read back the deployed catalog, default route omissions and one owner-authorized explicit dry run per family including the selected model and effort. A live launch requires ordinary role and host admission.

## Objective

Expose owner-gated native CLI legs for Claude Opus, Sonnet and Haiku with automatic routing disabled by default.

## Decision sources

Use the supplied owner instruction of December 14 for making native launches available. Router rule 3.23a (D-5206) bars Opus writers, rule 3.20 governs Claude session roles, and D-7209 gates Claude helpers while the two named primary models are served. Preserve the current, separately approved conditional direct Sonnet fallback already present in `src/plangraph/planner/legs.py::claude_fallback_legs` and `CLAUDE_WRITER_LEGS`. Resolve the existing high-Sonnet spelling as one record with role-specific historical policy. The new owner opt-in must not expand that automatic fallback. The AgY entries and the author identity records in `catalog/ai-registry.json:227` are distinct surfaces.

## State and ownership

Add a top-level `native_cli_legs` object in `catalog/ai-registry.json` and declare it in `catalog/ai-registry.schema.json`, whose top-level schema rejects unknown fields. Each key is an exact leg ID and its value has `model`, `harness`, `effort` and `disabled`. The harness is `claude` and the default disabled reason is `owner-default-off`. The model IDs are `claude-opus-5-5`, `claude-sonnet-5-5` and `claude-haiku-5-5`. Each has stable `<model>-low`, `<model>-medium` and `<model>-high` IDs, including `claude-haiku-5-5-high`. The Haiku 5.5 spelling comes from the existing Claude leg in `src/plangraph/planner/legs.py:243`. Keep the existing Haiku 4.5 registry row independent. These native rows carry literal Claude CLI model IDs and do not create gateway model or route entries. Before serving an effort, require a successful installed CLI probe for that exact pair. An unsupported pair is known but unlaunchable and reports the probe refusal. Require a serving effort for each family and Opus high for closure. Preserve the separately governed Sonnet xhigh fallback.

Use one pg-spawnd config parser in `claude_legs.rs` with an owner-maintained file `.config/plangraph/native-claude.json` relative to the spawner's resolved home. Its strict schema is `{schema: 1, enabled: ["<leg-id>"]}`. A missing file has an empty enable list. Reject malformed, duplicate or unrecognized entries. Provide `examples/native-claude.json.example` with an empty list. This leaves the deny-unknown `rust/plangraph-cli/src/site/config.rs::SiteConfig` format intact. `--leg` is a one-request opt-in to `owner-default-off` only. A model-only selector resolves its high leg if enabled or the only enabled effort when exactly one is present. Ambiguous requests list supported choices. Names outside the native catalog continue through compatibility.

## Call paths

Intercept `catalog`, `route` and explicit native `spawn` in `rust/pg-spawnd/src/run_query_cli.rs::installed`. For route, call the existing compatibility adapter once with the same card, role and exclusions and request its JSON plan. Use its ranked `legs` and structured `skipped` rows as the existing automated role, readiness, quota, tool and provider authorization. `src/plangraph/planner/routing.py` already emits `claude_requires_gpt_and_hydrogen_limits` under D-7209. A site-enabled native pair can join the ranked output only at the position of an exact, already-admitted Claude model/effort/role row. Merge the record by that identity and de-duplicate the Sonnet-high collision while preserving its separately authorized fallback when the new opt-in is off. Preserve all pre-existing unrelated legs and the first-leg identity. Report `owner-default-off` for new disabled pairs and `role_not_authorized` for enabled pairs without a matching admitted row. Keep the original D-7209 skip when present. A compatibility failure fails route without admitting any synthesized candidate. Use the same merged plan for structured and human output. Unrecognized arguments retain existing CLI validation.

At explicit native spawn, evaluate the same protected role rules before invoking the existing Claude session launcher and lane gate. Opus writers remain forbidden. For writer, review and research helper roles require positive authorization from the existing structured route result, including D-7209. An operator-approved standalone Claude session in an allowed role uses the existing session policy and still requires host and harness readiness. No provider, role or lane refusal triggers automatic fallback for a recognized native pin.

For `tools/plangraph-spawn`, retain the shebang and `sys` import, delete the previous delegation and add exactly this call line.

```python
raise SystemExit(__import__("subprocess").call(["plangraph", "spawn-cli", __file__, *sys.argv[1:]]))
```

`plangraph spawn-cli` resolves the launcher path and supplies that checkout's `src` to the existing compatibility adapter. Dispatch through the installed `pg-spawnd` binary with an explicit Rust subcommand, so looking up the source script again cannot recurse. Preserve argv, streams and exit status. `rust/pg-policy/src/line_policy/port_invocation.rs::validate` excludes this exit-status envelope. Before editing the Python entry, the implementer needs an operator D-id authorizing this exact line in `tools/plangraph-spawn`. Require its `OPERATOR` record in `tools/new_code_decisions_index.txt` at the bridge commit's actual comparison base and use the matching `Python-Edit` trailer. The D-id is open at the pinned base. This is the implementation prerequisite left open by the review. CLAUDE-LANE-ADMISSION or equivalent target-side enforcement is required before enabling writer launch.

## Reuse

Keep `rust/pg-spawnd/src/session/mod.rs::run` and the existing session argv and launch records. Reuse the installed applet's compatibility fallthrough. Reuse the existing site and catalog decoders where they can read the added native fields. Keep generated gateway surfaces stable because these legs invoke the local CLI.

## Tests

`claude_native_legs_are_catalogued_but_default_route_omits_them` verifies all three families, default off, distinct AgY identity and preserved authorized Sonnet fallback. Exercise an enabled exact-row merge, D-7209 refusal, a refused compatibility route and a forged same-model row at the wrong effort. `claude_explicit_leg_uses_exact_model_effort_in_dry_run` drives source and installed entries with the same argv and exit results and covers an unsupported pair, ambiguity, unknown model and absent harness. `claude_opt_in_cannot_override_role_authority` exercises an Opus writer and unavailable fallback and verifies zero launches. An authorized writer still passes the target lane gate.

## Non-goals

Broadening Claude role authorization, changing the Agent hook or proxy/gateway routing, enabling Claude at any site, or adding a second process runner.

## Acceptance

Run the card check and verify all named CLI fixtures execute. On an enrolled host, use the supported effort matrix from the installed CLI and retain default-route and explicit dry-run outputs.
