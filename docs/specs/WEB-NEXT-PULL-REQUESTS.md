# WEB-NEXT-PULL-REQUESTS

- plan_source. Batch brief UI-4, item WEB-NEXT-PULL-REQUESTS. SHA-256 of the item key 4613fd68a18703df74768dea4fcbd03726f4f9f946a3e8361015367077d7a5e3
- base commit. 740784ba9cea502deb9cd7a75b372670ff0b0548
- card SHA-256. 22b886d2016e66598606b1ecff08ef78202eec1e7bdd42069ed752faf2593184
- tree SHA-256. 6e620ef42e7748c642ff832a44e1bf4a2db0f7c8ac13fb0087c92884cc886e63
- evidence_after_deploy. Compare the page with the forge's open pull requests once the list is produced.

## Objective

The Pull requests page shows every open pull request with the reason it has not landed.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

## State and ownership

No state is stored. `pull-requests.json` owns the list, the reasons and the times; the page works out no reason.

## Call paths

`ui/src/App.tsx::App` shows `ui/src/pages/PullsPage.tsx::PullsPage`, which draws `ui/src/model/pulls.ts::groupPulls` and `ui/src/model/pulls.ts::reasonText` of `ui/src/data/pulls.ts::readPulls`.

## Reuse

The reader added with the item details, `ui/src/model/jump.ts::jumpTo` for item links, `ui/src/lib/format.ts::duration` for ages.

## Tests

`ui/src/model/pulls.test.ts` and `ui/src/data/pulls.test.ts` (Vitest), `ui/tests/pulls.spec.ts` (Playwright, three sizes).

## Non-goals

Producing `pull-requests.json`; acting on a pull request.

## Acceptance

One row per pull request with number and title link, item links, age and the reason in words with its detail; grouped, those that need a person first; the time of the data is shown and, with `error`, that the list is from `last_good_at`; a missing, broken or empty file gives a sentence.

Written by the implementer together with the change; no separate design review ran.
