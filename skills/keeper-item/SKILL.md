---
name: keeper-item
description: Create, extend, reopen or add an incident to a plangraph keeper item. Use when defining a lane, filing a follow-up, recording an incident or recurrence, or changing a keeper item's scope or acceptance criteria.
---

# Keeper item

Read the [item standard](../plangraph-oversight/references/item-standard.md) before writing
to the keeper. For read-only requests, use the existing item and leave it untouched.

Search the whole keeper for the cause, including closed and cancelled items. Extend an open match
with the new evidence. Reopen a done match and say why its gate missed the recurrence.
Follow the item standard when the evidence changes the scope or acceptance criteria.

Start each item with the [batch item fields](../phase-batch-orchestration/SKILL.md#form-the-batch)
under line-start `Why:` (Serves, Chain) and `How:` (Takes in, Gives, Reuses, Replaces, Proof).
Keep those fields as short as possible within the 240 characters per section that
`brief_description` keeps. Put details in the linked spec or the proof field.

For a new cause, judge the work's complexity as the item author and record it in the item's
`Size:` field alongside the estimate and risk tags. Draft the appropriate spec before defining
the item. Verify each existing file and entry point as `path::Symbol` with `pg-ctx nav`.
Mark hard work with `review_tier: high` for high writer effort. Treat everything else as clear
work for medium writer effort.

- Small. When the cause and fix are clear and one writer can act directly, put a compact spec in
  the item. Use a few lines for the cause and evidence in `Why:`, the fix and file references in
  `How:`, and the observable done check in the done criteria. Keeper `define` accepts this
  form without a separate spec packet.
- Complex. When several actors coordinate, the cause is unclear, or design choices remain,
  write the full spec packet first using the [spec-creation skill](../spec-creation/SKILL.md).
  Use the item standard's full field list. Include evidence, a possible solution and the relevant
  file tree in the Markdown spec, card and tree packet. Define the item from the packet and
  complete its design review before handing it to a writer.
