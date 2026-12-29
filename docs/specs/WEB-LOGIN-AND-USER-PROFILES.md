# WEB-LOGIN-AND-USER-PROFILES

- plan_source. Keeper item `plangraph:WEB-LOGIN-AND-USER-PROFILES`; batch brief ui-14, part 2.
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. a1c28b002f268b6707fb4a968dfad971ca9277b9a4bd74f62f7300e6016b91de
- tree SHA-256. 254cc84b424ffba1b5716b8ada8bccaf6ac9d6b8dfd47905a6b28dbf810bd9d5
- evidence_after_deploy. On the live page: the signed-in name is shown, "Change user" ends at the sign-in
  of the login proxy and comes back to the page; a reader's browser gets only the files of their projects.

## Objective

The page shows who is signed in, lets the user change, and keeps a profile per login. The owner writes; a
reader gets only the projects given to them.

## Decision sources

- Owner, 2026-12-23: "there should also be a login system and user profile for the plangraph UI so it is
  possible to change the user."
- No password store of our own: the login stays with the login proxy, the service gets `Remote-User`.

## State and ownership

- E2 `owner-web.toml`: `sign_out_url` (optional, the sign-out address of the login proxy) and a table
  `[readers]`, `login = ["project", …]`. A reader's login differs from the owner's even in another case, has only letters, digits and `._@-`, at most 64, and does not start with a dot: it names
  a folder of the published data. Without the table no login is a reader.
- E3 A profile is a chain of keeper messages of trace `owner-profile` under the key of the login, to
  `owner-log`, as the project order: `name` (shown name, at most 64 characters, empty for the login),
  `colours` (`system`, `light`, `dark`), `order` (projects, for a reader only; the owner's order stays the
  saved order). An optional language in that profile formats dates and numbers. Page text stays English.
- E3 Who sees a profile (decided by the driver on the review of this batch): it stays in the keeper's messages.
  The principals that read the keeper are the owner's own agents, which read the owner's answers there already;
  a web reader never reaches the keeper, and the service gives each login its own profile only. A profile
  therefore holds a shown name, colours and an order of projects and nothing else: a request with any other
  field is refused. The page says beside the form who can read it.

## Call paths

- E2 `rights.rs` names who asks. A reader and the owner may `POST /next/api/profile`; a reader may write
  nothing else. Every other login reads nothing and writes nothing, as before.
- E3 `GET state` of a reader: `can_write: false`, no answers, reminders, requests or history, the projects
  given (`reader.projects`), their order by the profile (with the profile's `seq`, without which the page
  takes no order), and their own profile. A profile that names a
  project not given is refused, and a project taken back leaves the order. The service gives a reader no
  content of an item: the owner's answers are not given, and the page words them as "Your answer".
- E2 `Remote-User` alone identifies the caller and determines their rights. A write with
  `Plangraph-Login` must supply one readable, nonempty value that exactly matches `Remote-User`. A
  present header that fails this check gets 403. With the header entirely absent, the owner may still
  save answers, order, undo, reminders and requests for information with the same checks as on main.
  Owner and reader profile writes get 403 with `profile not set up yet` when the header is absent. All
  other writes without the header get 403.
- E2 The page sends `Plangraph-Login` on every state read, using a probe value before it knows the
  login. The state includes `login_header`, a boolean that reports only whether the header arrived.
  The value of the read header has no effect on admission. When the flag is false, the menu shows
  “Profile not set up yet” in place of the owner or reader profile form, and the reader
  sees that saving is unavailable. A later state read can enable saving in the open tab.
- E3 The profile is read before the look-ups of a take, and a state whose profile cannot be read is given without
  it. A conflict names no project that is not given any more.
- E1 A state for a different login or a refusal drops the former viewer's data files, learned questions,
  pages and open forms. Recovery fetches the files again under the admitted login. On reload, learned
  wording is held back until the state names its login. Entries without a login are discarded. Drafts stay
  stored under their own login and are shown to it only.
- E1 The state names `sign_out`; the page adds its own address as `rd`, so that the login comes back.
- E4 The colours of the profile are set on the page by switching its `prefers-color-scheme` rules.
- E5 The publisher reads `[readers]` of the file that `PLANGRAPH_WEB_READERS` names and writes
  `plan.json`, `groups.json` and `project-progress.json` under `readers/<login>/` for the granted projects.
  Both interface modes build these projections. Project progress is available when the publisher has a
  Keeper token configured. The Now page omits the section when the optional progress file is absent.
  It drops other projects' dependency keys and keeps fleet, agents, decision texts, pull requests
  and graph export in the owner release. An unreadable or invalid readers file gives no reader files
  and an alert.
  A state read that changes a tab's project grants or reader status clears its plan data and learned
  questions, then fetches the files again for the current grants.
  Batch receipts are owner-only and require publisher opt-in. Now omits the section when the file is absent or refused.

## Hand-over: the proxy of the published data (Server repository, not done here)

The published files are served by the web container, outside the service. Until this step is in place a
reader must not be let through to the page. The step, in the login proxy and the web container of the page:

1. The login proxy passes the profile route,
   `POST /next/api/profile`,
   to the sidecar after its check, with the other routes of `deploy/keeper-proxy/README.md`. It answers
   every unlisted route with 404. The owner enables forwarding of `Plangraph-Login` on reads and writes
   in the running sidecar as a separate deployment step. The checked-in nginx example already has
   the forwarding line. The login proxy also passes the header on. The owner’s existing saves work
   before that step. Use `login_header` on state to verify the header reaches the service before
   saving a profile.
2. The login proxy removes any `Remote-User` of the browser, sets it from the login check and passes it to
   the web container too.
3. The web container chooses by that name and denies everyone else. What a login may see and the folder of a
   reader are two values, so that no login's name can stand for a role. Logins are compared exactly: a plain
   string of a `map` ignores the case of letters, a `~` pattern does not (write a dot of a login as `\.`).
   In nginx:

```nginx
map $http_remote_user $plan_access {
    default     "";         # nobody
    "~^owner$"  "owner";    # owner_login
    "~^guest$"  "reader";   # one line per reader
}
map $http_remote_user $plan_reader {
    default     "";
    "~^guest$"  "guest";    # one line per reader: the login is the folder
}
location ~ ^/(plan|groups|agents|pull-requests|kg-export|project-progress)\.json$ {
    root /srv/plan/site/current;
    add_header Cache-Control "no-store" always;
    if ($plan_access = "")       { return 403; }
    if ($plan_access = "reader") { rewrite ^ /readers/$plan_reader$uri break; }
}
location ~ ^/(settings|resource-history|telemetry|batches)\.json$ {
    root /srv/plan/site/current;
    add_header Cache-Control "no-store" always;
    if ($plan_access != "owner") { return 403; }
}
location ^~ /readers/       { return 404; }
location = /plan-cdn.html   { if ($plan_access != "owner") { return 403; } root /srv/plan; }
```

The [nginx example](../../deploy/nginx/plan-page.conf.example) refuses `/batches.json` for every login. Replace its exact refusal with the owner-only rule above before setting `PLANGRAPH_WEB_BATCHES_OWNER_ONLY=on` on the publisher. Apply both changes together. When disabling batches, switch off batch publication and restore the refusal together.

`/plan`, `/plan/` and the old start page (`PLANGRAPH_WEB_MAIN=old`) hold the whole plan and are denied in
the same way to all but the owner. Live check: as the owner and as a reader, saving the profile on the page
(`POST /next/api/profile`) returns 200; as a reader, `plan.json` holds only the given projects and
`readers/<other>/plan.json` is not found. Check the reader's `project-progress.json` and Now page against
the grant, with a finding outside it visible to the owner. Confirm the owner gets `settings.json`, `resource-history.json`,
`telemetry.json` and a reader gets HTTP 403 for each. With batch publication enabled, check the same for `batches.json`. A login without rights or with a letter
in a different case is refused every data file.

## Reuse

`Session::write`, `repeat` and `prepare` of `requests.rs`; `Chains` of `store.rs`; `check_order`; the send
and repeat rules of `ui/src/data/owner.ts`.

## Tests

- E2, E3 `rust/plangraph-cli/tests/owner_web/profiles.rs` against the stub keeper: a reader, a login without
  rights, forged, doubled and joined `Remote-User`, what each gets and may write, the settings refused.
- E2 `rust/plangraph-cli/tests/owner_web/login_header.rs` sends each write and state read through the
  real socket for each login role and header form. It also saves all five existing owner writes
  without the header.
- E5 tests in `live_page/web_readers.rs`: two projects, one reader; nothing of the other project in any file.
- E1, E3, E4 `ui/tests/profile.spec.ts` and unit tests: name shown, sign-out link with the way back,
  profile saved, colours applied, a reader's order, and a tab that another login takes over.
- E2 `ui/tests/profile.spec.ts` checks that the menu and save buttons follow header forwarding
  without a reload and that an owner answer saves through the sidecar that drops the header.
- E2 `profiles_handover.rs` evaluates the nginx example of the hand-over for each kind of login and file; `doors.rs` holds the
  headers of the sidecar.

## Non-goals

Language of the page, a Settings page, passwords, the web container's configuration.

## Acceptance

The page names the signed-in user; a second user gets only the given projects from the service and in the
published files made for them; a user without rights and a forged header get nothing and cannot write; a
profile is stored by login name. Not met until the hand-over is done: that the web container serves a
reader only their files.

## Dispatch prerequisites

hold: none
