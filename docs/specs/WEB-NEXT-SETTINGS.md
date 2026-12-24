# WEB-NEXT-SETTINGS

- plan_source: Keeper item `plangraph:WEB-NEXT-SETTINGS` (owner orders 2026-12-22, D-7464).
- base commit: `cfe252b6b`.
- card SHA-256: `651e350b2d75d76e492d141282ccb1a476477fa7812c457f3bfd82547306413c`.
- tree SHA-256: `8aa5ec7f59c030da4097bda0e0d97a70c409c6bfc8c83832feeca5376a0124e3`.
- evidence_after_deploy: Open Settings on the live page and compare five settings with what the reporting service says.

## Objective

A read-only page Settings shows each setting with its name in words, value, default, source file and line, hosts and projects, and whether the running service uses it (yes, no, unknown with a reason).

## Decision sources

The item text. React and TypeScript below `ui/` (D-7467). New logic in Rust (D-7207).

## State and ownership

`configuration/settings-page.toml` is the one list: every source, every key, its words, and how its running value is read. `rust/plangraph-cli/src/settings_page.rs` owns `settings.json`; it writes nothing else and changes no setting. The only state it reads back is the last published `settings.json`, to keep the time of a service's last answer.

A running value comes only from a report of a running service, never from the file:
- the feeder's last tick row that holds `limits` (`feeder/runtime.rs::decide`, `feeder/runtime/state.rs::append_event`), stale after the time the list names;
- the spawner's published agent list (`pg-spawnd agents-view --publish`), for writer places and the models at work per computer;
- systemd's loaded timer and service properties;
- the publisher's own environment.

Without such a report the row is `unknown` with the reason.

A value is `hidden` when the list says so, when its key is not listed, or when it looks like a secret (`ci_watch/logs.rs::scrub`), a path or a host address.

## Call paths

`live_page/web.rs::data` calls `settings_page::published` once and publishes the result as `settings.json`. `plangraph settings-export --tree DIR --out FILE` runs the same function by hand. `ui/src/pages/SettingsPage.tsx` loads the file when the page is opened.

## Reuse

`feeder::Policy::default` for the feeder's defaults, `ci_watch::logs::scrub` for secrets, `data/load.ts::loadFile` for the file.

## Tests

`settings_page` unit tests: every key of each listed repository file is in the list; every configuration, policy and limits file is listed or excluded with a reason; a fixture service with another value is marked; a silent service is `unknown` with its last answer; a fixture with a secret, a private path and a host address leaks none. `ui/src/model/settings.test.ts` (grouping, search, marks); `ui/tests/settings.spec.ts` (three sizes, 390x844 included).

## Non-goals

Changing a value (WEB-NEXT-SETTINGS-EDIT). Project loop limits wait for SETTINGS-EFFECTIVE-PROJECT-LOOP-LIMITS-READBACK, which is not on the base; no second resolver is built. Theme and text size: `ui/` has no control for them on the base, so none is moved or added.

## Acceptance

The tests above pass. Live: five settings on the three hosts show what the running service reports.

Written by the implementer together with the change; no separate design review ran.
