# KEEPER-EVIDENCE-ROUTER-CLI

- plan_source: Supplied Keeper brief for `plangraph:KEEPER-EVIDENCE-ROUTER-CLI` and D-7329.
- base commit: `20cecda0bf7ac62f33625362bef50fc3af294d11`
- card SHA-256: 64fc6e05258cd0129d7a8c7514a6bc89594da6d3c6b51bbc8ed0858def18762a
- tree SHA-256: 6b8e5f2dbb07c50a9f98b04d917a3f80c7776d7a41dcd0c2c700e7ca04c2666f
- evidence_after_deploy: Attach an authorized reference through the router profile and compare the returned verified evidence with the item history.

## Objective

Expose Keeper's router evidence write through the configured Rust keeper CLI profile.

## Decision sources

`site/keeper_as.rs::plan` supplies URL, token file and deadline from the selected profile. The `--router` marker opts in to the router command. Refuse a non-router profile with `router_profile_required` before any request. Keeper continues to check the token principal in the existing route.

## State and ownership

Only `Store.add_evidence_router` verifies and writes evidence. The client emits the existing result or refusal. Credentials remain in profile files and the shared transport.

## Call paths

In `site/mod.rs::keeper_cli`, dispatch the router form to the Rust write path. POST the route's existing `key`, `kind` and `ref` body. Accept a JSON object via `--ref` or build a reference from evidence selectors such as `--commit` and `--decision`.

## Reuse

Use the role-scoped profile resolver and Keeper's bounded transport. Keep the existing server route and verifier.

## Tests

`router_evidence_sends_existing_route_and_reference` captures the shared transport call through the Rust CLI. `router_evidence_refuses_non_router_profile` checks the named refusal and that the transport stays unused.

## Non-goals

Keep claimant evidence on its established epoch-aware command.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test site_keeper router_evidence
```
