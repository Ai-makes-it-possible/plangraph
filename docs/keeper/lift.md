# Lift the owner's mark by an answer

The owner frees items by choosing an option of a question on his page. Spec:
[LIFT-GATE-VERB-CORE](../specs/LIFT-GATE-VERB-CORE.md). Code:
`rust/plangraph-cli/src/keeper_policy/refresh_preview/python/lift.rs`.
The verbs exist only when the Keeper configuration names the owner's login:

```json
{"lift": {"owner_login": "LOGIN"}}
```

| Verb | Who | Effect |
| --- | --- | --- |
| `lift-list` `{key, option, keys}` | router | Writes the list of the question `key`: the option that lifts and 1 to 200 distinct existing items, in order. No keys and no option removes it. |
| `lift_list` `?key=` (GET) | any reader with access to every key | `{lists: [{key, option, sha256, items: [{key, title}]}]}`; old names are followed. One key outside the caller's limit refuses the whole read with `key_not_readable`, which names nothing. |
| `lift-answer` `{message}` | as `post_message` | Posts an answer that carries `lift_sha256`, only while the list with that hash is in effect, in one transaction; otherwise `list_changed`. The message holds `from, to, trace_id, key, body, msg_id`. |
| `lift` `{answer, keys}` | router | Takes the mark off the listed items of the stored owner answer number `answer`; `keys` narrows it to some of them. |

## The list and the answer

A list is a row of `messages` with trace `lift-list` to the recipient `bus-ack`, which no
posted message may name; its number is the revision, and the newest row of a question is its
list. Its hash is SHA-256 of revision, option and keys joined by U+001F, so a list written
again has another hash. The owner service stores the hash the page showed as `lift_sha256`,
with `lift-answer`: a Keeper that has no such verb stores nothing, and the page is answered
like a changed question. The page does not mark a saved choice of the lifting option again;
the owner selects it over the list on the page.

## The lift

`lift` runs in one transaction and refuses, changing nothing, with the first cause that holds:

| Code | Cause |
| --- | --- |
| `not_owner` | The row is no answer posted by `owner-web` under the configured login. |
| `replaced` | It is not the answer in effect for its question, or that one cannot be read. |
| `withdrawn` | The question is cancelled or moved, or its list was removed. |
| `no_list` | The question never had a list. |
| `question_changed` | The question is not the one that was listed and answered. |
| `list_changed` | The answer was not given to the list as it is now. |
| `other_option` | The chosen options are not exactly the lifting one. |
| `has_text` | The answer holds free text, which is never read. |
| `not_in_list` | A named key is not in the list. |
| `unknown_key` | A listed key names no item. |

Each open item that has the mark gets `operator=false` and one `kind_set` event
`{kind, was, wait, operator: false, answer_seq}`. The reply names `lifted`, `unchanged`
(nothing to take) and `closed` (done or cancelled). The first lift of an answer records which
listed items were open and marked, in a `messages` row with trace `lift-done`; this answer
never takes another mark, so a second run writes no event and leaves a mark set later. An
answer such as "some" is another option and lifts nothing: write the remaining list as a new
question for the owner to confirm.
The lift tests build the real store over SQLite; the decision-sync tests use the same one.

## Release order

Update every computer that runs `plangraph owner` first, then the owner service, then the
page, then the Keeper with the verbs: an older program cannot read an answer with
`lift_sha256`. Against a Keeper without the verbs the service shows no list and refuses a save
that carries the hash of a shown one with 409.
