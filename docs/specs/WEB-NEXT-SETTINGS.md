# WEB-NEXT-SETTINGS

- plan_source. keeper item plangraph:WEB-NEXT-SETTINGS. Source digest SHA-256 240604ddfedc8a4d555e2dab1c57674af90196b38d486c36ae2e288821eda3c7 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. c541d364569c96dfa431537cd9e7d1478ab63b6f38e26a0821f25c3c177b5da4
- tree SHA-256. a270242a815d21997a5706503b70fe3d40a4e8ef85e8b2d277271b85a651ec84
- evidence_after_deploy. Five settings picked at random on the three writer computers show on the page the value that the running service reports.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The page Settings shows every setting with its value, default, source file, scope and whether the running services use it.

## Decision sources

At the base: the React page below `ui/` (`ui/src/App.tsx`, `ui/src/shell/Shell.tsx:23`) has no Settings page; `live_page/web.rs::data` chooses the data files of a release; `deploy/feeder/policy.toml`, `configuration/rust_build.toml`, `configuration/hosts/example-host.toml` and `deploy/site.env.example` name the settings. No service reports what it loaded. SETTINGS-EFFECTIVE-PROJECT-LOOP-LIMITS-READBACK is not on main, so no project-limit resolver exists to reuse; when it lands the page takes it, no second one is written here.

Decided:

1. **One index**, `configuration/settings_index.toml`: per setting `id`, `name` (words), `group`, `file`, `key`, `default` (may be empty), `scope` (`hosts`, `projects`), `hidden` (true for a secret or private path) and `report` (`service:<name>`, `unit:<unit>:<property>` or `none`). The listed files are the four above and `rust/plangraph-cli/src/oversight/checks.toml` (check periods). Each value is resolved by the function its reader uses, highest first:
   - feeder policy: the file the unit gives as `--policy`, else `deploy/feeder/policy.toml`;
   - Rust build: environment, `~/.config/plangraph/rust-build.env`, `configuration/rust_build.toml` (`RustBuild::resolve`);
   - host profile: `configuration/hosts/<host>.toml` of the checkout (`HostProfile::path_in`);
   - site: environment, then the file `PLANGRAPH_SITE_ENV` names, else `~/.config/plangraph/site.env`; the example is only the schema;
   - check periods: built into the program from `checks.toml`.
2. **What a running service reports.** A service writes `~/.local/state/plangraph/effective/<service>.json` = `{service, at, values: {id: value}}` once it has accepted and is using its settings. Two writers, each only in a process systemd started as a service (`SYSTEMD_EXEC_PID` equals its process id), so a run from a shell writes nothing: the feeder tick, in `feeder/runtime/reads.rs::decision` after the policy passed its checks and the host was not excluded, with `--dry-run` too, because the shipped `pg-feeder.service` passes it; and the oversight runner (`runner.rs::run_checks`). A rejected policy or an excluded host writes nothing, so the old report ages. `unit:` values come from `systemctl --user show`. Every other setting says `none` and shows `unknown`.
3. **In force**: `yes` when the reported value equals the file's value, `no` when it differs, `unknown` when there is no report or the report is older than 15 minutes; then the page shows the age of the last one. It is never derived from the file or a timestamp of the file.
4. **Commands.** `plangraph settings report --json` prints this computer's file values and reports. `plangraph settings publish --out FILE` runs it here and on every registered computer through `oversight/collect.rs::remote_command` (10 s each; a failure means `unknown`), and writes `settings.json`. The renderer runs it like `agents-view --publish`; a failure leaves the file out and names a fault.
5. **Nothing secret.** A `hidden` setting has the value `hidden`, and `source` then names only the repository file. Every other string passes the mask of the agents view before it is written (secret redactor and private-word list; no readable list withholds the string), moved from the `pg-spawnd` binary's private `agent_view_projection.rs` into `pub mod redact_words` of `worker-core` and called by both. Paths are repository-relative; a path of a computer's own file is its file name only.
6. **The page** groups by `group`, has a search over name, id and value, marks `no` rows and shows `source file:line`. Read only; changing is WEB-NEXT-SETTINGS-EDIT.
7. **Who sees it.** Menu entry and `#/settings` show only when `settings.json` loads for the viewer. The reader folders of WEB-LOGIN-AND-USER-PROFILES do not hold it, so the web server refuses a reader and the route says `Not available`. WEB-NEXT-CONNECTED-APPS checks the file under `publisher-data` as optional.

## State and ownership

Each service owns its report file (atomic write; a failed write is logged and never stops the service). The renderer owns `settings.json`. No lock, table or timer is added.

## Call paths

- E1. `plangraph settings report|publish` (new `settings_view.rs`, dispatched in `main.rs`).
- E2. The feeder tick and the oversight runner write their report.
- E3. `live_page/web.rs::data` adds `settings.json` to the release.
- E4. The page `#/settings`.

## Reuse

`oversight/collect.rs::targets` and `remote_command`, the mask of the agents view in `redact_words`, `ui/src/data/load.ts::loadFile`, `crate::atomic::write`. The line of a key is found with the TOML parser's spans, not by text search.

## Tests

- X1. E1, changed. cargo target plangraph-cli::settings_view::every_key_of_a_listed_file_is_in_the_index. Asserts B1's coverage of the five listed files, naming the missing key.
- X2. E1, changed. cargo target plangraph-cli::settings_view::a_service_with_another_value_is_marked. Asserts B2's `no` against a fixture report.
- X3. E1, changed. cargo target plangraph-cli::settings_view::a_silent_service_is_unknown_with_the_age. Asserts B2's `unknown` and age, also for a computer that cannot be reached.
- X4. E1, changed. cargo target plangraph-cli::settings_view::no_secret_value_and_no_private_path_is_published. Asserts B1's hidden rows with invented values.
- X5. E2, changed. cargo target plangraph-cli::settings_view::the_feeder_tick_reports_what_it_loaded. Asserts B2's report file from the arguments of the shipped `deploy/systemd/pg-feeder.service`, and none from a shell, after a rejected policy or on an excluded host.
- X6. E3, changed. cargo target plangraph-cli::live_page::web::tests::a_release_holds_settings_json. Asserts B3's file in the release.
- X7. E1, changed. cargo target plangraph-cli::settings_view::the_report_follows_each_source_order. Asserts B1's winner and source file when `settings report` runs with a value at each level.

The page, each failing today: `ui/src/data/settings.test.ts` reads the file and refuses a broken one; `ui/tests/settings.spec.ts` "groups, search, marks and a 390x844 screen" and "no file, no menu entry".

## Non-goals

No editing, no change to the old settings host `pg-spawnd settings-web`, no new daemon, no value taken from a file and called in force.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Every key of the listed files is in the published file or shown as hidden. | X1 X4 X7 |
| B2 | E1 E2 | A differing service is marked and a silent one is unknown with its age. | X2 X3 X5 |
| B3 | E3 | The release holds `settings.json`. | X6 |
| B4 | E4 | The page shows, groups and searches the settings at 390x844. | judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
