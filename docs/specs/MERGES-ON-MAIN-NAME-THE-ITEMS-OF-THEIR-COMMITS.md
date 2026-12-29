# MERGES-ON-MAIN-NAME-THE-ITEMS-OF-THEIR-COMMITS

- plan_source. SHA-256 657a77c4d38260fc4a8c77a56760d751f5b30b59412a43e53fc15c392390b9ff of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 1746d90e1ddad9a16c6504b15e9cb1fbcd98eaaefa9eb4806a09692798358707
- tree SHA-256. 769bf7e968977a69cd12f2e3166c7da3f0fa6f8aca4d696df7e9e631d22879a7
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

Use only the approved peer-repo `allow_plain_merge_landing` setting bound by `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery/plain.rs::bind_plain_merge_projects`. The Keeper host projects the approved setting from its existing repos config. During managed hook installation, pass `--keeper-config PATH` explicitly to `pg-hook --install-managed CHECKOUT`. Match the canonical checkout path to exactly one configured peer repository with `allow_plain_merge_landing` enabled and ref `main`. Write an atomic private binding with project key, canonical Git common dir and branch next to the installed hook. The hook consumes only the binding; it never reads Keeper secrets. Removing a flag and rerunning install removes the binding. Reject mismatched canonical checkouts and unknown binding versions. Require symbolic HEAD on configured main, one readable MERGE_HEAD and a positively identified local plain merge. A forge-created merge bypasses the local hook. Require the local merge invocation to carry the managed plain-merge intent, set by the documented peer command `plangraph plain-merge REF`, which runs a two-parent local Git merge in the opted-in checkout. Leave invocations without that intent, pull request merges and ambiguous merge provenance unchanged. Walk `HEAD..MERGE_HEAD`, interpret canonical `Plan-Item` trailers with the same syntax as Keeper, and filter reverted contributions with the existing revert rules. Preserve existing message text and trailer order, append sorted unique eligible keys, and refuse unreadable history before writing.

## State and ownership

Validate and build the full change before replacing the message. Log only added item IDs. Close reporting classifies names only on constituent commits, no contributing trailer, and own trailer with a different blocking reason. Use the same frozen main history and existing evidence judgment. For the five supplied cases with an own trailer, reproduce the exact published refusal from Keeper evidence at implementation time and add a fixture per observed distinct cause. The brief supplies names for two and aggregate counts only.

## Call paths

- E1. Extend `rust/pg-hook/src/commit_msg.rs::run` before its plain-merge early return and `managed_git_hooks.rs::install` with a peer mode that uses the installed pg-hook binary, preserves custom commit-msg hooks and does not require plangraph’s scripts or arm its pre-commit or pre-push hooks. Add `rust/worker-core/src/writer_hooks.rs::install_peer` to invoke the installed binary with the explicit config and registered checkout. Call it from the Keeper-host setup path in `setup.rs`, leaving `writer_hooks.rs::arm` and the per-writer Cargo build on their existing path. Publish peer hook generations with the existing worktree installer and preserve all custom hook entry points. Wire `plangraph plain-merge` through the CLI dispatcher. Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/report.rs::attach_dispositions` and `python/delivery/plain.rs::PlainLanding::from_commit` for evidence details.

## Reuse

Share `keeper_policy/deploy_snapshot/objects.rs::trailer_values` and the exact standard revert recognition of `keeper_policy/merge_scope.rs` through `pg_worker_core::done_proofs`. Take MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT first; it moves the existing trailer implementation into that module and removes the original copy from objects.rs. Extend the same module with the revert parser and make hook and report use both shared helpers.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/worker-core/src/plain_merge.rs` maps to `docs/rust-hooks.md`.

## Tests

- X1. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_adds_each_live_item_trailer_once. Asserts B1's actual writable scratch merge, preserved existing trailers, omitted part and reverted trailers, and ineligible branch, project and PR controls. Invoke installation against a scratch peer without plangraph files; verify hook install/removal follows the configured opt-in and custom hooks still run.
- X2. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_refuses_unreadable_history. Asserts B1's a named error and unchanged message.
- X3. E1, changed. cargo target plangraph-cli::merge_close::missing_pr_report_explains_plain_merge_trailer_cases. Asserts B1's three classification families. Review r1 X3: rejected for verbatim historical fixtures, BRIEF.md names only two of the five historical items and supplies no merge messages, and `delivery/plain.rs::PlainLanding::from_commit` reads those at runtime from the configured peer Git object store. This clone contains neither peer Git objects nor a historical export. Use five reproducible scratch cases (fixture keys) with exact trailer text: `demo:CORE-T1-LAND-PRES-BRANCH`, `Plan-Item: demo:CORE-T1-LAND-PRES-BRANCH` before the cutoff; `demo:UI-TIME-SCALE-OWNER`, `Plan-Item: demo:UI-TIME-SCALE-OWNER` on a non-main head; `demo:FIXTURE-FLAG-OFF`, `Plan-Item: demo:FIXTURE-FLAG-OFF` with the setting disabled; `demo:FIXTURE-PART-ONLY`, `Plan-Item-Part: demo:FIXTURE-PART-ONLY`; `demo:FIXTURE-REVERTED`, `Plan-Item: demo:FIXTURE-REVERTED` on a reverted merge. These are fixture conditions. During authorized acceptance use the classifier to identify and record the actual five historical keys, messages and observed causes without changing their cutoffs.

## Non-goals

Keep review and live evidence mandatory. Propose `PLAIN-MERGE-HISTORICAL-CUTOFF-UPDATE` for the one overseer-approved move of the historical cutoff after classifying existing rows.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Write the contributing item trailers into eligible local plain merges and classify missing merge evidence. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
