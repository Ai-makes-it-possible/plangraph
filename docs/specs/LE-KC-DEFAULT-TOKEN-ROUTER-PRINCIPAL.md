# LE-KC-DEFAULT-TOKEN-ROUTER-PRINCIPAL

plan_source: Keeper digest, D-6022, D-6298 and D-6618. The legacy default principal is incident evidence. The current selection seam is plangraph keeper --as.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 830458b821595d854bba4eb99af72cbce81ea62e9e8b13e09d54cdcad2d7f651

tree SHA-256: b1c0e48f7ab7356a23feffa76c62fb23d0a8417edfb7ac861af56d866d558e21

evidence_after_deploy: Read back whoami in a router and a non-router session, run a scoped non-router canary write, and attach only the requested profile, returned principal and audit actor.

## Objective

Resolve the default Keeper principal from the current session role and show the verified identity in the resume digest.

## Decision sources

`site/keeper_as.rs::plan` already resolves an explicit role profile and validates its configured file. `site/mod.rs:95,199–209` recognizes the explicit selector and records the role label. `site/resume.rs::role_of` provides the canonical role and alias vocabulary. The launcher presently sets `FLEET_SESSION_NAME` at `rust/pg-spawnd/src/session/mod.rs:395`. Keeper already exposes its authenticated identity through the CLI `whoami` verb. See the verb registration in `src/plangraph/keeper/cli.py:76,131`. The digest supplies the legacy-client incident for migration.

## State and ownership

Site config owns the configured file reference and expected principal name and role. Launch exports the canonical role in `FLEET_SESSION_ROLE` and keeps the existing session-name variable. Select an explicit profile first, then the launcher role checked against the recognized name, then the role inferred from an unambiguous name and its aliases. A conflicting or missing role, unknown profile, invalid file or authenticated identity mismatch refuses before a default write. A different session can use a profile it names explicitly and authenticates against. Old profile files remain valid for explicit invocations. Require an expected identity before enabling them as automatic defaults. Pass authentication through the existing file reference. Output exposes only role, principal and a sanitized availability reason.

## Call paths

Add `keeper --as session` through the Rust site front door and make it the documented default invocation for all roles and the replacement for legacy clients. Also dispatch bare migrated verbs through the session selector at their shared CLI front door; native preview/events verbs select the same profile before executing their native paths. Keep explicit service callers scoped to their configured profiles. Use the same resolver for resume-digest, with the requested handoff role as a cross-check and a short, read-only identity read via `keeper_events.rs::Client::get`. An offline digest states identity unavailable. The trusted executor clears credentials inherited from an unrelated profile. Cut over installed aliases and role entry points to the shared Rust front door; retire the legacy routing-default client under the relevant data repository change using deletion or one call line under D-7207.

## Reuse

Use `keeper_as::plan`, site path validation, the existing CLI/read transport, and the fleet role normalizer. Keep Keeper authorization on the server.

## Tests

- `keeper_session_default_uses_non_router_profile_and_refuses_wrong_principal` drives the Rust CLI with a configured router default in ambient state and a non-router session role. The scoped fixture must receive only the selected authenticated invocation. Missing/conflicting roles never send a write.
- `keeper_explicit_profile_remains_deliberate` drives the explicit profile override and rejects a credential resolving to a different principal.
- `keeper_digest_reports_live_identity_or_unavailable` drives native resume against a healthy and unreachable whoami endpoint.

## Non-goals

New privileges, credential rotation and porting existing server verbs are outside scope. New implementation and tests are Rust.

## Acceptance

Run the card checks and live whoami/canary. The recorded actor equals the requested session identity for the ordinary non-router write.

Integrate the role and digest changes with child handoff and the shared CLI registrations from the navigation plan.
