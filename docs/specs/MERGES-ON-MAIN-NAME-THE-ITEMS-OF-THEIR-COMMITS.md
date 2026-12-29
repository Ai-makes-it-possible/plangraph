# MERGES-ON-MAIN-NAME-THE-ITEMS-OF-THEIR-COMMITS

- Dispatch blocked until `plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT` lands `pg_worker_core::done_proofs::trailer_values`.
- plan_source. SHA-256 657a77c4d38260fc4a8c77a56760d751f5b30b59412a43e53fc15c392390b9ff of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. ae34e7a1900b55927d4fbbbfe108d6fe0bfe1e98c30278d2b2a9612192a56ede
- tree SHA-256. e705bfe1b035a0b5d1cca9cdab350a2293800cf40c041ffcb804d276ec7de88a
- evidence_after_deploy. Observe the next three plain main merges in a flagged project and compare generated trailers with their contributing commits. Verify zero new merged_pr_missing for post-rollout eligible merges.

## Dispatch prerequisites

- Item plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT
- Held at dispatch false

## Objective

Write the contributing item trailers into eligible local plain merges and classify missing merge evidence.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. A managed hook adds eligible item trailers. Keeper uses the existing delivery proof policy.

Takes in. Local merge state, repository opt-in and contributing trailers.

Gives. Merge trailers and classified close refusals.

Replaces. Adding merge trailers by hand.

## Decision sources

Source summary. December 26 overseer order. Most merged_pr_missing examples had an item trailer below the merge only. D-7324 preserves strict plain merge evidence.

Use only the approved peer-repo `allow_plain_merge_landing` setting bound by `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery/plain.rs::bind_plain_merge_projects`. The Keeper release operator runs `plangraph keeper-policy install-plain-merge-hooks --config PATH` explicitly on the Keeper host as the account that owns the configured peer checkouts. `PATH` is the same config supplied to `serve-merge-refresh --config`, as read by `keeper_policy/refresh_preview/daemon.rs::serve`. Read `repos.<project>.path`, `ref` (default `main`) and `allow_plain_merge_landing`, using the same flag semantics as `bind_plain_merge_projects`. The command scans object-valued peer entries with main as their default branch, canonicalizes paths and refuses duplicate checkout bindings. `writer_hooks.rs::install_peer` invokes the installed `commit-msg --install-managed CHECKOUT` in peer mode, passing only the validated project, main ref and canonical Git common directory as the binding. On an unflagged peer remove only a matching binding owned by this installer. The command prints its per-project dispositions. Write an atomic private binding with project key, canonical Git common dir and branch next to the installed hook. The hook consumes only the binding. Reject mismatched canonical checkouts and unknown binding versions. Require symbolic HEAD on configured main, one readable MERGE_HEAD and a positively identified local plain merge. A forge-created merge bypasses the local hook. Require the local merge invocation to carry the managed plain-merge intent, set by the documented peer command `plangraph plain-merge REF`, which runs a two-parent local Git merge in the opted-in checkout. Leave invocations without that intent, pull request merges and ambiguous merge provenance unchanged. Walk `HEAD..MERGE_HEAD`, interpret canonical `Plan-Item` trailers with the same syntax as Keeper, and filter reverted contributions with the existing revert rules. Preserve existing message text and trailer order, append sorted unique eligible keys, and refuse unreadable history before writing.

## State and ownership

Validate and build the full change before replacing the message. Log only added item IDs. Close reporting classifies names only on constituent commits, no contributing trailer, and own trailer with a different blocking reason. Use the same frozen main history and existing evidence judgment. Use the five scratch cases in X3 during implementation. Capture the actual five historical keys and causes during authorized acceptance.

## Call paths

- E1. Extend `rust/pg-hook/src/commit_msg.rs::run` before its plain-merge early return and `managed_git_hooks.rs::install` with a peer mode that uses the installed `commit-msg` binary and preserves custom hooks. Dispatch `install-plain-merge-hooks` from `rust/plangraph-cli/src/keeper_policy.rs::run` and implement config reading and iteration in `keeper_policy/plain_merge_hooks.rs`. Invoke `rust/worker-core/src/writer_hooks.rs::install_peer` for the checked-out peers. Use the existing worktree installer for publication. Keep `writer_hooks.rs::arm` as the per-writer entry point. Wire `plangraph plain-merge` through the CLI dispatcher. Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/report.rs::attach_dispositions` and `python/delivery/plain.rs::PlainLanding::from_commit` for evidence details.

## Reuse

Share `keeper_policy/deploy_snapshot/objects.rs::trailer_values` and the exact standard revert recognition of `keeper_policy/merge_scope.rs` through `pg_worker_core::done_proofs`. Take MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT first; it moves the existing trailer implementation into that module and removes the original copy from objects.rs. Extend the same module with the revert parser and make hook and report use both shared helpers.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/worker-core/src/plain_merge.rs` maps to `docs/rust-hooks.md`. `rust/plangraph-cli/src/keeper_policy/plain_merge_hooks.rs` maps to `docs/rust-hooks.md`.

## Tests

- X1. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_adds_each_live_item_trailer_once. Asserts B1's actual writable scratch merge, preserved existing trailers, omitted part and reverted trailers, and ineligible branch, project and PR controls. Invoke the Keeper policy installer against a scratch config with a peer checkout that has no plangraph files. Verify flagged installation, flag removal, duplicate canonical checkout refusal and custom hook chaining.
- X2. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_refuses_unreadable_history. Asserts B1's a named error and unchanged message.
- X3. E1, changed. cargo target plangraph-cli::merge_close::missing_pr_report_explains_plain_merge_trailer_cases. Asserts B1's three classification families. Review r1 X3: rejected for verbatim historical fixtures, BRIEF.md names only two of the five historical items and supplies no merge messages, and `delivery/plain.rs::PlainLanding::from_commit` reads those at runtime from the configured peer Git object store. This clone contains neither peer Git objects nor a historical export. Use five reproducible scratch cases (fixture keys) with exact trailer text: `demo:CORE-T1-LAND-PRES-BRANCH` with `Plan-Item: demo:CORE-T1-LAND-PRES-BRANCH` on a merge whose configured cutoff object is unreachable; `demo:UI-TIME-SCALE-OWNER` with `Plan-Item: demo:UI-TIME-SCALE-OWNER` on a merge reachable only from a non-main head; `demo:FIXTURE-FLAG-OFF`, `Plan-Item: demo:FIXTURE-FLAG-OFF` with the setting disabled; `demo:FIXTURE-PART-ONLY`, `Plan-Item-Part: demo:FIXTURE-PART-ONLY`; `demo:FIXTURE-REVERTED`, `Plan-Item: demo:FIXTURE-REVERTED` on a reverted merge. These are fixture conditions. During authorized acceptance use the classifier to identify and record the actual five historical keys, messages and observed causes without changing their cutoffs.

## Non-goals

Keep review and live evidence mandatory. Propose `PLAIN-MERGE-HISTORICAL-CUTOFF-UPDATE` for the one overseer-approved move of the historical cutoff after classifying existing rows.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Write the contributing item trailers into eligible local plain merges and classify missing merge evidence. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
