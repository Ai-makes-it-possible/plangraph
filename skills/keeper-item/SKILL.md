---
name: keeper-item
description: Create, extend, reopen or add an incident to a plangraph keeper item. Use when defining a lane, filing a follow-up, recording an incident or recurrence, or changing a keeper item's scope or acceptance criteria.
---

# Keeper item

Read the [item standard](../plangraph-oversight/references/item-standard.md) before writing
to the keeper. For read-only requests, use the existing item and leave it untouched.

Search the whole keeper for the cause, including closed and cancelled items. Extend an open match with the new evidence. Reopen a done match and say why its gate missed the recurrence.
Follow the item standard when the evidence changes the scope or acceptance criteria.

For a new cause, write the spec packet first using the [spec-creation skill](../spec-creation/SKILL.md).
Record what failed, its cause, the evidence and a possible solution. Verify the spec's file and
entry-point references with `pg-ctx nav`. Use `path::Symbol` for existing entry points and
show the relevant file tree in the spec packet. Define the keeper item from that packet
once it contains the item standard's fields.
