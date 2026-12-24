# WEB-NEXT-SETTINGS

- plan_source. keeper item plangraph:WEB-NEXT-SETTINGS. Source digest SHA-256 240604ddfedc8a4d555e2dab1c57674af90196b38d486c36ae2e288821eda3c7 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 5c2df09e0cd989a96e1e5317c2033edd4f495fa5573f7fbdf5b0ef530ee15069
- tree SHA-256. e4233229cd7a43294e2241629fba5bfabce6c1d9861eeec498bcaaa5e509a57d
- evidence_after_deploy. Five settings picked at random on the three writer computers show on the page the value that the running service reports.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The page Settings shows every setting with its value, default, source file, scope and whether the running services use it.

## Decision sources

At the base: the React page below `ui/` (`ui/src/App.tsx`, `ui/src/shell/Shell.tsx:23`) has no Settings page; `live_page/web.rs::data` chooses the data files of a release; `deploy/feeder/policy.toml`, `configuration/rust_build.toml`, `configuration/hosts/example-host.toml` and `deploy/site.env.example` name the settings. No service reports what it loaded. SETTINGS-EFFECTIVE-PROJECT-LOOP-LIMITS-READBACK is not on main, so no project-limit resolver exists to reuse; when it lands the page takes it, no second one is written here.

Decided:

1. **One index**, `configuration/settings_index.toml`: per setting `id`, `name` (words), `group`, `file`, `key`, `default` (may be empty), `scope` (`hosts`, `projects`), `hidden` (true for a secret or private path) and `report` (`service:<name>`, `unit:<unit>:<property>` or `none`). The listed files are the four above; a host profile and the site file are read from the computer they are on, with the example as their schema.
2. **What a running service reports.** A service writes `~/.local/state/plangraph/effective/<service>.json` = `{service, at, values: {id: value}}` when it loads its settings. This item adds two writers: the feeder tick (after `feeder/runtime.rs::load_policy`) and the oversight runner (check periods, `runner.rs::run_checks`). `unit:` values come from `systemctl --user show`, which is the running manager's answer. Every other setting says `none` and shows `unknown`.
3. **In force**: `yes` when the reported value equals the file's value, `no` when it differs, `unknown` when there is no report or the report is older than 15 minutes; then the page shows the age of the last one. It is never derived from the file or a timestamp of the file.
4. **Commands.** `plangraph settings report --json` prints this computer's file values and reports. `plangraph settings publish --out FILE` runs it here and on every registered computer through `oversight/collect.rs::remote_command` (10 s each; a failure means `unknown`), and writes `settings.json`. The renderer runs it like `agents-view --publish`; a failure leaves the file out and names a fault.
5. **Nothing secret.** A `hidden` setting has the value `hidden`, and `source` then names only the repository file. Every other string passes the secret redactor and the private-word list that the agents view uses before it is written. Paths are repository-relative; a path of a computer's own file is its file name only.
6. **The page** groups by `group`, has a search over name, id and value, marks `no` rows and shows `source file:line`. Read only; changing is WEB-NEXT-SETTINGS-EDIT.

## State and ownership

Each service owns its report file (atomic write; a failed write is logged and never stops the service). The renderer owns `settings.json`. No lock, table or timer is added.

## Call paths

- E1. `plangraph settings report|publish` (new `settings_view.rs`, dispatched in `main.rs`).
- E2. The feeder tick and the oversight runner write their report.
- E3. `live_page/web.rs::data` adds `settings.json` to the release.
- E4. The page `#/settings`.

## Reuse

`oversight/collect.rs::targets` and `remote_command`, the redactor of the agents view, `ui/src/data/load.ts::loadFile`, `crate::atomic::write`. The line of a key is found with the TOML parser's spans, not by text search.

## Tests

- X1. E1, changed. cargo target plangraph-cli::settings_view::every_key_of_a_listed_file_is_in_the_index. Asserts B1's coverage of the four files, naming the missing key.
- X2. E1, changed. cargo target plangraph-cli::settings_view::a_service_with_another_value_is_marked. Asserts B2's `no` against a fixture report.
- X3. E1, changed. cargo target plangraph-cli::settings_view::a_silent_service_is_unknown_with_the_age. Asserts B2's `unknown` and age.
- X4. E1, changed. cargo target plangraph-cli::settings_view::no_secret_value_and_no_private_path_is_published. Asserts B1's hidden rows with invented values.
- X5. E2, changed. cargo target plangraph-cli::settings_view::the_feeder_tick_reports_what_it_loaded. Asserts B2's report file.
- X6. E3, changed. cargo target plangraph-cli::live_page::web::tests::a_release_holds_settings_json. Asserts B3's file in the release.

The page, each failing today: `ui/src/data/settings.test.ts` reads the file and refuses a broken one; `ui/tests/settings.spec.ts` "groups, search, marks and a 390x844 screen".

## Non-goals

No editing, no change to the old settings host `pg-spawnd settings-web`, no new daemon, no value taken from a file and called in force.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Every key of the listed files is in the published file or shown as hidden. | X1 X4 |
| B2 | E1 E2 | A differing service is marked and a silent one is unknown with its age. | X2 X3 X5 |
| B3 | E3 | The release holds `settings.json`. | X6 |
| B4 | E4 | The page shows, groups and searches the settings at 390x844. | judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
