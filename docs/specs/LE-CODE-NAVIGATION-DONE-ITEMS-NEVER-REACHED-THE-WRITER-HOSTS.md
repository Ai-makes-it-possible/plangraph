# LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS

plan_source: Accepted pipeline plan v1.1, U4 (§3 and §12 A14). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: 2d1fbef871b62fcebab25f791ebefcc47ad2682ec4a5605ded0ca467315a0d9a

tree SHA-256: db44e294b27e03e45549042fa99e294b5fc27ff949ad492f606138c8c1b31d66

evidence_after_deploy: Read back the synthetic navigation and recall canary from each installed capability row. Attach command presence, index identity, results and refusal classes without environment values.

## Objective

Provide read-only pg-ctx navigation and scoped og-memory recall in each eligible tool harness, with explicit availability in every launch brief.

## Decision sources

- Accepted plan §2 D-j, §3 U4 and §12 A14, MAP2 U4, R4, R8 and plan review r2 B22 distinguish availability, configured-empty recall, and workspace isolation. `rust/pg-spawnd/src/memory_legs.rs::applies` excludes reviews and Claude from the particular injected brief. Preserve that boundary while advertising actually usable commands. A harness with tool access is discovered from the resolved leg and actual launch confinement, rather than its provider's model label.
- `rust/pg-ctx/src/nav/mod.rs::navigate` reads a commit-keyed index produced by existing `pg-ctx nav-build`. Resolve the full commit from the prepared checkout, select its schema-compatible read-only index, and bind the exposed command to that commit, index, repo and relative query. Index absent, mismatched, or inaccessible is `nav unavailable` in the rendered brief. Reuse an existing binary in the host tool installation; avoid a child-side index build.
- The memory source is the scoped writer graph selected by the existing OgMemory transport. Scoped project success, a configured empty scope and transport/configuration outage have distinct result classes. The launcher obtains project from admitted item/repository identity. Child-provided ambient project, index and scope overrides cannot widen access. Repository review is eligible only for approved local navigation, and web research stays without graph, bus or Keeper credentials.

## State and ownership

The launch adapter owns a read-only capability descriptor keyed by run and launch attempt, naming command availability and reason. A prepared review seat owns its checkout and index view until the existing finish or cleanup hook. A writer recall is read through the configured scoped transport and returns existing OgMemory JSON, including generation/receipt and empty/outage status. Dry runs emit the descriptor without allocating a seat or copying an index. Failed setup marks the capability unavailable, and a crash leaves only the launcher's existing disposable directory. Recompute on fallback, host change and resume; no persistent role-wide credential grant.

## Call paths

Call the same capability preparer from `rust/pg-spawnd/src/runs.rs::start_prepared` after the seat scope is known and from `native_writer_host.rs::prepare_turn` before the launched writer consumes its brief. Validate every selected harness on the owner host. Codex and tool-capable native writer shells get the two command lines where configured. Claude may use its documented MCP read path and gets the same CLI command when allowed by its actual role sandbox. OpenCode and agy repository reviews get only the constrained read-only navigation command when an exact seat index is mounted. Other installed harnesses use the same local tool probe, and unavailable or vendor-managed tools get an explicit brief line. Preserve closed OpenCode config layers and allow only the validated plain navigation command in the existing repository-review permission list. Port `apply_review_permissions` to a `plangraph` Rust command, leaving one Python command call with `Python-Edit: D-7250 Rust command cutover`. Keep the existing review command denials. Isolated review and web profiles continue to scrub shared-service access. If A14 has landed, consume its explicit navigation allowlist only for a server the descriptor names; this command requires no MCP server. Relevant launch inventory E03/E08 for Python config and E10/E11/E13/E16/E18 for native setup and retries. No vote or approval policy is changed.

## Reuse

Cherry-pick the public writer graph/privacy and native writer canary slices `583d55b6b` then `46e16fc1d`. Resolve the missing transport-config context by folding the endpoint selection into main's existing `rust/og-memory/src/adapters.rs` and the scoped transport loader. The extra predecessor `63d492541` is a scan/refusal change and is outside this slice. Apply the tests from both U4 slices and rebase their seams to the main-base modules. Reuse `og-memory recall`, `rust/og-memory/src/http_recall.rs::read_snapshot`, native `memory_legs::inject`, the existing disposable checkout hook and the `pg-ctx` pinned index. A14 owns global MCP suppression; U4 can ship on main with the local CLI adapter and the existing isolation.

## Tests

- `indexed_review_seat_navigates_only_the_pinned_commit` drives the supervisor's real prepared review launch with a fake harness and commit-keyed index. Exercise primary, split and fallback; assert a symbol unique to the pinned head, denied alternate checkout/index, existing shell denials and a brief with navigation absent for an unindexed seat.
- `writer_recall_distinguishes_empty_scoped_and_outage` drives native writer preparation and normal launcher through their real tool adapter: configured empty returns an empty result, present scope returns only the expected fact, and HTTP/config outage is explicit. Repeat after resume and verify no stale capability receipt.
- `harness_read_tools_matrix_keeps_credentials_out_of_review_and_web` enumerates supported installed harness rows through production profile rendering and a fake executable. Probe command access or inspect the absent-tool brief on every row. Assert sentinel graph, bus and Keeper credentials and unrelated checkout contents are unavailable in review and web children. Cover configuration override and symlink escape refusal.

## Non-goals

Navigation availability precedes the S4 effect trial. Retain the current approved publisher, review authorization and web isolation boundaries.

## Acceptance

Run the focused targets in the card, plus the native regressions with `cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd memory_legs`. Attach the canary matrix for the installed tools.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD
