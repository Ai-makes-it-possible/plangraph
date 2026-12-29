# Web interface connections

Run `plangraph live-page connected URL COMMIT --link REFERRING-PAGE` with the deployed
`/next/` URL and its expected UI build revision. Repeat `--link` for each referring
project. The checker sends anonymous requests and fails on exposed private content,
unexpected status codes and failed checks. Each API method must return 401. A 401 or
403 for a private page or data file leaves the contents for the owner to check. An
old address may also redirect directly to the protected replacement.

To check ages, save the deployment's JSON files while signed in as owner and pass the
directory of saved files as `--data-dir DIR`. Use files from one release. The command
verifies anonymous refusal before reading each local copy. With this option it also
runs `pg-spawnd agents-view --json` and compares that collection with the saved
inventory. If PATH lookup fails, the checker tries `$HOME/.local/bin/pg-spawnd`
only when HOME is set and nonempty. The comparison reports missing or unreadable
hosts even when only one inventory names them. Live runs started after that host's
published reading are reported separately. Paired rows of unknown liveness are
reported separately from running matches.

For a deployment with batch publication disabled, also pass `--batches-off`.
The audit requires anonymous refusal and checks that the owner data directory
has no `batches.json`. Without an owner directory, record a signed-in observation
that the file is absent before passing `--observe batches`.

The plan's Keeper read and the agents' collection have a 15-minute limit. Other files
have a 24-hour limit. The checker uses the groups source file time, the last successful
pull-request refresh, the knowledge export time, the settings and telemetry projection
times, the batch publication time, and the last resource history observation. A pull-request collector error
fails even if the last successful refresh is recent. Inspect telemetry chart coverage
and source warnings in the signed-in page.
The release test checks the copied groups file against its source modification time.

| Connection | Check | Test or operator observation |
| --- | --- | --- |
| start | Check anonymous refusal and inspect the signed-in SPA | `connected::tests::http_fixture::connected_reports_protection_and_fails_on_exposure`. The owner opens the signed-in start page. |
| libraries | Read the built page's JavaScript, CSS and their assets | `connected::tests::http_fixture::reads_asset_graph_and_owner_data`. The owner checks signed-in asset loads and verifies that their URLs refuse anonymous fetches. |
| build | Compare the stamp in the built HTML to ten digits of the expected revision | `connected::tests::build_revision_is_exact` and `kept.spec.ts`. The owner compares the signed-in build stamp. |
| container | Serve the complete folder through the same /next/ path | `connected::tests::http_fixture::reads_asset_graph_and_owner_data`. The owner checks signed-in asset and data requests below /next/. |
| plan | Read plan.json and the last successful Keeper read time | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `web_stamp::tests` |
| groups | Read groups.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` |
| agents | Read agents.json and its age | `connected::tests::agents_comparison_reports_missing_extra_silent_and_old` |
| pulls | Read pull-requests.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` |
| settings | Read settings.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `settings.spec.ts` |
| telemetry | Read telemetry.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `telemetry.spec.ts` |
| history | Read resource-history.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `resource-history.spec.ts` |
| batches | Check anonymous refusal, then verify the owner file's stage records and age or its absence when publication is disabled | `connected::tests::each_data_file_fails_when_missing_invalid_or_old`, `connected::tests::http_fixture::disabled_batches_require_absence_even_with_an_observation` and `now-batches.spec.ts` |
| knowledge | Read kg-export.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` |
| state | GET /next/api/state gives 401 | `connected::tests::anonymous_api_requires_401` |
| answer-history | GET /next/api/history gives 401 | `connected::tests::anonymous_api_requires_401` |
| answer | POST /next/api/answer gives 401 | `connected::tests::anonymous_api_requires_401`, then owner checks a signed-in save |
| order | POST /next/api/order gives 401 | `connected::tests::anonymous_api_requires_401` |
| undo | POST /next/api/undo gives 401 | `connected::tests::anonymous_api_requires_401` |
| later | POST /next/api/later gives 401 | `connected::tests::anonymous_api_requires_401` |
| more | POST /next/api/more gives 401 | `connected::tests::anonymous_api_requires_401` |
| profile | POST /next/api/profile gives 401 | `connected::tests::anonymous_api_requires_401`, then owner checks a signed-in profile save |
| old-root | / serves the old interface or redirects to /next/ | `connected::tests::old_address_requires_a_page_or_exact_redirect` |
| old-page | /plan-cdn.html serves the old interface or redirects to /next/ | `connected::tests::old_address_requires_a_page_or_exact_redirect` |
| project-links | Each supplied referring page links to /next/ | `connected::tests::project_links_point_to_the_deploy` |
| fleet | Compare one published agent snapshot with one spawner collection | `connected::tests::agents_comparison_reports_missing_extra_silent_and_old` and `connected::tests::fleet_collection_uses_the_installed_spawner_fallback` |
| session-end | Inspect the login proxy | `login.spec.ts` exercises the fixture. The owner signs in, checks their own data and the write methods, ends the session and verifies a fresh sign-in is required. |
| alarm | Inspect the publisher's 24-hour alarm | `legacy_state_stuck_alarm_retries_and_rearms_on_same_head` exercises the threshold. The owner checks the configured alert route and publisher records. |
| live-updates | Inspect Keeper live updates | The owner observes an update arriving without reload and confirms reconnection after a disconnect. |
| phone | Use the signed-in site | `shell.spec.ts` and `profile.spec.ts` exercise fixtures. The owner opens the pages at 390 px and 1,400 px and checks for sideways scrolling. |

`anonymous_inventory_covers_every_owner_endpoint` matches the checklist to the owner service.
The owner checks reader-specific plan and group files and refusal of `batches.json` after signing in as a reader.
The anonymous audit cannot verify which projects a signed-in reader is allowed to see.
The Server repository owns rollout changes to the login proxy and web container.

Before removing the old page or its publisher switch, run with `--retire-old`.
Retirement requires all rows of [VIEWS.md](VIEWS.md) and every connection to pass.
Pass `--observe NAME` after recording the individual signed-in observation. For
protected bookmarks and referring pages, follow the old address or link while
signed in and verify it opens the intended view. An observation cannot clear a
failed anonymous check or a failed local data comparison.
