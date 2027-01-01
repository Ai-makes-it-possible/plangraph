# The page Settings

The page `#/settings` shows which settings are in force and the registry limits read by each computer. Its heading is available while
the data loads or when `settings.json` is unavailable. The wide layout has an area list with counts and the phone has an area selector. Differs opens first when it has rows. Otherwise the page starts in Places and limits. The address keeps the selected area. Search in the title row can find any area and shows results under their original areas and sections. On a phone the area selector is hidden during a search. The title row shows the publication age.

Sections group IDs by computer, provider, model, policy part or source program. An area with more than five sections initially opens the first section. Areas with five or fewer initially open every section. Within a section, repeated names share a disclosure and keep their individual settings. The area reports how many running values are known. Rows mark in-force and differing values, and mark settings changed from their defaults. Byte counts use readable units in the summary. Open the setting for exact values, its status, scope, source and edit. When publication is off, a muted notice has an info button with the switch name. The profile language field is under Your profile and formats dates and numbers for the signed-in login.

In Differs, a repeated-name group starts open so its setting values and states are visible.

## Edit a setting

Save a new integer for batch size, the landing backlog, the open pull request bound or an existing
per-computer writer limit. The catalogue's `edit` field declares each permitted range. The owner service
checks the value with the feeder's policy admission rules and keeps the request with the login and time.
The editor requires the proxy to forward `Plangraph-Login`. Readers and settings without an edit field
cannot use it.

The page says **Saved** when the Keeper has the request and **Waiting** with a link when the publisher
finds its pull request. **In force** requires the source to hold the requested value and a fresh
running-service report to confirm it. The host registry limits are read-only on this page.
A refusal names its reason. Undo closes an open pull request
and removes its verified event branch. When an undo or a newer save retires a proposal, the publisher
keeps a branch with outside changes and finishes processing the request. If the pull request merged,
undo proposes the previous value.
If main already held the requested value and the publisher opened no pull request, undo reports
that it cannot attribute the change to the request.

If a background refresh fails, the page marks the last readable settings as stale. Changing area, searching or refreshing the data keeps drafts and pending retries during the visit.

The existing publisher reconciles requests when `PLANGRAPH_WEB_SETTINGS_WRITE=1` and
`PLANGRAPH_SETTINGS_TOKEN_FILE` names a readable file containing a dedicated forge token as `GH_TOKEN=…`.
The same operation is available through `plangraph live-page publish-settings` with the publisher's
environment. It uses the publisher's Keeper read profile. The dedicated forge token needs permission
to create and delete event branches and open and close pull requests in the configured repository.
When the switch or a usable dedicated token is missing, the page and command report that publication is off and give the reason.
When the switch is on and the dedicated token is unusable, the release also raises a data alarm with the reason.
One Keeper event identifies one proposal. The publisher verifies the patch contains the requested
source line and leaves review and landing to the normal repository process.

## settings.json

Each publication writes `settings.json` beside the page. By hand:

```
plangraph settings-export --tree DIR --out FILE [--agents FILE]
```

`DIR` is a checkout and `FILE` is the output document. Pass the private
`agents-view.json` to `--agents` to include registry readings, or pass the output of
`pg-spawnd agents-view --publish` to include only public agent data.

## Private words

Every text of the document passes the mask of `agents.json`: the computer's private word list
(`PLANGRAPH_SCRUB_WORDS`, else `scrub-words.txt` in the plangraph configuration folder) and the secret
redactor. When the list is unreadable, the publisher removes `settings.json` from every release
that still holds one. The data collection step also reports why it left the file out. The publisher checks before
publication and again if it fails, so a word list lost during a failed render also triggers
withdrawal. The removal touches only real release folders and follows no link. An empty list is a list.

A project or computer name is masked before it is put into a name or an id, so an anchored word finds it, and
each name of a list is masked by itself. A computer name that is a host address is shown as `hidden`.

## The list

`configuration/settings-page.toml` names each source file and each key once: the words, the subject and,
where a running service reports the value, where to read it. A tree without the list publishes no settings.
Update the publisher binary to a version that understands `edit` before exporting a tree with
that field. The catalogue parser checks its fields when it loads the file.
A key that the list does not name is shown as hidden. Tests check the keys of listed repository
files, the host registry and work-mode examples, and a specimen serialized from the feeder's live
setting type. The typed specimen must name every field, so adding one requires updating that specimen
and checking its entry in the list. Keys that occur only in an installed file enter this check when
an example or specimen includes them. The agent list is covered by its publication tests, which
exercise the rows derived from it. A file is always read whole, and a part the page leaves out is a
`not_a_setting` entry with its reason. Tests also require a source or an exclusion with a reason for every file under
`configuration/`, `deploy/` and `catalog/` that is not code, a document or a unit, and the site file's example.

The write service's `pass_dir` is a path and is shown as hidden; its `overseer_role` shows the
default `overseer`. The host profile limit `fleet_share.allowed_cpus` stands with the other fleet
share limits and shows `no limit` where a host leaves it unset.
The drive's optional alarm and idle build cleanup limits appear with the drive's
placement floor in Places and limits.

The writer order in the feeder policy lists `writer_models.*.weekly_floor_percent` for each
model: the share of the weekly quota window that must be left before the model may start a run.

A computer's own file is read where its service reads it: below `XDG_CONFIG_HOME` for a source with
`xdg = true`, from the variable of `named_by` where that is set, else from the home.

The host profile is read as admission reads it: `configuration/hosts/<this computer>.toml` in the checkout
that the registry's `self` names, else in the published tree.

## In force

A running value comes only from a report of a running service:

| Report | Settings |
| --- | --- |
| the feeder's newest tick with `limits`, from its event log or the shadow record of the scheduled dry tick, no older than `feeder_stale_seconds` | batch size, writer limits, start gates, the computer's feeder setting |
| the published agent list | writer places per computer, models writing and reviewing now |
| `systemctl --user show` | timer spans and service time limits |
| the publisher's environment | the publication's own settings |

Place counts are dated by the computer's last answer (`last_contact_at`) and hold for
`agents_stale_seconds`, whatever the age of its agent rows. The page Telemetry takes its agent samples
as out of date after the same age. A model row names beside its models what the
list cannot tell of them: agents without a role or a model, and a source that could not be read. It says
`none at work` only without such a gap. An agent not known to be running or a failed process
scan is a gap. Disk measurements are separate. A source that gives nothing now (no published agent list, a file
that cannot be read) keeps its earlier rows as `unknown`. The installed host registry lists the
public repositories eligible for placement.

Without a reported value the row says `unknown` with the reason and the time of the service's last answer.
An explicit null in a feeder report means `not set`, for example when the token budget is unset. The feeder of
one computer reports only on that computer. Computer names are compared as the feeder compares them, former names
and aliases included. A live setting reads `true, dry run` when the tick ran dry, with what held it, and is
then not in force. `in_force` holds for the computer in `seen_on`, which the page
names: the one whose tick or place count it is, and for systemd and the publisher's environment the one the
document is made on. Another computer's timers are not read. A value is `hidden` when the list says so or when it looks like
a secret, a path or a host address.

The file for project-limited readers (`PLANGRAPH_WEB_READERS`) shows `set` or `not set` for
the file setting and for the publisher's environment. The page compares those two states.
The reader login table in `owner-web.toml` is private. The sign-out address is hidden.

Telemetry reads its source configuration from the collector's `throughput.env` and
reports source availability on its charts.

## Registry load reports

The writer placement service reports the local memory floor and effective writer
cap after it publishes the placement request. The private inventory carries
these values with the computer's identity and the time of the sample. Settings
masks computer names before comparing these values with the registry. It ignores
older disk-derived answers and their timestamps. Other limits stay unknown
unless an independent service reports them. The public agent inventory omits
the private readings.

A match or difference requires a fresh reading and an unsigned integer from the registry
snapshot the publisher validated. When validation succeeds, Settings removes receipt-only
limits that the snapshot omits. Explicitly named settings with a service reader or default
still appear when the registry omits their value.

The collector orders overlapping collections by its own start times. It keeps the computer's
answer time for display. Placement reports expire after 120 seconds, even if the
inventory is read again. The collector marks unanswered limits stale when the admission
registry is unavailable during collection. Once the registry returns, those limits stay stale
until a collection refreshes them. The collector checks which keys still exist in the registry
when it merges the inventory, so a ramp added during collection can keep its answer.

Settings uses the current computer name for receipts and prior rows when the registry keeps
a former name as an alias. When the registry or private inventory is unavailable, Settings
shows **Not known** with the last answer time from the same reader where available. If both
sources are unavailable, previously published masked rows can remain as anonymous rows.
A catalogue entry with an explicit service reader uses that report for its comparison and status.

A masked Settings row keeps its last answer when the private inventory is unavailable and the row matches exactly one earlier row.

## Verify five live settings

After rollout, open Settings as owner. Save its `settings.json` and the private
`agents-view.json` used for that release in a private directory outside the
served tree. Keep the inventory private. From `rust/`, within 15 minutes, run

```
SETTINGS_PROOF_DIR="$DIR" SETTINGS_PROOF_HOSTS="$FIRST,$SECOND,$THIRD" cargo test -p plangraph-cli --test settings_live -- --ignored --exact compare_live_settings --nocapture
```

Use the three distinct, public computer IDs in the order recorded for the check.
For each computer, count the memory floor in MB first and the writer cap second.
The test randomly omits one of the six positions before checking the other five
against fresh placement reports at publication time. It checks the computer,
answer time, running value and agreement with the configured value. Missing,
masked or stale evidence cannot confirm a match. Record the revision, time,
omitted position and result. Keep a failed sample in the record.
