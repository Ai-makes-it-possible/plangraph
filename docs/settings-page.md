# The page Settings

The page `#/settings` shows which settings are in force. It changes nothing.

## settings.json

Each publication writes `settings.json` beside the page. By hand:

```
plangraph settings-export --tree DIR --out FILE [--agents FILE]
```

`DIR` is a checkout, `FILE` the document; `--agents` takes the output of `pg-spawnd agents-view --publish`.

## Private words

Every text of the document passes the mask of `agents.json`: the computer's private word list
(`PLANGRAPH_SCRUB_WORDS`, else `scrub-words.txt` in the plangraph configuration folder) and the secret
redactor. Where the list cannot be read, no `settings.json` is published, the publication raises an alarm,
and the file is removed from every release that still holds one. An empty list is a list.

## The list

`configuration/settings-page.toml` names each source file and each key once: the words, the subject and,
where a running service reports the value, where to read it. A tree without the list publishes no settings.
A key that the list does not name is shown as hidden. Tests fail when a key of a listed repository file is
missing from the list, and when a file is neither listed nor excluded with a reason: every file under
`configuration/`, `deploy/` and `catalog/` that is not code, a document or a unit, and the site file's example.

The host profile is read as admission reads it: `configuration/hosts/<this computer>.toml` in the checkout
that the registry's `self` names, else in the published tree.

## In force

A running value comes only from a report of a running service:

| Report | Settings |
| --- | --- |
| the feeder's newest tick with `limits`, from its event log or the shadow record of the scheduled dry tick, no older than `feeder_stale_seconds` | writer limits, start gates, the computer's feeder setting |
| the published agent list | writer places per computer, models writing and reviewing now |
| `systemctl --user show` | timer spans and service time limits |
| the publisher's environment | the publication's own settings |

Place counts are dated by the computer's last answer (`last_contact_at`) and hold for
`agents_stale_seconds`, whatever the age of its agent rows. A model row names beside its models what the
list cannot tell of them: agents without a role or a model, and a source that could not be read. It says
`none at work` only without such a gap. A source that gives nothing now (no published agent list, a file
that cannot be read) keeps its earlier rows as `unknown`.

Without one the row says `unknown` with the reason and the time of the service's last answer. The feeder of
one computer reports only on that computer. `in_force` holds for the computer in `seen_on`, which the page
names: the one whose tick or place count it is, and for systemd and the publisher's environment the one the
document is made on. Another computer's timers are not read. A value is `hidden` when the list says so or when it looks like
a secret, a path or a host address.
