# Web interface connections

Run `plangraph live-page connected URL COMMIT --link REFERRING-PAGE` from a host that
can run `pg-spawnd agents-view --json`. Use the deployed `/next/` URL and its expected
UI build revision. Repeat `--link` for each other project's page that points to it.
The checker sends unauthenticated requests, reads but does not change the site, and
fails on any bad result. It sends an empty body to each write endpoint to verify only
the edge's 401. Redirects are checked without following them. JSON ages are in seconds.
The plan and agent data use their source clocks, with a 15-minute limit. Other JSON
uses the HTTP Last-Modified header and a 24-hour limit.

| Connection | Check | Test or operator observation |
| --- | --- | --- |
| start | GET /next/ serves the SPA | `connected::tests::http_representations_are_checked` |
| libraries | Read the built page's JavaScript, CSS and their assets | `web_check::tests` and `connected::tests::http_representations_are_checked` |
| build | Compare the stamp in the built HTML to ten digits of the expected revision | `connected::tests::build_revision_is_exact` and `kept.spec.ts` for the built page |
| container | Serve the complete folder through the same /next/ path | `web_check::tests` and `connected::tests::http_representations_are_checked` |
| plan | Read plan.json and the last successful Keeper read time | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `web_stamp::tests` |
| groups | Read groups.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` |
| agents | Read agents.json and its age | `connected::tests::agents_comparison_reports_missing_extra_silent_and_old` |
| pulls | Read pull-requests.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` |
| settings | Read settings.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `settings.spec.ts` |
| telemetry | Read telemetry.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `telemetry.spec.ts` |
| history | Read resource-history.json and its age | `connected::tests::each_data_file_fails_when_missing_invalid_or_old` and `resource-history.spec.ts` |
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
| fleet | Compare one published agent snapshot with one spawner collection | `connected::tests::agents_comparison_reports_missing_extra_silent_and_old` and `now.spec.ts` |
| session-end | Inspect the login proxy | `login.spec.ts` exercises the fixture. The owner signs in, checks their own data and the write methods, ends the session and verifies a fresh sign-in is required. |
| alarm | Inspect the publisher's 24-hour alarm | `legacy_state_stuck_alarm_retries_and_rearms_on_same_head` exercises the threshold. The owner checks the configured alert route and publisher records. |
| live-updates | Inspect Keeper live updates | The owner observes an update arriving without reload and confirms reconnection after a disconnect. |
| phone | Use the signed-in site | `shell.spec.ts` and `profile.spec.ts` exercise fixtures. The owner opens the pages at 390 px and 1,400 px and checks for sideways scrolling. |

`anonymous_inventory_covers_every_owner_endpoint` matches the checklist to the owner service.
The owner checks reader-specific plan and group files after signing in as a reader.
The anonymous audit cannot verify which projects a signed-in reader is allowed to see.
The Server repository owns rollout changes to the login proxy and web container.

Before removing the old page or its publisher switch, run the same command with
`--retire-old`. The command refuses if any row of [VIEWS.md](VIEWS.md) is missing
or if any connection is bad or untested. Pass `--observe NAME` for each manual
row only after recording the owner observation above.
