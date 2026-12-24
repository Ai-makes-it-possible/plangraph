# Incidents on done items

`plangraph keeper --as l1 incident <done key> --text ...` on an item in state `done` answers with
the key of a linked item instead of refusing. The daemon that `plangraph keeper-policy
serve-merge-refresh` starts does this. The done item is not changed.

## The regression item

Its key is `<ID>-REGRESSION-<n>` in the project of the done item. It is an open `lane` with:

- `corrects` set to the done key, which `show` also reports as `regression_of`;
- the incident text as its `Why:` line, or a pointer to the item's incidents when the text names
  a review model, which a definition must not;
- as `design_ref` its own spec packet `docs/specs/<ID>-REGRESSION-<n>.md` when that is there,
  else the `design_ref` of the done item (none when a set of that name fails verification, as
  another project's does, or the packets could not be read);
- the slice parent of the done item, if there is one;
- a place under the nearest open gate or goal that waits for the done item, else under an open
  goal of the project;
- review tier `high` when the done item had it.

While a regression item of the done item is open, claimed or in review, a further incident is
appended to it. Once it is done or cancelled, the next incident creates the next number. The
child and the report are written in one transaction.

A finished gate or goal takes no new edge. When no open one can hold the regression item, the
report is refused (`validation`, with `unreachable_goal` in the message) and nothing is written:
open a goal of the project and send the report again.

Appending needs the right to manage the project the open item is in now, which may not be the
done item's. A repeated request is a second report: `incident` takes no idempotency key.

The reply names the item that took the report as `key` and the done item as `regression_of`.
The link of an evidence URL, the role and the project are checked as for a live item. An
incident on a cancelled item is still refused. A live item behaves as before.

A new regression item gets the mandatory dependencies of its own spec packet like any new lane.
The packet is read before the write; if the series moves meanwhile, the answer is `conflict` and
the report is sent again. A spec written for the item afterwards is found by its name, unless the
item's `design_ref` names another file under `docs/specs/`: then edit `design_ref`, or the
prerequisites of the new packet are not read.
