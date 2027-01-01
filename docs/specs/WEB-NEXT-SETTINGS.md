# WEB-NEXT-SETTINGS

- plan_source. Keeper item `plangraph:WEB-NEXT-SETTINGS` (owner orders 2026-12-22, D-7464); SHA-256 of the item's block in the writer brief `00cf114a14937fa38028c63e41aa7a39129e43bb3d649127780937d7b9a235ca`.
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. cf4796ba72849e70230d6d566d3b764b8fe95498179013c8853e8bcf01fa6f62
- tree SHA-256. 637cd223ce44d331fc73c5bf3c0a93b5e5f507ad78030e312b23815358756ebf
- evidence_after_deploy. Open Settings on the live page and compare five settings on the three hosts with what the reporting service says.

Written by the implementer together with the change; no separate design review ran.

## Objective

A read-only page Settings shows each setting with its name in words, value, default, source file and line, computers and projects, and whether the running service uses it (yes, no, unknown with a reason).

## Decision sources

The item text. React and TypeScript below `ui/` (D-7467). New logic in Rust (D-7207).

## State and ownership

`configuration/settings-page.toml` is the one list: every source, every key, its words, and how its running value is read. `rust/plangraph-cli/src/settings_page.rs` owns `settings.json`; it changes no setting. It reads back only the last published `settings.json`, to keep the time of a service's last answer.

A running value comes only from a report of a running service, never from the file:
- the feeder's newest tick with `limits`, from its event log or the shadow record of the scheduled dry tick;
- the published agent list (`pg-spawnd agents-view --publish`), for writer places and the models at work;
- the writer placement sampler (`pg-fleet-series sample`), for the local memory floor and effective writer cap in its admission inputs;
- systemd's loaded timer and service properties;
- the publisher's own environment.

Without such a report the row is `unknown` with the reason. A running value names the computer it was read on.
The sampler writes its private receipt after publishing the placement inputs. Agent inventory
collection carries the answer time with the values. The receipt expires after 120 seconds and
Settings retains the answer time when the sampler is silent. Older disk-derived receipts and
timestamps from older Settings releases carry no service provenance. Other registry limits
remain unknown unless their catalogue entries have an independent service reader.

A value is `hidden` when the list says so, when its key is not listed, or when it looks like a secret, a path or a host address. The whole document then goes through the private-word mask of `agents.json`.

## Call paths

- E1. `plangraph live-page publish`: `live_page/web.rs::data` calls `settings_page::published` once and puts the result into the release.
- E2. `plangraph settings-export --tree DIR --out FILE`: the same document, made by hand.
- E3. The page `#/settings`: `ui/src/pages/SettingsPage.tsx` loads `settings.json` each time it is opened.

## Reuse

`worker-core/src/private_words.rs` for the mask, `worker-core/src/hosts.rs` for the host and its trusted checkout, `feeder::Policy::default` and `site::config::SiteConfig::default` for defaults, `ci_watch::logs::scrub` for secrets, `data/load.ts::loadFile` for the file.

## Acceptance

| ID | Entry | Observable result | Evidence |
|---|---|---|---|
| B1 | E2 | Every key of each listed repository file is in the list, and every configuration file is listed or excluded with a reason. | X1 X2 |
| B2 | E2 | A row names its value, its source file and line, its computers and projects, whatever order a JSON object has. | X3 X4 |
| B3 | E2 | A service that runs with another value is marked; a silent service or an inactive timer is unknown, with the last answer. | X5 X6 X7 |
| B4 | E2 | The values of the scheduled dry feeder tick are read as running values. | X8 |
| B5 | E2 | Models and writer places come from the published agent list; a gap in it is unknown, never nobody at work. | X9 X10 X11 X12 X13 |
| B6 | E2 | The host profile is the one admission reads in the trusted checkout. | X14 |
| B7 | E1 | A running value names the computer it was read on. | X15 |
| B8 | E1 | With no alarm item set, the one the publisher takes is shown. | X16 |
| B9 | E1 | No private word stands in settings.json; without a readable word list nothing is published and old copies are removed. | X17 X18 |
| B10 | E2 | No secret, private path or host address stands in settings.json. | X19 |
| B11 | E1 | The release holds settings.json for a tree that lists settings. | X20 |
| B12 | E3 | The page groups, searches and marks the settings, names the computer, reads the file again on each opening and fits 390x844. | judged: the page is tested by Vitest and Playwright, which are no cargo targets / ui/src/model/settings.test.ts and ui/tests/settings.spec.ts pass at all three sizes / the summary lines of the two runs |

- X1. E2, changed. cargo target plangraph_cli::settings_page::tests::coverage::every_key_of_a_listed_repository_file_is_named_in_the_list. Asserts B1's observable result.
- X2. E2, changed. cargo target plangraph_cli::settings_page::tests::coverage::every_configuration_policy_and_limits_file_is_listed_or_excluded. Asserts B1's observable result.
- X3. E2, changed. cargo target plangraph_cli::settings_page::tests::a_setting_names_its_value_source_line_and_scope. Asserts B2's observable result.
- X4. E2, changed. cargo target plangraph_cli::settings_page::tests::a_line_is_the_settings_own_also_where_the_id_comes_after_it. Asserts B2's observable result.
- X5. E2, changed. cargo target plangraph_cli::settings_page::tests::a_service_that_runs_with_another_value_than_its_file_is_marked. Asserts B3's observable result.
- X6. E2, changed. cargo target plangraph_cli::settings_page::tests::a_silent_service_is_unknown_with_the_age_of_its_last_answer. Asserts B3's observable result.
- X7. E2, changed. cargo target plangraph_cli::settings_page::tests::a_timer_that_is_not_active_is_unknown. Asserts B3's observable result.
- X8. E2, changed. cargo target settings_feeder::every_value_the_list_takes_from_the_feeder_is_read_from_its_scheduled_tick. Asserts B4's observable result.
- X9. E2, changed. cargo target settings_models_cli::the_models_of_listed_writers_and_reviewers_are_told_apart. Asserts B5's observable result.
- X10. E2, changed. cargo target settings_models_cli::an_agent_without_a_role_or_model_is_not_counted_as_nobody_at_work. Asserts B5's observable result.
- X11. E2, changed. cargo target settings_models_cli::a_source_the_collector_could_not_read_is_not_counted_as_nobody_at_work. Asserts B5's observable result.
- X12. E2, changed. cargo target settings_models_cli::a_list_that_could_not_be_published_leaves_its_rows_as_unknown. Asserts B5's observable result.
- X13. E2, changed. cargo target settings_models_cli::a_computer_that_answers_without_agent_rows_still_reports_its_places. Asserts B5's observable result.
- X14. E2, changed. cargo target plangraph_cli::settings_page::tests::the_host_profile_is_the_one_admission_reads. Asserts B6's observable result.
- X15. E1, changed. cargo target plangraph_cli::live_page::web::tests::switch::a_value_read_on_this_computer_names_the_computer. Asserts B7's observable result.
- X16. E1, changed. cargo target plangraph_cli::live_page::web::tests::switch::without_an_alarm_item_the_settings_name_the_one_the_publisher_takes. Asserts B8's observable result.
- X17. E1, changed. cargo target plangraph_cli::live_page::web::tests::switch::a_private_receiver_name_stands_nowhere_in_the_published_settings. Asserts B9's observable result.
- X18. E1, changed. cargo target plangraph_cli::live_page::web::tests::switch::without_a_readable_word_list_no_settings_are_published_and_old_ones_are_withdrawn. Asserts B9's observable result.
- X19. E2, changed. cargo target plangraph_cli::settings_page::tests::private::no_secret_value_private_path_or_host_address_is_published. Asserts B10's observable result.
- X20. E1, changed. cargo target plangraph_cli::live_page::web::tests::switch::the_release_holds_the_settings_of_a_tree_that_lists_them. Asserts B11's observable result.

## Non-goals

Changing a value (WEB-NEXT-SETTINGS-EDIT). Project loop limits wait for SETTINGS-EFFECTIVE-PROJECT-LOOP-LIMITS-READBACK, which is not on the base; no second resolver is built. Theme and text size: `ui/` has no control for them on the base, so none is moved or added. Another computer's timers and environment are not read.

## Dispatch prerequisites

- Held at dispatch false
