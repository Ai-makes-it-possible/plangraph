# Batch receipts on Now

## Internal proof projection

The H8 projection checks ownership for runs with a batch receipt path. The capped owner snapshot can supply remote ownership, and unavailability is reported when batch evidence needs that source. Batch ID and repository come from a verified receipt. Every accepted receipt must match the writer run and the full ordered roster with item revisions. Unreadable receipts remain faults. Multiple runs without a verified batch-wide order produce ambiguity and retain the combined verified item keys.

A complete landing needs the current write head, merge time, full merge commit and merge run ID. The controller queue takes precedence for the current handoff. The reader compares write and landing evidence before and after reading dependent receipts. It retries once on change and keeps completion pending if the evidence moves again.

An install needs a verified activation and acceptance digest, passing answers for the required goals and a revision that equals or descends from the selected merge in the trusted repository. The caller supplies the goal set from acceptance evidence for the admitted roster and activation. Unavailable acceptance or ancestry keeps proof pending. Close proof needs an exact commit reference for every recorded goal proof. Recorded evidence retains its receipt timestamp.

The next cut connects this internal reader to the owner-only release publisher in `live_page/web.rs::release`. That publisher will apply visibility and private-data filters before adding the batch file, verify withdrawal and support the connected audit. This cut exercises the reader through Rust fixtures. The remaining H8 work covers the producer chain, nightly reader, visibility-checked first-break delivery, retirement of session-written reports and live completed and waiting evidence.
