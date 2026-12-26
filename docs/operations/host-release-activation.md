# Host release activation

Host sync checks deployment roles and site inputs before advancing the checkout
or publishing binaries. An unresolved role refuses installation. Set
`PG_HOST_ROLES`, write `host-roles`, or set the local registry entry's
`env.PG_HOST_ROLES` when the role cannot be resolved. A family with missing site
inputs waits for them while the rest of the release installs. The receipt names
the missing inputs per family and records
`owner_hold` for held timers. Use `host-sync --check-release REPO HEAD` to read
the unit dispositions.
The scheduled cycle verifies an installed and receipted release before running
candidate preflight. A marker release restores timer enablement suspended by host
sync, and a mask prevents writes to the entire family.

The timer uses the default `host-sync.json` policy. Each follower waits for
the configured canary's healthy receipt for the exact candidate revision.
If the oversight inbox write lock stays busy through its wait interval, the
timer reports `WAIT host-sync inbox: busy`.
The candidate CLI owns activation planning and same-cycle readback. Later
readback verifies the installed candidate executable against the release
receipt before asking it to verify units and hooks. A docs-only revision can
reuse that receipt when the release inputs still match. Candidate rollback
uses the last saved installation progress if the primary journal is damaged.
The candidate records the previous Claude user settings file or its absence in
the file list so an older controller can restore it too.

A candidate install compiles everything before the rollout snapshot. One build
holds the marked host binaries and the Claude hook programs that the candidate's
settings register; the receipt lists both, and activation only publishes. A
build-host receipt without a hook program gets it built in the same stage. The
candidate CLI refuses a staged set that lacks a registered hook program, names
it and changes no file. A hook whose binary name a release mark gives to another
package is refused the same way, naming both packages: a receipt records names
only. These marks are those of the workspace members that `rust/Cargo.toml` lists
at the release commit, each written as a folder name: a pattern such as `*` in
its members or exclude list is refused, as is a member without a manifest, and a
folder that is no member is not read. Each registered hook program also carries a
`host-binaries` mark, so a controller installed earlier stages it too. A
controller that cannot read a newer candidate's hook settings prints `WARN` and
leaves that check to the candidate CLI.

Release recovery and failure observations wait up to ten seconds for inbox
contention. A timeout leaves the previous findings intact and reports the inbox
error alongside the original release outcome.

See the [host release runbook](../../deploy/systemd/README.md#host-release-binaries); a host with `build = "receive"` installs [ready-built programs](../../deploy/systemd/README.md#ready-built-programs).

See [host tools](../host-tools.md#host-release-activation) for candidate CLI
timeouts and the released fleet messaging and owner web commands.
