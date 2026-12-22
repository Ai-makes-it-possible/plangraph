# LE-MESSAGE-ROUTE-HOOK-MERGED-BUT-NOT-INSTALLED

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: 7ef091fa00f9e407926358352e34addbe4afc7572a34b66bee51597cacce0680
tree SHA-256: 332f72c25146a76cec0e0ffe73c983fca8c52810c385ac271c00ed28d3095963
evidence_after_deploy: Retain release readbacks for the three specified host roles and one routine-message diversion with no routing wake.

## Objective

Install and verify the SendMessage route hook through host release management for sessions outside the checkout.

## Decision sources

The supplied item names D-6962 and D-6965 and carries the pending live proof from LE-ROUTINE-MESSAGES-WAKE-ROUTER. The release already derives the binary from candidate project settings and deploy manifest at `rust/plangraph-cli/src/host_sync_release/claude_hooks.rs::required`. Its verify path checks executable presence. User settings outside the checkout need the candidate's structured blocking SendMessage registration as well as the referenced executable. The registered destination comes from `deploy/manifest.toml:496`. The old local-bin observation is evidence of the incident.

## State and ownership

The release owns one exact message-route command within user Claude settings. The user's remaining settings and hooks may coexist. Merge the structured matcher entry by command identity, preserving unrelated matchers and sibling commands. Treat an incompatible message-route entry or malformed settings as a visible refusal with no replacement of the user file. Serialize read, merge and atomic replacement with an appropriate settings lock. Capture the settings file alongside the hook binary in the existing rollback journal before publishing. Preserve rollback of both an existing file and a previously absent file. Use existing safe file handling and retain settings permissions. Publish the verified executable before activating the entry. Repeated install converges on the same one entry.

## Call paths

Extend `rust/plangraph-cli/src/host_sync_release/claude_hooks.rs::install` and `verify` for the active candidate registration and user settings. The rollout and manual refresh already pass an artifact rollback callback at `rust/plangraph-cli/src/host_sync_release/rollout.rs:96` and `rust/plangraph-cli/src/host_sync_release/refresh_main.rs:132`. Include the settings destination in that callback and make direct release installation at `rust/plangraph-cli/src/host_sync_release.rs:116` verify publication and restore or leave a retryable coherent pair on failure. `rust/plangraph-cli/src/host_sync_release/readback.rs:65` consumes verification for the existing release scopes. Report the missing registration and missing executable as distinct failures. Older candidate revisions without message-route retain the current behavior. Use the same release operation on each host and confirm the settings are effective in a session outside the checkout.

## Reuse

Use pinned project settings plus manifest extraction, the existing binary build and receipt path, and the rollout snapshot callback. `rust/plangraph-cli/src/atomic.rs::write_keeping_permissions` is callable from the release crate. Keep the hook executable and inbox behavior in `rust/pg-hook/src/message_route.rs`.

## Tests

- E1, changed file `rust/plangraph-cli/tests/host_sync_rollout/hooks.rs`, new test `release_installs_message_route_once_and_reports_drift`. Through direct install and release readback, merge a real-shaped candidate hook into fixture user settings twice. Assert exactly one blocking entry, unrelated settings and commands preserved, and refusal for malformed settings. Remove just the entry, restore it, then remove just the executable. Check a distinct failing readback for each and a pass when both are present. Base only installs and checks the executable.
- E2, changed file `rust/plangraph-cli/tests/host_sync_rollout/hooks.rs`, new test `rollout_restores_message_route_user_settings`. In both prior-settings cases, have the injected post-install health check parse the live user file and attest that exactly one blocking candidate SendMessage entry and the candidate executable are visible before returning its intended failure. Record the observation outside the rollback journal. Assert the observation and the intended failure were both reached, then assert restoration of the prior bytes or absence and of the previous executable. The existing executable-only rollback fixture at `rust/plangraph-cli/tests/host_sync_rollout/hooks.rs:223` cannot satisfy the settings observation on base.

## Non-goals

Changing the project settings, the fleet data profile or routing wake policy. The fleet profile registration and live plan-order/plan-roadmap tests belong to `docs/specs/LE-SENDMESSAGE-HOOKS-REGISTERED-ON-FLEET-HOSTS.md`.

## Acceptance

Run E1 and E2. Record successful `host-sync --check-release` on the coding host, the secondary fleet host and the workstation with the installed settings and executable checked. Attach one in-session routine inbox row and corroborating wake evidence to the predecessor's live record.

**Question Q1. How should a fleet session with both layers configured obtain exactly one effective hook?** Default: verify Claude's effective registration on a canary before both changes activate together. Option: coordinate profile activation per host after the operator confirms settings precedence for the active launch profile.
