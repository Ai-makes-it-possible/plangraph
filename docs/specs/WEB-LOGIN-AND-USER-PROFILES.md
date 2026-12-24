# WEB-LOGIN-AND-USER-PROFILES

- plan_source. keeper item plangraph:WEB-LOGIN-AND-USER-PROFILES. Source digest SHA-256 0cab3b5f8f7ed6be7598f6efeabddc0f5d2ceecc8daab89b4009eafd866b1828 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 968a61197c888def3b665134e204b4f079ae7039ec8388ff9eb50be9ea6d6bd3
- tree SHA-256. 5952e9d9465f03b538fb55046254dc45e93304720ac81a6ae8db1747f877208c
- evidence_after_deploy. The owner presses "Change user", continues as a second user, returns to the page and saves a profile there; then `plangraph owner profiles` lists both users with their times. All of it runs through the real front proxy, after that proxy was told to forward `POST /next/api/profile` (`deploy/keeper-proxy/README.md`), and the second user reads only the given projects there.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The page names the signed-in user and lets that user change; each login has a profile; the owner writes, and every other listed user reads only the projects given to them, in the service and in the published data.

## Decision sources

At the base: the login stands before the page and the owner service reads its name from `Remote-User` (`owner_web/serve.rs::admit`); `requests.rs::state` gives another login an empty state with `can_write: false`; the data files are static and complete for every signed-in user (`deploy/nginx/plan-page.conf.example`, `live_page/web.rs::data`); the page shows no user name.

Decided:

1. **Users file** `web-users.toml`, table `[users.<login>]` with `projects = [..]`. A login is `[a-z0-9._-]{1,64}` and does not start with a dot. The owner is `owner_login` of `owner-web.toml`, needs no entry and sees all. The owner service reads the file named by its new key `users_file`, the renderer the one named by `PLANGRAPH_WEB_USERS`. Every other login has the role `none`.
2. **Published data.** For every listed user the release holds `users/<login>/plan.json` and `groups.json`. `plan.json` keeps `generated`, `head_seq` and the items of the given projects, each with these fields only: key, project, id, title, description, state, track, priority, depends_on (keys of given projects only), done_criteria, kind, waits_on_operator, created_at, updated_at, done_at, and `choices` (options with id, label, consequence; default; deadline; multiple; `blocks` and `refs` limited to the given projects). That is all the Questions page needs to show an asked question read-only; no answer is included. Nothing about agents, hosts, pull requests, knowledge, answers or claims is written for a reader. `groups.json` keeps only the given projects. A users file that cannot be read gives no reader folder and one alert; the owner's files are published as before.
3. **Web server.** `/`, `/index.html` and every data file are served from the viewer's folder; only `assets/` is shared. The owner gets the release root, any other well-formed login `users/<login>/`, anything else a folder that does not exist. This is a `map` in a new `plan-page-map.conf.example` for the `http` block; a location of the example then reads from `current$plan_view/`. The publisher copies the new interface's `index.html` into each reader folder, never the old page: with `PLANGRAPH_WEB_MAIN=old`, where the old page with its whole snapshot is `current/index.html` (`web.rs`), a reader folder gets no index, and the `@old` fallback is the owner's only. The login is the server's own: `$remote_user` with basic auth, the sign-in service's reply with `auth_request`; either replaces a `Remote-User` of the browser.
4. **Service.** `GET state` adds `login`, `role` (`owner`, `reader`, `none`), `projects`, `profile` and `logout_url`. A reader still gets no answers, no order and no names of the owner. `POST profile` `{request_id, replaces, name, language, colours, order}` saves the profile of the login in the header, never of a login in the body, for the owner and readers; a role `none` gets 403. Rows are stored like orders (`trace_id` `owner-profile`, `key` = login). `name` is at most 80 characters, `language` `en` or `de`, `colours` `system`, `light` or `dark`, `order` a list of the user's projects (empty for the owner, whose project order is the saved order that exists).
5. **Change user** opens `logout_url` (new optional key of `owner-web.toml`) with `rd=<this page>`. Without the key the button is not shown.
6. The service gets `plangraph owner profiles [--json]`, a read command.
7. A reader's page shows Projects and read-only Questions; Now and Pull requests are not offered. No password, session or cookie of our own.
8. **One viewer per open page.** The page reads the state before the data files, and when a later state read names another login it reloads, so nothing loaded for one viewer stays on screen for another (`ui/src/data/useData.ts` loads once per page load today).

## Open points

- O1. What does "language" mean? Options: (a) the profile stores it and the page uses it for dates, numbers and `lang`; the page text stays English and translating it is its own item. (b) This item also translates every page text into German. Default: (a).
- O2. May a reader save a profile? Options: (a) yes, only their own. (b) Only the owner saves; readers get the defaults. Default: (a).

## State and ownership

The owner service owns the profile rows; it keeps no state of its own. The renderer owns the reader folders, rebuilt in every release, so a removed user disappears with the next one. The operator owns the users file and the web server configuration; a change in the Server repository goes through its own session.

## Call paths

- E1. `GET /next/api/state`.
- E2. `POST /next/api/profile` and `plangraph owner profiles`.
- E3. The publisher writes the release (new `live_page/reader_view.rs`, called from `web.rs::release`).
- E4. The web server answers a request for a data file.
- E5. The page: header, profile page, reader view.

## Reuse

`store.rs` (the row chain with `replaces`), `requests.rs` (request ids and repeats), `web_release::publish` (nested files), the nginx harness of `deploy_nginx_tests.rs`, `lib/useStored.ts`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::owner_web::profiles::the_state_names_the_login_and_its_role. Asserts B1's login, role, profile and `logout_url`.
- X2. E2, changed. cargo target plangraph-cli::owner_web::profiles::a_profile_is_stored_under_the_login_that_sent_it. Asserts B2's row, read back and listed by the command.
- X3. E2, changed. cargo target plangraph-cli::owner_web::profiles::an_unknown_login_and_a_doubled_header_write_nothing. Asserts B3's refusals and unchanged rows.
- X4. E1, changed. cargo target plangraph-cli::owner_web::profiles::a_reader_gets_only_its_projects_and_nothing_of_the_owner. Asserts B3's state of a reader.
- X5. E3, changed. cargo target plangraph-cli::live_page::reader_view::tests::a_reader_folder_holds_only_the_given_projects. Asserts B4's items, fields and dependencies with invented names.
- X6. E3, changed. cargo target plangraph-cli::live_page::reader_view::tests::a_broken_users_file_gives_no_folder_and_one_alert. Asserts B4's failure rule.
- X7. E4, changed. cargo target plangraph-cli::live_page::publish::tests::deploy_nginx::each_viewer_reads_only_their_own_data. Asserts B5's owner, reader, unknown user, forged header and another reader's path against a real nginx, in both page modes.

Page tests, each failing today: `ui/tests/profile.spec.ts` "names the user and offers the change", "saves and applies a profile", "a reader sees only the given projects, an asked question with its options, and cannot answer", "an open tab that changes from the owner to a reader drops the owner's data"; the state reply file `tests/owner_web/replies.json` is updated with the service.

## Non-goals

No password store, no user management on the page, no role between owner and reader, no translation of page text (O1), no filtering of the keeper API.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 E5 | The page names the user and Change user leaves for the sign-out address. | X1<br>judged E5: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |
| B2 | E2 | A profile is stored by login name and comes back. | X2 |
| B3 | E1 E2 | A user without rights gets no data and writes nothing; a reader gets only the given projects. | X3 X4 |
| B4 | E3 | A reader folder holds only the given projects. | X5 X6 |
| B5 | E4 | The web server gives each viewer only their own page and data, old page included. | X7 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
