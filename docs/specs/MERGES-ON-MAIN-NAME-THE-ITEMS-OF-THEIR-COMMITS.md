# MERGES-ON-MAIN-NAME-THE-ITEMS-OF-THEIR-COMMITS

- plan_source. SHA-256 657a77c4d38260fc4a8c77a56760d751f5b30b59412a43e53fc15c392390b9ff of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. ccd21fb24f7c0b46a9aba2bbe9518b2ee5bad7d7153d175789101c10d53b14db
- tree SHA-256. 5bcce9f6c6c845bce16b7207670c5f9ed3c3b309b7604ec262a5abfd98b2caae
- evidence_after_deploy. Observe the next three plain main merges in a flagged project and compare generated trailers with their contributing commits. Verify zero new merged_pr_missing for post-rollout eligible merges.

## Dispatch prerequisites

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

Use only the approved peer-repo `allow_plain_merge_landing` setting bound by `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery/plain.rs::bind_plain_merge_projects`. The managed installer projects the flag for its exact managed repository. Require symbolic HEAD on configured main, one readable MERGE_HEAD and a positively identified local plain merge. A forge-created merge bypasses the local hook. A local PR-assisted or ambiguous merge leaves trailers alone. Walk `HEAD..MERGE_HEAD`, interpret canonical `Plan-Item` trailers with the same syntax as Keeper, and filter reverted contributions with the existing revert rules. Preserve existing message text and trailer order, append sorted unique eligible keys, and refuse unreadable history before writing.

## State and ownership

Validate and build the full change before replacing the message. Log only added item IDs. Close reporting classifies names only on constituent commits, no contributing trailer, and own trailer with a different blocking reason. Use the same frozen main history and existing evidence judgment. For the five supplied cases with an own trailer, reproduce the exact published refusal from Keeper evidence at implementation time and add a fixture per observed distinct cause. The brief supplies names for two and aggregate counts only.

## Call paths

- E1. Extend `rust/pg-hook/src/commit_msg.rs::run` before its plain-merge early return and `managed_git_hooks.rs::install` for repository binding. Use `rust/plangraph-cli/src/keeper_policy/refresh_preview/report.rs::attach_dispositions` and `python/delivery/plain.rs::PlainLanding::from_commit` for evidence details.

## Reuse

Use existing Keeper delivery history and `src/plangraph/keeper/evidence_git.py` revert semantics. Move the shared Rust detection into `rust/worker-core` if required so that the hook and reporting agree.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/worker-core/src/plain_merge.rs` maps to `docs/rust-hooks.md`.

## Tests

- X1. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_adds_each_live_item_trailer_once. Asserts B1's actual writable scratch merge, preserved existing trailers, omitted part and reverted trailers, and ineligible branch, project and PR controls.
- X2. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_refuses_unreadable_history. Asserts B1's a named error and unchanged message.
- X3. E1, changed. cargo target plangraph-cli::merge_close::missing_pr_report_explains_plain_merge_trailer_cases. Asserts B1's three classification families and regression fixtures for the five own-trailer cases.

## Non-goals

Keep review and live evidence mandatory. Propose `PLAIN-MERGE-HISTORICAL-CUTOFF-UPDATE` for the one overseer-approved move of the historical cutoff after classifying existing rows.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Write the contributing item trailers into eligible local plain merges and classify missing merge evidence. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
