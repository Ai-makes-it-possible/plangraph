# Incidents on done items

`plangraph keeper --as l1 incident <done key> --text ...` on an item in state `done` answers with
the key of a linked item instead of refusing. The daemon that `plangraph keeper-policy
serve-merge-refresh` starts does this. The done item is not changed.

## The regression item

Its key is `<ID>-REGRESSION-<n>` in the project of the done item. It is an open `lane` with:

- `corrects` set to the done key, which `show` also reports as `regression_of`;
- the incident text as its `Why:` line;
- the `design_ref` of the done item and, if there is one, its slice parent;
- a place under the nearest open gate or goal that waits for the done item, else under an open
  goal of the project;
- review tier `high` when the done item had it.

While a regression item of the done item is open, claimed or in review, a further incident is
appended to it. Once it is done or cancelled, the next incident creates the next number. The
child and the report are written in one transaction.

The reply names the item that took the report as `key` and the done item as `regression_of`.
The link of an evidence URL, the role and the project are checked as for a live item. An
incident on a cancelled item is still refused. A live item behaves as before.

A new regression item has no spec prerequisite of its own when it is created. The claim checks
apply to it as to any lane.
