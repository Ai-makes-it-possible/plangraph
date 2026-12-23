# What a question must carry

The owner answers a question from the page alone. The Keeper therefore refuses a new item of
kind `question` or `operator_task` that lacks a part. The daemon that `plangraph keeper-policy
serve-merge-refresh` starts applies the rule to `create_items` and to the create and edit
operations of a batch. A question that carries all parts is stored as it was written.

## The parts

| Part | Where it stands | What is accepted |
|---|---|---|
| Options | `choices.options` | 2 to 4 options, each with a `consequence` |
| Default | `choices.default` | one of the option ids; or empty (`null` or `none`) together with a line `No default: <whole sentence on what happens without an answer>` |
| Blocks | `choices.blocks` | what waits for the answer, or `nothing` followed by the reason |
| Reference | `Ref:` lines or `choices.refs` | at least one item, decision, document or pull request that opens at that moment |
| Live state | a `Live:` line | `Live: no`, or `Live: read <RFC 3339 time> <source>` with a reading at most 24 hours old |

The `No default:`, `Ref:` and `Live:` lines stand in the block of the description that starts
with the line `Decision parts:` and ends at the first blank line. A second heading or a doubled
line counts as missing. The owner page reads the same block.

The Keeper cannot tell from the text whether a question is about a host, a service or a deployed
setting. The writer says so: `Live: no` states that it is not.

## References

| Form | Opens when |
|---|---|
| `item:project:ID`, `item:ID`, `project:ID` | the item exists (old names count; an item does not count for itself) |
| `decision:D-12`, `D-12` | the decisions log holds the row |
| `doc:path`, `doc:repository:path` | the file is on the default branch of the repository |
| `pr:12`, `#12`, `pr:repository#12` | the repository's remote has the pull request head |

A refusal names every missing part and shows one complete example.

## Old questions

An item that exists stays as it is. It must meet the rule when an edit changes the text of its
title, its description or its choices. Changes of state, priority or links do not ask for it.

## Report of old questions

`plangraph keeper-policy question-report` lists the open questions and operator tasks that lack a
part, oldest first, with their owner and the names of the missing parts. It needs `PG_URL` and
`PG_TOKEN_FILE`. It checks item references against the plan; it takes decisions, documents and
pull requests as written, and it does not judge the age of a live reading that was fresh when the
question was filed.

## Not covered

`ask_question` stores a question on an existing card and creates no item. Its only caller is the
worker, whose question carries a text, a default and a deadline, so the rule does not apply to it.
`set_kind` turns a lane into a question or operator task without this check.
