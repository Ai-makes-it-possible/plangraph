# Batch receipts on Now

## Internal proof projection

The H8 projection reads typed receipts for one writer run under a verified local or daemon-recorded owner. Batch ID, repository and roster come from a verified receipt. Unreadable receipts remain visible as faults. A compact daemon owner row without a readable receipt supplies source evidence only. If more than one run supplies the same batch and the receipts supply no batch-wide order, the result is ambiguous.

A complete landing needs the current write head, merge time, full merge commit and merge run ID. Writer handovers and controller queue receipts share that check. A queue receipt can supply its verified identity while merge proof is pending. Install proof needs an activation at the selected merge commit. Close proof needs an exact commit reference for every recorded goal proof. Receipts for a descendant activation or proof with another reference stay pending until the producer contract can pin the merge. Receipt timestamps remain available for display.

The next cut connects this internal reader to the owner-only release publisher in `live_page/web.rs::release`. That publisher will apply visibility and private-data filters before adding the batch file, verify withdrawal and support the connected audit. This cut exercises the reader through Rust fixtures. The remaining H8 work covers the producer chain, nightly reader, visibility-checked first-break delivery, retirement of session-written reports and live completed and waiting evidence.
