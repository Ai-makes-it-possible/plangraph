# Keeper schema backup (pg-keeper-backup)

A user timer dumps the keeper schema once a day, proves the dump restores, keeps 14 daily and 8 weekly dumps and copies each new one to other hosts.
Install and run on the keeper host only; nothing here touches the live keeper beyond one read-only `SELECT` (max(seq) and the table count) and `pg_dump`.

## What a run does

`pg-keeper-backup dump --verify --dir ~/.local/share/plangraph/backups`:

A run holds a lock on `.keeper-backup.lock` in the backup folder; while another one holds it for 60 s, the run says `another backup run is active` and exits 0. It then reads the ledger. It removes every temporary `.part` file except one that holds the sha256 of its `verified=yes` line (or of a cut last line that names it). Such a file gets the dump name when no file has it (the earlier program wrote the line first), a failed link being tried once more. It goes as the very last step, after the folder is synced and a cut line is closed, and only when the dump name is that very file or another such file of the same dump. A cut last line gets its newline only when the file it names was read whole with its sha256, has its name and the folder is synced; anything else (a read or sync error, another file under that name) stops the run with the path, and the line and the temporary file stay. So does a temporary file whose line has an empty `sha256=`; such a line counts as no record. While the ledger cannot be read, no temporary file is removed. With `--verify` it next takes each `.dump` file, oldest first: one without a ledger line is restore-tested and recorded (one that fails is named and stays), and with `--copy` every tested one goes to the hosts that the ledger does not show as holding it, which then get [retention](#retention).

1. reads `max(seq)` of `keeper.events` and the table count of the schema (`information_schema.tables`, `BASE TABLE`) in one `SELECT`; with `--verify` that count is what the archive listing and the restored scratch database must match, so a schema that grows needs no flag (`--tables N` stays an explicit override);
2. runs `pg_dump -Fc -n keeper` in `docker run postgres:17`, streaming it into `.keeper-schema-seq<SEQ>-<YYYYMMDDTHHMMZ>.dump.part` (created `0600`, never world-readable) and fsyncs it;
3. with `--verify`, runs the restore test on that `.part` file **before it has any retention-eligible name**;
4. publishes the `.part` file by hard link, which refuses to overwrite: as `keeper-schema-seq<SEQ>-<stamp>.dump` when it passed, as `keeper-schema-seq<SEQ>-<stamp>.skipped.dump` when no restore test was asked, as `<name>.dump.unverified` when it failed. Only the first name counts as a backup: retention, copies and the alarm ignore the other two. A failed run exits non-zero and prunes **no verified dump**; only the newest 3 `.unverified` files are kept, for diagnosis;
5. appends one line `<stamp> seq=<n> size=<bytes> sha256=<hex> verified=<yes|no|skipped> file=<name>` to `keeper-schema-ledger.txt` (mode `0600`; the ledger keeps its history when a dump is pruned). It first ends a line that an interrupted run left open, and readers take only whole lines with exactly one record, whose file name is one that its result can have. A last line that is a whole record, of a dump or of its copies (a number after `seq=`, 64 hex digits after `sha256=`), and lacks only its newline counts; a run writes the newline once the temporary files that no line names are gone. A copy line without those values names no host. A line that cannot be written or synced ends the command with an error; an archive of the same minute with the same bytes that no earlier run recorded is taken as it is, with one line;
6. after a passed restore test and with `--copy`, [copies the dump](#copies-on-other-hosts) to the other hosts;
7. after a passed restore test, applies [retention](#retention), first in the backup folder and then on each host that got this run's copy; a run without `--verify` removes no dump.

A failed or empty dump leaves no file and no ledger line.

## Retention

One rule serves the backup folder and every copy host: the newest dump of each of the newest `--keep` days (default 14) stays, and the newest dump of each of the newest 8 weeks (Monday to Sunday, UTC) stays. Days and weeks count the dumps that exist, so a gap in the runs removes nothing early. Only names that fully match the dump pattern are ever deleted, so `.skipped.dump` files stay until someone removes them. Dumps made before that name existed keep their plain names; one whose last ledger record says `verified=skipped` neither counts nor goes in the backup folder and in its alarm.

## Copies on other hosts

Every host of the [hosts registry](schemas/examples/hosts.example.json) (`~/.config/plangraph/hosts.json`, or `--hosts FILE`) whose `env` names a folder in `PG_KEEPER_BACKUP_DIR` is a copy host, except the host that runs the backup. The folder is a plain absolute path, and the entry gives the SSH route (`ssh_target`). There is no second list and no new secret: `ssh` and `scp` use the access this user already has, in batch mode. Copy hosts are Linux hosts reached directly (no WSL hop).

Only a run with `--copy` touches another host. The systemd unit passes it; a run by hand with `--dir` does not.

For each host, in turn:

1. the folder, if it is one, is set to mode `0700` and the backup's own `.part` files older than one day are removed (only the names of this program), so that a full disk frees itself; then the folder is created if it is missing and `mktemp` makes an empty file `.<name>.<10 random characters>.part` that only this transfer has. An answer that is not such a name ends this copy;
2. `scp` writes the dump into that file, which is set to `0600`;
3. the sha256 is read back on that host and compared with the ledger's;
4. only then is the file renamed to its dump name; a failed or different copy is removed.

A host that is away or refuses does not stop the next one and does not fail the dump. The reason goes to the journal, and after the dump's ledger line a second one records who has it: `<stamp> seq=<n> sha256=<hex> copied=<hosts|-> failed=<hosts|-> file=<name>`, with `failed=*` when the registry cannot be read. Each `ssh` step is stopped after 2 minutes and each transfer after 10.

## Alarms

The oversight check `keeper.backup` runs on the keeper host every 30 minutes (`plangraph oversight run --check keeper.backup`) and raises an urgent finding when:

- the newest verified dump of the keeper host or of a copy host is older than 26 hours, or that host holds none (a missing folder holds none);
- no dump passed a restore test in the last 31 days, by the ledger of the keeper host;
- the hosts registry names no copy host;
- the backup folder, the ledger, the registry or a copy host could not be read for more than 26 hours.

On every host it counts regular files under a plain dump name; on the keeper host, not those its ledger shows as untested. A ledger that cannot be read does not hide that the backup folder holds no fresh dump. Each of these places is judged by itself: one that is read gets its result and may clear its own alarm, one that is not read keeps what it last said.

## Restore test

`pg-keeper-backup restore-test --file DUMP` refuses a name with a seq below 19096 before any Postgres call (D-5796). It lists the archive (`pg_restore -l`; the expected table count is the live catalog's count of the schema, read-only, or `--tables N`) and reads the archived event sequence as data. Archives with a sequence below the name's seq are refused before anything is loaded. The tool then restores into a scratch database `pgkb_scratch_<seq>_<pid>` on the same server, checks the table count and that the restored sequence matches the archive, then drops the scratch database it created. If the scratch name is taken, `CREATE DATABASE` fails and the existing database is left alone.
The scratch is a database, not a schema in the live database: `pg_restore` cannot rename the dumped schema, and loading `keeper` into the live database would collide with the live schema. The connecting role needs `CREATEDB`.

The restore test also compares every decision row in the archive with its counterpart in the scratch database. It compares hashes of the PostgreSQL text COPY rows, so physical row order can differ. Missing, extra, or changed rows fail verification and the diagnostic gives the row counts without exposing decision text. The scratch database is dropped after the check, including on failure.

## Secrets

The values live in `~/.config/plangraph/keeper-backup.env` (mode `0600`, template `deploy/systemd/keeper-backup.env.example`), read by `EnvironmentFile=`. The connection comes from the standard libpq variables of the process environment (the list is `PG_ENV` in `docker.rs`), handed to the container by name only (`-e NAME`, no `=value`), so no value is on a command line. The container runs with `--log-driver none` (the docker daemon keeps no copy of its output), and its stderr is redacted for the password value before it is printed.

## Install (keeper host, after the merge)

The crate marks `pg-keeper-backup` as `optional-host-binaries` in its `[package.metadata.plangraph]`.
The release of a host that holds the `keeper` role (the role that `deploy/manifest.toml` gives this
binary) always builds, installs and checks it: the rollout, `host-sync --install-release`,
`--refresh-main`, `--check-release` and the restart plan need no flag there, and `--check-release`
reports a stale program. A keeper host refuses `with_keeper_backup: false` in `host-sync.json`
(`keeper_backup_required`); without the field the role decides. `--with-keeper-backup` or
`with_keeper_backup: true` adds the binary on another host.

The first release with this rule is still staged by the older installed program, which leaves the
binary out without the opt-in. Set `with_keeper_backup: true` in the keeper host's `host-sync.json`
before that cycle (by hand: `--with-keeper-backup`). Without it the new release refuses itself with
`keeper_backup_required`: nothing is installed, no receipt is published, and hosts that wait for
this one as their canary wait. To prove the opt-in worked, run
`plangraph host-sync --check-release REPO FULL_HEAD` afterwards: it exits 0 and its `binaries` list
`pg-keeper-backup`.

Step 1, install the files (nothing runs yet):

```sh
(cd rust && cargo build --release -p pg-keeper-backup) && install rust/target/release/pg-keeper-backup ~/.local/bin/
install -m 0600 deploy/systemd/keeper-backup.env.example ~/.config/plangraph/keeper-backup.env   # then fill in the values
cp deploy/systemd/pg-keeper-backup.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload
```

For the copies, give each copy host's registry entry an `env` value `PG_KEEPER_BACKUP_DIR`. `ssh <host> true` must work without a prompt from the keeper host's user.

Step 2, the first real run. It is the only test against a real server (hermetic tests cannot run SQL) and it comes BEFORE the timer is enabled or the service started. Load the env file and run `pg-keeper-backup dump --verify --dir "$(mktemp -d)"`. Expect exit status 0 and a ledger line with `verified=yes` (`pg-keeper-backup restore-test --file DUMP` alone prints `restore ok: seq <n> tables <count of the live schema>`). It reads the live schema and creates and drops one scratch database, nothing else: without `--copy` it touches no other host. Do not go on to step 3 unless it passed.

Step 3, only after step 2 passed:

```sh
systemctl --user enable --now pg-keeper-backup.timer
systemctl --user start pg-keeper-backup.service && journalctl --user -u pg-keeper-backup.service -n 5
```

Test: `cargo test -p pg-keeper-backup`. Rules run against a fake `Pg`; `tests/cli.rs` runs the real command line against a fake `docker` executable that checks the commands, the `0600` modes and that a sentinel secret never reaches output or logs; `tests/copies.rs` runs it against stand-ins for `ssh` and `scp` with a folder per host; `tests/units.rs` runs `systemd-analyze verify` when it is installed. No test needs a Postgres server.

The systemd unit verification fixture uses the shared atomic writer for its
stand-in backup executable.

## A stopped Keeper

`plangraph-keeper.service` has `Restart=always`, so the Keeper starts again after
any exit that nobody ordered; `systemctl --user stop` still stops it. On SIGTERM
or SIGINT it writes one line to the journal before it shuts down:
`keeper: SIGTERM from pid N uid N: PROGRAM`, with the sender's program name and never
its arguments. Read it with
`journalctl --user -u plangraph-keeper.service`. `host-sync` waits up to 45 seconds
for the Keeper to answer before `keeper-whoami` fails a rollout.

While the Keeper cannot be read, `plangraph land-queue tick` queues no pull request and names the
source `keeper-items` ([land queue](land-queue.md)).
