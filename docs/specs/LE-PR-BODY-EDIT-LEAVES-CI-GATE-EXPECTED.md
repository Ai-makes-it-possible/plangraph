# Keep PR edits from resetting the required CI check

Plan source is `plangraph:LE-PR-BODY-EDIT-LEAVES-CI-GATE-EXPECTED` at base `52da81297`.

Remove `edited` from `.github/workflows/tests.yml::on.pull_request.types`. GitHub groups body, title, and base changes under that event. Opens, synchronizations, reopens, and labels retain their existing behavior.

Add a Rust rule in `ci_workflow_rules` that rejects any trigger which permits body or title edits to start the current workflow. Obtain the per-head Gate-Edit grant and verify `added_to_merge_queue` on a test PR after editing its body on a green, unchanged head.
