# WEB-LOGIN-AND-USER-PROFILES

- plan_source. Keeper item `plangraph:WEB-LOGIN-AND-USER-PROFILES`; batch brief ui-14, part 2.
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 5fabfda0faf7fd4add8cde3ca318c2398dc4c65c2d6b3807a740f99e4a9d33a9
- tree SHA-256. 7f80508ffcdab4d41e6387cb732a70e3c60cf4dcd0b7b09c6b55536aa6e34663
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
  `[readers]`, `login = ["project", …]`. A reader's login differs from the owner's and the test login also
  in another case, has only letters, digits and `._@-`, at most 64, and does not start with a dot: it names
  a folder of the published data. Without the table no login is a reader.
- E3 A profile is a chain of keeper messages of trace `owner-profile` under the key of the login, to
  `owner-log`, as the project order: `name` (shown name, at most 64 characters, empty for the login),
  `colours` (`system`, `light`, `dark`), `order` (projects, for a reader only; the owner's order stays the
  saved order). No second store. The language of the item's text is not built: the page has one language.

## Call paths

- E2 `rights.rs` names who asks. A reader and the owner may `POST /next/api/profile`; a reader may write
  nothing else. Every other login reads nothing and writes nothing, as before.
- E3 `GET state` of a reader: `can_write: false`, no answers, reminders, requests or history, the projects
  given (`reader.projects`), their order by the profile (with the profile's `seq`, without which the page
  takes no order), and their own profile. A profile that names a
  project not given is refused, and a project taken back leaves the order. The service gives a reader no
  content of an item: the owner's answers are not given, and the page words them as "Your answer".
- E1 The state names `sign_out`; the page adds its own address as `rd`, so that the login comes back.
- E4 The colours of the profile are set on the page by switching its `prefers-color-scheme` rules.
- E5 The publisher reads `[readers]` of the file that `PLANGRAPH_WEB_READERS` names (the same
  `owner-web.toml`, or a copy of its table) and writes, in each release, `readers/<login>/plan.json` and
  `readers/<login>/groups.json` with only the fields the page reads and only the reader's projects: no
  fleet, agents, decision texts, pull requests or graph export, and no key of another project in
  `depends_on`. A file that cannot be read or is not valid gives no reader files and an alert.

## Hand-over: the proxy of the published data (Server repository, not done here)

The published files are served by the web container, outside the service. Until this step is in place a
reader must not be let through to the page. The step, in the vhost of the page and its web container:

1. The login proxy removes any `Remote-User` of the browser, sets it from the login check and passes it to
   the web container too.
2. The web container chooses by that name and denies everyone else. In nginx:

```nginx
map $http_remote_user $plan_view {
    default   "";        # nobody
    "owner"   "all";     # owner_login
    "guest"   "guest";   # one line per reader
}
location ~ ^/(plan|groups|agents|pull-requests|kg-export)\.json$ {
    root /srv/plan/site/current;
    add_header Cache-Control "no-store" always;
    if ($plan_view = "")    { return 403; }
    if ($plan_view != "all") { rewrite ^ /readers/$plan_view$uri break; }
}
location ^~ /readers/       { return 404; }
location = /plan-cdn.html   { if ($plan_view != "all") { return 403; } root /srv/plan; }
```

`/plan`, `/plan/` and the old start page (`PLANGRAPH_WEB_MAIN=old`) hold the whole plan and are denied in
the same way to all but `all`. Live check: as a reader, `plan.json` holds only the given projects and
`readers/<other>/plan.json` is not found; as a login without rights every data file is refused.

## Reuse

`Session::write`, `repeat` and `prepare` of `requests.rs`; `Chains` of `store.rs`; `check_order`; the send
and repeat rules of `ui/src/data/owner.ts`.

## Tests

- E2, E3 `rust/plangraph-cli/tests/owner_web/profiles.rs` against the stub keeper: a reader, a login without
  rights, forged, doubled and joined `Remote-User`, what each gets and may write, the settings refused.
- E5 tests in `live_page/web_readers.rs`: two projects, one reader; nothing of the other project in any file.
- E1, E3, E4 `ui/tests/profile.spec.ts` and unit tests: name shown, sign-out link with the way back,
  profile saved, colours applied, a reader's order.

## Non-goals

Language of the page, a Settings page, passwords, the web container's configuration.

## Acceptance

The page names the signed-in user; a second user gets only the given projects from the service and in the
published files made for them; a user without rights and a forged header get nothing and cannot write; a
profile is stored by login name. Not met until the hand-over is done: that the web container serves a
reader only their files.

## Dispatch prerequisites

hold: none
