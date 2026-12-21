# LE-UI-JOB-DOWNLOADS-CHROMIUM-INSIDE-THE-STEP-TIMEOUT

- plan_source. Keeper item `plangraph:LE-UI-JOB-DOWNLOADS-CHROMIUM-INSIDE-THE-STEP-TIMEOUT`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `a4816807affd20c455522ddd22e2841d086abb161b3d57bc649b109eae26bd70`.
- tree SHA-256. `d3c771de97005146a45ce212521639221538c44aea024e54ef76f31936913b03`.
- evidence_after_deploy. Record warm and cold browser jobs at the same Playwright pin, showing whether provisioning ran and the browser test results.

## Objective

Use version-matched cached Chromium on a warm browser job and confine every download and retry to dedicated provisioning.

## Decision sources

- The keeper digest reports 29 browser-install timeouts in 300 runs. At the base the 285-second step installs Python dependencies. Chromium already has its own 465-second bounded retry step and cache restore and save, but the installer has no hit condition (.github/workflows/tests.yml:630–644, :710–736).
- Keep the lockfile hash as the version-inclusive key and add runner architecture to both restore and save keys. The lockfile pins Playwright (requirements-ci.txt:274). Use the exact Actions cache-hit output, without partial restore keys. Start a fresh key namespace for this behavior. Add no Python or shell logic.

## State and ownership

The cache action owns the exact-hit result. Run the existing bounded installer only on a miss and save only after it succeeds, before tests. Installer exhaustion skips save and tests. A broken exact-key cache fails the actual headless launch visibly. A later repair uses a fresh cache namespace.

## Call paths

Wire restore, conditional install and save in the browser job. Run the existing pytest command after the cache hit or successful provisioning. Preserve independent system dependency handling and screenshot upload.

## Reuse

Use the bounded-step action, current retry budget and rust/plangraph-cli/tests/ci_workflow_rules.rs::workflow.

## Tests

- `browser_chromium_cache_hit_skips_installer` drives the browser workflow contract with exact hit and cold cache cases, and checks the provisioning condition and identical restore and save keys.
- `browser_chromium_provisioning_is_independent_of_tests` checks ordering, finite retries, successful provisioning before saving and no install command in the pip or pytest steps.

## Non-goals

Runner image changes, changing the Playwright pin and migration of the existing browser tests are outside scope.

## Acceptance

Run the card's workflow tests. Obtain warm and cold job evidence on the same platform and lockfile. Obtain the scoped workflow Gate-Edit before landing.
