# WEB-NEXT-CONNECTED-APPS

- plan_source. keeper item plangraph:WEB-NEXT-CONNECTED-APPS. Source digest SHA-256 a32f52c2f721c79bfe2f004f05554c4b76a665f5077b07e8dd87f69dc6044bc7 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. e65acb80d36fcfa0f778ac432454a01bd4f9cf7cd5c3745aae101f058d4d13cd
- tree SHA-256. 1b397e738e957e0fe3551d9c816fafdfed49c6a931aa2ec5405fc875b9d85d85
- evidence_after_deploy. `plangraph live-page connected --url <page address> --auth <file> --receipt <file> --build <deployed commit>` exits 0 against the deployed page, with one PASS line per connection.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Every application connected to the new interface is in one list, each with a test that fails when the connection breaks and a live check, and the old page cannot be removed while a connection is red.

## Decision sources

At the base: no `docs/ui/CONNECTED.md` exists. The interface is served at the root of the page address; `/next/api/` is its write path (`deploy/keeper-proxy/nginx.conf`, `rust/plangraph-cli/src/owner_web/serve.rs`), so "the deployed /next/" of the item means the deployed new interface. Tests of most connections already stand: `live_page/web_tests.rs`, `web_data_tests.rs`, `web_check_tests.rs`, `deploy_nginx_tests.rs`, `live_page/tests.rs`, `tests/owner_web/doors.rs` and `saves.rs`, `ui/tests/shell.spec.ts` and `unread.spec.ts`. No browser test covers a sign-in that ends by a redirect, and none opens every page at phone size.

Decided:

1. **The list** `docs/ui/CONNECTED.md` is one table: id, what it connects, what breaks it, tests, live check. A test is written `path/file.rs::function` or `path/file.spec.ts "title"`. The ids are fixed: `login-access`, `login-session-end`, `login-writes`, `publisher-page`, `publisher-libraries`, `publisher-data`, `publisher-alarm`, `web-container`, `keeper-api`, `live-updates`, `agents-hosts`, `knowledge-export`, `links-old-addresses`, `phone`. The same ids stand in one Rust constant; the two sets must be equal. An entry names the existing test where one covers it, else one of the two new browser tests.
2. **The live command** `plangraph live-page connected --url URL --auth FILE [--wait SECS] [--receipt FILE --build SHA]` prints `PASS <id>` or `FAIL <id>: <reason>` per id, exit 0 only when all pass, 1 otherwise, 2 for bad arguments. The auth file holds header lines (`Name: value`, for example the session cookie) and is refused when others can read it. The address is `https`, or `http` on the loopback address. Redirects are never followed; no header value is printed; the headers go only to the origin of `--url`.
3. **Live checks.** access: the page and `plan.json` without the header give 401, 403 or a redirect. session end: `next/api/state` with an invalid cookie gives the same, never data. writes: `POST next/api/undo` with the body `{}`, the page's `Origin`, `Content-Type: application/json` and `Sec-Fetch-Site: same-origin` is answered 400 with `reason` `the request is not in the expected form`. That reply comes only after `owner_web/serve.rs::admit` passed the request, so a stripped header (403 `not allowed`) or a proxy 404 or 405 is red; nothing is written. page: `/` is HTML with the root element, and with `--build` a served script holds that stamp (`ui/vite.config.ts` `__BUILD__`). libraries: every script and style it names is on the page's origin, is answered 200 and is no HTML. data: `plan.json` holds `items`; `groups.json` and `pull-requests.json` are JSON objects; `settings.json` is one or 404. alarm: `generated` of `plan.json` is at most 30 minutes old. container: a file below `assets/` is served and an unknown file name gives 404. keeper: `next/api/state` is 200 with `can_write: true`. live updates: `plan.json` is sent with `no-cache` or `no-store`, and a later read within `--wait` (default 600; the render timer is 5 minutes) has a newer `generated`. agents and hosts: `agents.json` is a JSON object. knowledge: `kg-export.json` is a JSON object (`enabled: false` passes). old addresses: `/plan?x=1` redirects to `/?x=1`. phone: the page has the `width=device-width` viewport line.
4. **The removal gate.** The old page counts as removed when `src/plangraph/web/page_store.js` is gone or `live_page/web.rs` has no `fn old_page(`. Then a test demands `docs/ui/connected-receipt.json` `{checked_at, build, rows}` (no address) with: ids equal to the constant, every `pass` true, a `build` stamp, and `checked_at` at most 48 hours before the committer time of the removal commit, the first one that deleted that file or took `fn old_page(` out, not of the commit that wrote the receipt (no history, no pass). `--receipt` requires `--build`, so the receipt names the deployment it saw. The item that removes the old page commits it; a connection added later needs a new run.
5. **Faults in the Server repository** (a proxy that refuses writes, a web container that mounts one file) stay red in the live command. The writer reports them in the final report and changes nothing outside this repository.
6. **Ended sign-in.** A state read or write answered by a redirect, 401 or 403 marks the session ended: the page says `You are signed out. Sign in again.`, offers no save and keeps the typed words. Today a redirect is only an unknown outcome (`ui/src/data/owner.ts`, `redirect: "error"`).
7. `docs/ui/CONNECTED.md`, `docs/ui/connected-receipt.json` and `ui/tests/**` are Rust test inputs in `ci_select/rust-inputs.txt`, so that renaming a named test runs the list test.

## State and ownership

The command reads only, apart from the receipt file the caller names (atomic write). No service, timer or stored state is added.

## Call paths

- E1. `plangraph live-page connected` (new `live_page/connected.rs`, dispatched in `live_page.rs::run`).
- E2. The list `docs/ui/CONNECTED.md`, read by its test.
- E3. The removal test over the repository tree.
- E4. The page in a browser: ended sign-in and phone size.

## Reuse

`ureq` (already a dependency), `crate::atomic::write`, the owner service's token file check `owner_web/mod.rs::is_private`, made `pub(crate)`, the stubs of `ui/tests/support/`.

## Tests

- X1. E2, changed. cargo target plangraph-cli::live_page::connected::tests::the_list_holds_exactly_the_known_connections. Asserts B1's set of ids.
- X2. E2, changed. cargo target plangraph-cli::live_page::connected::tests::every_entry_names_a_test_that_exists. Asserts B1's named file and function or title, and fails on an entry without one.
- X3. E1, changed. cargo target plangraph-cli::live_page::connected::tests::a_right_deployment_passes_every_row. Asserts B2's exit 0 against a loopback stub.
- X4. E1, changed. cargo target plangraph-cli::live_page::connected::tests::each_break_is_red_on_its_own_row. Asserts B2's one broken connection at a time, among them a frozen `generated` and a proxy that drops `Content-Type`.
- X5. E1, changed. cargo target plangraph-cli::live_page::connected::tests::the_sign_in_is_not_followed_elsewhere_and_not_printed. Asserts B2's redirect, other-origin and output rules.
- X6. E3, changed. cargo target plangraph-cli::live_page::connected::tests::the_old_page_goes_only_with_a_green_receipt. Asserts B3's refusal on a temporary repository without the old page: no receipt, a red row, a missing or extra id, no build, and a receipt checked 3 days before the removal commit, though committed within an hour of its check.

New browser tests in `ui/tests/connected.spec.ts`: "a sign-in that ended with a redirect says so, offers no save and keeps the typed words" and "every page of the menu fits a phone screen with controls of 40 px".

## Non-goals

No change to the Server repository, the edge proxy or a web container; no new view of knowledge data; no re-reading of the data files while the page is open; the old page is not removed here.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | Every connection is listed and names a test that exists. | X1 X2 |
| B2 | E1 | The live command passes a right deployment and names each broken connection. | X3 X4 X5 |
| B3 | E3 | Removing the old page fails the test without a fresh, matching, green receipt. | X6 |
| B4 | E4 | An ended sign-in and a phone screen behave as the titles say. | judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
