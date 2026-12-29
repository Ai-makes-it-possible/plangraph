# MERGES-ON-MAIN-NAME-THE-ITEMS-OF-THEIR-COMMITS

- Dispatch blocked until `plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT` lands `pg_worker_core::done_proofs::trailer_values`.
- plan_source. SHA-256 657a77c4d38260fc4a8c77a56760d751f5b30b59412a43e53fc15c392390b9ff of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. af2973782ae0b54a694f9ae98ef167bb3f57b592cd199e6e70d9835df6a95130
- tree SHA-256. f4642a50ba3393e0c5729d6869fa0e91fa1f9d45459460fec84651d8121ae4eb
- evidence_after_deploy. Observe three eligible plain main merges and compare generated trailers with their live contributing commits.

## Dispatch prerequisites

- Item plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT
- Held at dispatch false

## Objective

Write contributing item trailers into explicitly requested plain merges on opted-in peer main branches.

## Decision sources

Source summary. December 26 overseer order. Most merged_pr_missing examples had an item trailer below the merge only. D-7324 preserves strict plain merge evidence.

Use the same peer settings as delivery/plain.rs::bind_plain_merge_projects. The prerequisite moves the existing objects.rs trailer parser to worker-core's done_proofs module. Share the standard revert recognition in keeper_policy/merge_scope.rs with the hook.

## State and ownership

The Keeper release operator runs keeper-policy install-plain-merge-hooks with the existing merge-refresh config. Read object-valued repos entries, canonicalize each opted-in main checkout and refuse duplicate canonical Git common directories before installing. Persist a private versioned binding for project, common directory and branch. An opt-out removes only its own matching binding. Preserve existing custom hooks through managed_git_hooks.rs::install. The hook requires that binding, symbolic HEAD on main, one readable MERGE_HEAD, and explicit intent from plangraph plain-merge REF. The command invokes a local two-parent merge with --no-ff. Forge merges and ordinary Git invocations do not carry that intent.

Walk HEAD..MERGE_HEAD, parse canonical Plan-Item values, and discard contributions paired with standard reverts. Preserve existing text and trailer order, append sorted unique eligible keys and fail before replacing the message if the history is unreadable.

## Call paths

- E1. keeper_policy.rs::run dispatches the installer via keeper_policy/plain_merge_hooks.rs and worker-core writer_hooks.rs::install_peer. The CLI dispatches plain-merge through main.rs, then Git invokes commit_msg.rs::run before its plain merge early return. The shared plain_merge.rs owns binding and history rules.

## Reuse

Share trailer parsing from done_proofs and extract the existing revert recognition there for its existing consumer and the hook. Map plain_merge.rs and plain_merge_hooks.rs to docs/rust-hooks.md.

## Tests

- X1. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_adds_each_live_item_trailer_once. Asserts B1's result. Run the real commit-msg binary with a fixture binding and real scratch Git history. Cover existing, duplicate, part-only and reverted trailers, ordinary merge and non-main.
- X2. E1, changed. cargo target pg-hook::commit_message::plain_main_merge_refuses_unreadable_history. Asserts B1's result. Assert a named refusal and unchanged message.
- X3. E1, changed. cargo target plangraph-cli::writer_hooks::plain_merge_installer_and_command_honor_the_peer_binding. Asserts B1's result. Invoke CARGO_BIN_EXE_plangraph using the existing writer hooks fixture. Supply a fixture commit-msg executable at the installed-tool seam to capture the validated install args and the plain-merge intent handed to Git. Exercise flag removal, canonical duplicates and the configured custom-hook chain. Keep the real managed installer chaining control in the pg-hook test suite. X1 and X2 separately exercise the real hook under the same binding and intent. The authorized installed-pair acceptance exercises both binaries together.

## Non-goals

Keeper refusal classification and historical cutoff changes are separate items. Existing Keeper review and live-evidence policy applies.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An explicit plain merge in an opted-in checkout names the eligible contributing items once. | X1 X2 X3 |
