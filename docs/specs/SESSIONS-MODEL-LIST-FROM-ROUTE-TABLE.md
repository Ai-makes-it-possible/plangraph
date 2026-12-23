# SESSIONS-MODEL-LIST-FROM-ROUTE-TABLE

- plan_source. keeper item plangraph:SESSIONS-MODEL-LIST-FROM-ROUTE-TABLE (owner order of 2026-12-22: Claude 5.6 replaces 5.5; launcher refusals of 2026-12-23). Source digest SHA-256 4818500d7a11b21a1deea6a16ff36322ceee0f2ebab3f70281171e2d9d460e55 (of the item's block in the writer brief).
- base commit. 783d0716bd82eb34d8169a8c00943527220638e7
- card SHA-256. ba7fc1c5332c88604dc420c45342429fec202967fd560aab2aee6e033fffb09e
- tree SHA-256. e9765cab9014a4b20ee629a6de620b8e2375a7088c094a8f7e4d12b344903e33
- evidence_after_deploy. On the controller host `plangraph setup check` names the models its sessions file lacks, `plangraph setup apply` writes them, and a `plangraph_session_launch` dry run with `claude-sonnet-5-6` is accepted.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The session launcher accepts every model of the route table. No list of models in a local file decides any more.

## Decision sources

- On main the tool `plangraph_session_launch` is Python (`src/plangraph/spawner/session_tools.py:100-108`). It checks the model against the `models` list of the sessions file (`sessions.py:167`, `:369`), and `sessions_config.py:108-111` requires that list. The Rust daemon does not serve the session tools yet.
- The Rust launcher `pg-spawnd session` accepts any model (`rust/pg-spawnd/src/session/request.rs:146-180`; the model is passed to the client at `mod.rs:312-313`).
- Route table: `catalog/ai-registry.json`, key `models`. The routing skill calls it the one model truth (D-2038, `skills/routing-registry/SKILL.md`). Chosen over `src/plangraph/planner/legs.py`, which is frozen Python that Rust cannot read and whose Claude entries carry effort suffixes.
- The table on main lacks `claude-sonnet-5-6`, `claude-opus-5-6`, `claude-fable-5-2` and `claude-haiku-5-5`. S1 adds them, or the live check cannot pass.
- The freeze rule allows one added Python line per commit, a call of a `plangraph` verb, with the trailer `Python-Edit: port <verb>` (`rust/pg-policy/src/line_policy.rs:164-203`, `line_policy/port_invocation.rs:88-108`).

## State and ownership

- The registry is compiled into the Rust binaries, so a host needs no checkout path and a table change ships with a release.
- The rule, one function in `rust/worker-core/src/session_models.rs` (the launcher and `plangraph` share that crate): a model is admitted when it is a key of `models`; or its last `/` segment is one (the rule of the gateway witness, `docs/SPAWNER.md:236`); in both cases after dropping a trailing `[1m]`. The client aliases `sonnet`, `opus`, `haiku` and `fable` are admitted while the table holds a `claude-<alias>-` model. Ids retired by `src/plangraph/retired_models.py:6-17` (GPT-6.1, Gemini Flash) are refused.
- The sessions file stays the operator's file, mode 0600. Its `models` key stays known and optional; it is a written copy, never the authority.

## Call paths

- E1. `pg-spawnd session` (`request.rs::launch`). Slice S1: rule, table rows and Rust launcher.

- The restart fixture launches the unlisted `requested-model` over the saved `saved-model` and expects exit 0 (`tests/fleet_launch/restart.rs:35`, `:48`, `:261`). S1 changes both to two different admitted models (`claude-sonnet-5-5` requested, `claude-opus-5-5` saved), keeping its precedence assertion. Other fixtures pass `sonnet` and `haiku`, which are aliases.
- Add the four models to the registry as author-only entries in the shape of the Claude 5.5 entries (no provider, no leg). `python tools/registry.py check` and `validate` stay green.
- `request::launch` refuses a model the rule does not admit, directly after the role refusal and before any counter, lock or record, dry runs and forwarded launches included: exit 2, `fleet-launch: model <name> is not in the route table catalog/ai-registry.json; no launch`.

- E2. `plangraph session-config`, called by `plangraph_session_launch` and every other session action but `stop`. Slice S2, after S1.

- New verb `plangraph session-config`: reads one JSON object on stdin and prints it with `models` replaced by the table's admitted ids, the aliases, and those names of the input list that the rule admits (keeps spellings such as `mimo/mimo-v2.6-pro`). `efforts` or `permission_modes` that is not a non-empty list of non-empty strings becomes `[]`. Every other key is unchanged. Input that is no object: exit 2.
- In `sessions_config.py` delete the loop of lines 108-111, and replace `return cfg` of `_load_config` with the one line, exactly of this form:
  `return json.loads(__import__("subprocess").run(["plangraph", "session-config"], input=json.dumps(cfg, default=str), check=True, capture_output=True, text=True, timeout=10).stdout)`
  Commit that change with `Python-Edit: port session-config`. The file trust checks stay as they are and the verb never opens the file. `_check_choice` then refuses a model outside the table, and an `[]` effort or mode refuses every value.
- A missing or older `plangraph` binary makes every session action except `stop` fail closed. Install the binary before the checkout that calls it.
- Known limit: the tool's refusal keeps its wording (`model not allowed by config: '<name>'`) and does not name the table, because a second Python edit is not allowed. The Rust launcher and `setup check` name it. The full wording follows with the Rust port of the session tools.
- `docs/spawner-sessions.md`: the route table decides; `models` is optional; describe the verb and the setup component.

- E3. `plangraph setup check` and `apply`, component `session-models`. Slice S3, after S1 and independent of S2.

- `setup/manifest.toml` gains the component `session-models` (not explicit, target `.config/plangraph/sessions.json`, or the file of `$PLANGRAPH_SESSIONS_CONFIG`). A missing file is `skipped`; setup never creates one.
- `check` and `apply` use one function, the current list: the list S2 prints for the file's `models` (admitted ids, aliases, admitted old names), so retired ids are in neither. `check` reports `drift` exactly when `apply` would change the set, with one row `session-models missing <name>` per name it would add and `session-models unknown <name>` per name it would drop.
- `apply`: write the current list, keep every other key, write atomically with mode 0600, backup included; a second `apply` is `skipped` and `check` is then clean. Output holds model names, the component and its status only: no other value of the file, also not in errors.

## Reuse

`atomic::{lock,write,backup,regular}` and the manifest loop of `rust/plangraph-cli/src/setup.rs`; the existing refusal suite of the launcher; `_check_choice`, unchanged.

## Tests

Slice S1: X1 to X4 (worker-core rule tests and `refusals.rs::check_unlisted_model`, listed under `--list` and dispatched in the custom harness `fleet_launch_parity.rs`, where an unlisted `--exact` name runs nothing and passes, `:67-91`). Slice S2: X5 to X8 and X12. Slice S3: X9 to X11.

- X1. E1, changed. cargo target pg-worker-core::session_models::tests::table_models_aliases_and_prefixed_spellings_are_admitted. Asserts B1's admitted spellings.
- X2. E1, changed. cargo target pg-worker-core::session_models::tests::claude_5_6_is_in_the_route_table. Asserts B1's new table rows.
- X3. E1, changed. cargo target pg-worker-core::session_models::tests::unknown_and_retired_models_are_refused. Asserts B1's refused spellings.
- X4. E1, changed. cargo target fleet_launch_parity::refusals::check_unlisted_model. Asserts B1's refusal: `gpt-4` is refused with the table's name and leaves no record or counter (fails on base, where it launches); a dry run with `claude-sonnet-5-6` succeeds.
- X5. E2, changed. cargo target session_config::a_file_without_models_gets_the_table_list. Asserts B2's list holding `claude-sonnet-5-6`; fails on base (unknown verb).
- X6. E2, changed. cargo target session_config::an_old_list_cannot_add_an_unlisted_model. Asserts B2's authority of the table: `gpt-4` is not kept.
- X7. E2, changed. cargo target session_config::prefixed_spelling_is_kept_and_bad_efforts_become_empty. Asserts B2's kept spelling, `[]` for bad `efforts`, other keys unchanged.
- X8. E2, preserved. pytest tests/test_spawner_sessions_inputs.py::test_refuses_unlisted_model_effort_mode_mcp. Asserts B2's tool refusal. All `tests/test_spawner_sessions*.py` and `tests/test_quota_pause.py` pass unchanged with the built `plangraph` on `PATH`, the Windows job included.
- X12. E2, changed. cargo target session_config::the_session_tool_dry_run_uses_the_table_without_a_models_list. Asserts B2's tool path: the test starts `python3 -m plangraph.spawner.mcp` with the built `plangraph` on `PATH`, a sessions file without `models` (`PLANGRAPH_SESSIONS_CONFIG`) and a temporary git checkout with its origin, and calls `plangraph_session_launch` with `dry_run`: `claude-sonnet-5-6` is accepted, `gpt-4` refused. Without the Python line the file is refused, so it fails on the base. It drives the existing server over stdio and adds no Python.
- X9. E3, changed. cargo target setup_sessions::an_old_list_is_reported_with_the_missing_names. Asserts B3's report; fails on base (no such component).
- X10. E3, changed. cargo target setup_sessions::apply_writes_the_list_and_keeps_other_keys_and_mode. Asserts B3's written file, mode 0600; a second run is `skipped`.
- X11. E3, changed. cargo target setup_sessions::output_holds_no_other_value_and_a_missing_file_stays_missing. Asserts B3's output: a marker value of another key never appears.

## Non-goals

- The routed legs of the spawner (`planner/legs.py`, review and writer defaults) keep their 5.5 ids; replacing them is separate work.
- No port of the session tools to Rust, no new check of `efforts` or `permission_modes`, no change to the retirement check of the Python path (`sessions.py:155-156`).

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The launcher admits every model of the route table, `claude-sonnet-5-6` included, and refuses another with the table's name. | X1 X2 X3 X4 |
| B2 | E2 | The session tool admits table models when the sessions file names none, and no list in the file adds a model. | X5 X6 X7 X8 X12 |
| B3 | E3 | `setup check` names the missing models and `setup apply` writes them without showing or changing any other value. | X9 X10 X11 |

The card's check command and the named pytest modules are green, `setup_contract` stays green, and the pull request has its review from another model family. Each new source file has its `docs-map.d` entry and the changelog fragment names the change.
