# WEB-DATA-AGENTS-ALL-HOSTS

- plan_source. Batch brief ui-3 (the owner's web view batch), section plangraph:WEB-DATA-AGENTS-ALL-HOSTS.
- base commit. f953aecd96a9b63da2d524a0aa95a4b44593589d
- card SHA-256. bf20bfc8156b71a8122130e2ec0ec2e794bc6e58493d7b29377724e92a4fcd42
- tree SHA-256. 6bb1302b8daae9347e4b95b731abc150e67806870a849b13531ac5172890d2ea
- evidence_after_deploy. Output of `pg-spawnd agents-view --json` on the controller after the install, showing all three hosts, their `failed_sources` and no row for an ended run.

## Objective

The published agent list names the running agents of all three hosts, and one unreadable source does not hide the others.

## Decision sources

The batch brief. Decisions taken by the writer:

- One unit, not a second collector unit: `plangraph-agents-view.service` gets the network. It restricts socket families only: a user unit cannot load an address filter, and a private `/tmp` stops ssh.
- `readable` is true when at least one source was listed or parsed in this collection. A host that does not answer is `readable: false` with its reason; its kept rows stay in `agents`. The present page therefore shows such a host as unknown, not as current.
- An absent source directory is a failed source with reason `missing`; it no longer hides the host.
- A record is judged by every identity it holds (cgroup, child, supervisor, external owner and child). One live identity proves life; death needs every probe to prove it; anything else is `unknown`.
- A launcher session record with a session id is alive when the daemon roster identifies a running worker by PID and start time (`procStart`). The collector looks up the job key first and then a unique roster entry with the same session ID. A missing start time or a session shared by several roster workers leaves the roster liveness result undecided.
- A Claude job with a verified live worker is listed. `working` and `blocked` stay as they are, and a job that says it is over (`done`, `stopped`) is `waiting`. A scan can verify the worker by its PID and start time as described in [agent process collection](WEB-NOW-EVERY-AGENT-KIND.md#call-paths). Otherwise the roster liveness check governs whether the job is listed. When the roster is absent or unreadable, or a live roster PID has a missing or empty `procStart`, unfinished jobs are `unknown` and finished jobs are omitted. A roster file that is unreadable or malformed is the failed source `claude-roster`. Session and run records can share a row by session ID. A record that names a worker by exact PID and start time takes that worker's job and its state. Of several records of one id, a proven live one counts before a record of unknown liveness. A record that is over gets no row and hides no other.
- The sources read here (job folders, session records, run records, lane files, the roster for liveness) name no interactive session that has neither a job nor a session record; `claude agents --json` would, and the collector does not call it.
- This computer is listed under the name the registry `hosts.json` beside the hosts file gives it (`self`), else under its host name, and a hosts-file entry or earlier row that means it is not listed a second time.
- A process that has exited and is not reaped (state `Z` in `/proc`) is dead.
- A host configured with `state_dir` is read there with `pg-spawnd agents-view --state`.
- A host with `wsl_distro` is reached as the status probes reach it: `wsl.exe --exec` (with the entry's `env.PATH`) starts `pg-spawnd steps`, which gets the directory, the environment file, the state directory and the time limit as a JSON plan on stdin. `/usr/bin/timeout` in front of the step runner ends the whole guest side at the caller's time, and the step runs `/proc/self/exe` with the entry's `env.PATH` set again after the environment file, so that file makes it neither another copy nor other tools. Any other host gets one shell line, which has no such limit. A distribution or guest PATH that `host_command::wsl_exec` refuses, such as a PATH with a space, starts no ssh and gives `invalid_response`.
- `ssh_failed` is only the exit code 255 of ssh or an ssh that does not start. A remote program that ends with 124 or 137, the codes of `timeout` for a program it ended, gives `timeout`, with any other error code `invalid_response`. The journal of the collector gets the host and the last line of stderr, taken after the whole text is redacted and cut to 300 characters; when stderr is longer than the 64 KiB kept, it gets the exit code only. The file and the page never hold it.
- A broken host configuration keeps the hosts of the last written file with their rows: `readable: false`, `stale: true` and the failed source `host-config`. Without an earlier file it is one `unknown` entry naming that source. A configuration that is gone while the last written file names other hosts counts as broken, with the source word `missing`; only without such a host does a missing file mean there are none (to remove them all, write `{"hosts":{}}`).
- The word list and the secret redactor mask last, after everything derived from a row or a host is derived. A private project is masked in `project`, and no part of its key is kept in `item`: where a rule matches the whole key or its project, or the value already holds a mask, the whole value is the mask. `project` is derived from the item once; a later projection keeps it beside a masked item, so a public name stays and a private one stays the mask.
- Mirrors of another host's run (`is_origin_copy`) are left to the host that runs them.
- Row fields added by this item are listed in the schema's `data_fields`, apart from `fields`: the frozen Python renderer and its tests compare the `fields` set exactly, so the old page is unchanged.

## State and ownership

`pg-spawnd agents-view` owns `~/.local/state/plangraph/agents-view.json`. The previous file is the only store of last good rows. `age_s` of a kept row is its age at `collected_at`. `stale` is true when `collected_at` is older than 900 seconds or the host configuration is broken, recomputed at publication.

The private SSH reply (`--settings-receipts`) can carry a harness page for the throughput collector. The controller accumulates these pages in a separate private inbox. The written agent inventory and `agents-view --publish` use the public schema and omit the page. See [Collecting harness sessions](../throughput-telemetry.md#collecting-harness-sessions).

A writing collector requests `agents-view --local --json --settings-receipts` over SSH
even when the admission registry is unavailable. The private page identifies a batch
branch by a digest. The sender applies the configured masks to that digest, including
when converting an older page. Ordinary JSON collection reads the public inventory
without scanning session transcripts. An older peer that rejects the private option is asked for its
usual reply within the same time budget. The admission registry under `XDG_CONFIG_HOME`
or `HOME` resolves the route and reported names independently of the overflow configuration.
The private inventory keeps the latest answer for each computer and numeric key, dated by
the answer itself. A readable registry removes answers for removed computers and keys.
The collector accepts only versioned placement service answers. It treats
untagged replies as missing and marks answers stale after 120 seconds or when
the registry is unavailable. An older collection preserves the freshness of
answers from a newer collection. An exclusive lock covers reading, merging and replacing
the inventory. Receipts allow up to five seconds of clock skew.
`agents-view --publish` projects the public agent schema. The
[Settings publisher](../settings-page.md#registry-load-reports) uses the private readings.

## Call paths

E1. `rust/pg-spawnd/src/agent_view.rs::local` collects one host. E2. `rust/pg-spawnd/src/agent_view.rs::execute` merges the remote hosts collected by `agent_view_remote.rs`, run by `deploy/systemd/plangraph-agents-view.service`. E3. `src/plangraph/render.py::_published_agents_view` through `--publish` into `src/plangraph/web/page_agents.js`.

## Reuse

`rust/worker-core/src/slots/liveness.rs::GroupLiveness` and its Linux and Windows probes; `rust/pg-spawnd/src/session/restart/lifecycle.rs::row_is_live`; `rust/worker-core/src/run/record.rs::is_terminal_status`; `rust/worker-core/src/run/review_signal.rs::is_origin_copy`; the existing `remote` SSH collection.

## Tests

- `agent_view::tests::one_unreadable_source_keeps_the_rows_and_names_the_failed_one` (E1, fails at base).
- `agent_view::tests::a_run_with_a_dead_process_is_absent_and_an_undecided_one_is_unknown` (E1, fails at base).
- `agent_view::tests::a_claude_job_or_session_runs_only_with_a_live_daemon_worker` (E1, fails at base).
- `agent_view::tests::a_silent_host_keeps_its_last_rows_with_their_time_and_its_reason` (E2, new).
- `agents_view_cli::the_schema_accepts_the_real_output_and_a_silent_host_keeps_its_data` (E2, new, drives the built command).
- `agent_view::tests::repairs` and `agents_view_remote_cli` (roster form, exited process, remote `state_dir`, broken host configuration).
- `agents_view_route_cli` (the ssh arguments with and without `wsl_distro`, the answer through the real step runner, the guest's time limit and program, both reasons and the journal line).
- `agents_view_mask_cli` (no masked name in the printed, stored or published inventory).

## Non-goals

Serving the files; interactive sessions that have no job or session record; any Python change.

## Acceptance

The card's `check_cmd` passes. On the controller the three hosts are listed, a host that is switched off shows its reason with `collected_at`, and ended runs are gone.

## Hardware numbers per computer

Second part of the item, for the page "Now". Every host entry carries `host_id` (the value of `host`), `last_contact_at` and `resources`, in the collected output, the stored file and the `--publish` output:

`resources: {cores, memory_gb, disk_gb: {used, allowed, total}, places: {used, allowed}}`

Each host measures itself, so the numbers of another host are what that host's own `pg-spawnd` answered. A number that cannot be measured or looked up is `null`, never 0. Memory and disk are GiB with one decimal.

| Number | `used` | `allowed` |
|---|---|---|
| `cores` | one-minute load | CPUs times `HostProfile::placement_cpu_threshold`, the cutoff of the check dispatcher |
| `memory_gb` | total minus available | total minus the registry's `caps.mem_floor_mb` |
| `disk_gb` (the work drive of the next writer) | total minus free | total minus what writer admission keeps free there: what a new start asks (60 GB and 20 GB for each writer of this computer that has not built there, at most 15 percent of the drive), or the drive's byte floor or free percentage where that is more (unset and without a profile: 10 percent, at most 60 GB), at least the 5 GiB start floor |
| `places` | fleet writer places counted by `native-writer-policy capacity` | the limit of `native-writer-policy places` on the profile of `host-profile` |

- Places are the fleet places. Writers of a project listed in `project_writer_places` count against that project's own limit and are not shown.
- The work-drive inventory reports the sample that passed admission, including when the mount is repeated in the list.
- The drive is chosen by `work_disks::next_writer_drive`, which runs the selection of writer admission beside the unbuilt writers of this computer and takes no round-robin turn. A run record that cannot be read gives `null`. It reads the drive variables of admission (`work_disks::DRIVE_VARIABLES`). The inventory's unit and an SSH session do not carry them, so a process with none of them takes exactly these names from `systemctl --user show-environment`, and prints none of their values. Where the user manager holds none or cannot be asked, it takes the list that the host profile generates. Settings that stand only in the environment file of the spawner's own unit are not read, since that file may hold secrets; the documented place for them is the user manager's environment. Without a drive list it is the filesystem of the state directory. Where admission refuses every drive, a mounted one is shown with `used` above `allowed`; a drive that is not there gives `null`. The build drive, which admission checks apart, is not part of this number.
- A Linux inside Windows also publishes `limited_by_drive`, as `D:`: the letter of the `[drives.wsl] vhdx` file that the host profile names for the mount of the chosen work drive. It goes from the measurement through the SSH answer to the publication, and is carried with the last numbers of a silent computer. A computer whose chosen drive has no such file has no field; in `host_fields` of the schema it is the one field that may be absent. Tests: `agents_view_disk_cli` (from the measurement, here and over SSH), `agent_view::tests::a_remote_answer_keeps_the_drive_that_limits_its_disk`.
- Without a registry row there is no cores or memory limit (`null`). The place limit is `null` without a registry, a row for this host or a trusted product checkout.
- Places are counted as admission counts them, without finishing or writing any run record. `places.used` is 0 where the state folder has no runs folder, as admission counts it, and `null` where the state folder is missing or its runs cannot be listed.
- The measurement runs in a process of its own with 3 seconds in all, and never more than a quarter of `PLANGRAPH_AGENTS_TIMEOUT_S`, which the collector passes to the other hosts. It runs while the rows are collected, here and on the other hosts. What is late is `null`, also when a file system or a program hangs. The measuring process leads a session of its own, and before the collector prints it ends every process of that session, also when the measuring process has already ended. The wait for that end is part of the same time, and so is each scan of `/proc` for the session: a process that the scan has not reached when the time is used up, also because the agent rows alone took longer, is left behind. The share may be exceeded by the time of one listing of `/proc` (a few milliseconds). A collector that is killed changes nothing for the measurement: it goes on to its own end within the share, and ends its programs before that. It reads the registry and `/proc` once. No released `pg-spawnd` measures at all, so there is no older release with a fixed 3-second measurement.
- While one computer has not yet the newest checkout, its core limit can differ from the others'; this is accepted.
- `last_contact_at` is the time at which the last answer of the host arrived, in whole seconds. An answer whose agent sources cannot be read still counts. A silent host keeps its last numbers and their time.
- `stale` and `collected_at` belong to the agent rows. The age of `resources` is that of `last_contact_at`; old rows mark or drop nothing of them.
- The inventory applies the place rule and the host-profile lookup in Rust, also offered as `native-writer-policy places` and `host-profile`. Writer admission still runs its own two bodies in `overflow.py`: `writer_places` and `native_writer_profile`. The two Python bodies are replaced by the calls in a small later change, when the new binary is on every host. A checkout moves a few minutes before its binary is built, and an older binary refuses both verbs. Until then `writer_places_parity` holds both sides to the same answers.
- Tests: `agents_view_resources_cli` (limits below the machine, equality with admission, unknown numbers, silent and answering hosts, publication), `agents_view_disk_cli` (the admission drive, its variables, refused and missing drives), `agents_view_measure_cli` (time limits, surviving processes, arrival time, unknown places, untouched records, stale rows), `writer_places_parity` (the Python bodies and the verbs on the same inputs) and the `native_writer_policy` unit tests.

## Complete numbers and rows

What production showed after the first install, and what holds since:

- Only a run record with status `running` or `waiting` and no `ended` can hold a writer place or be settled by admission (`native_writer_policy::may_hold_place`, the first half of `live_writer`). One rule, two reads. Admission (`capacity`) reads each record in full at the moment it judges it (`records::list_runs`): a resume publishes `running` without the admission lock. The place count of the inventory only displays, and takes the fast read (`records::read_open_runs`): the bytes of every record, several files at once, takes these two words from them and parses in full only the ones that pass, so the time of the count still grows with the bytes of the ended runs. The disk number parses every record in full, to count the writers that have not built yet (`records::unbuilt_writers`), and keeps of each record only what it counts with.
- A section of the measurement that does not answer in its time, or whose programs were ended at their limit before it had a `used` number, is the failed source `cores`, `memory`, `disk` or `places` of its host with the reason `timeout` (`unreadable` when the measurement could not be started). What was read in time stays beside the reason: `cores` gives the load and the CPUs, and `places` its limit, before the step that may hang. The numbers of the other sections stand. A number that only cannot be measured stays `null` and names no source.
- The page "Now" says "not read" where it would say "not measured" for the missing part of such a section, and still counts the runs as complete: only a failed source of the agent rows makes them "read" in part.
- A failed source is published only with a reason that `failed_sources` of the schema lists for that source, which are the pairs the collector writes.
- A record that names a run id and a session id joins the two in one row, whichever of the records is read first. An exact worker identity takes precedence over the session join. Jobs with distinct matching workers retain separate rows even when they share a session ID.
- Where the last numbers of a silent computer are carried on, the failed sources of these numbers are carried on with them.
- When ssh ends with 255, or does not start, within 3 seconds, the host is asked once more within what is left of its time limit, if that is at least a second. The 3 seconds end when ssh ends, not when the wait for its messages does. A remote shell that itself returns 255 is asked again too: the inventory only reads, and of an environment file the second try repeats what every collection does (a POSIX host's shell sources it again, the step runner of a WSL guest parses it as assignments; without a file there is nothing). A computer that lets the connection time out (`ConnectTimeout=5`) is asked once, as before. The journal gets one line per host: the last failure, or the first one when the second try answered.
- `agents-view --write` without `--json` prints one line: hosts read, rows and the failed sources by host. Control characters of a name are replaced, so it stays one line. With `--json` it prints the inventory.
- Tests: `records` unit tests (the count over thousands of ended records, admission during a resume), `agents_view_measure_cli`, the `agent_view_measure` unit tests and `agent_view_places_tests` (cut-off sections, the place limit before the count), `agent_view::tests::repairs` (waiting sessions, start times, one row per session, the one line), `agents_view_resources_cli` (carried reasons), `agents_view_route_cli` (the second try), `ui/src/model/now.test.ts`.

## What the page "Now" added

- A measurement also lists the disks of its computer (`disks`, beside `resources`). The list is carried, kept and dated with the numbers, and a list that is missing is the failed source `disks`. Two sections now use the drive variables, which one measurement asks for once. See `docs/specs/WEB-NOW-EVERY-DISK.md`.
- Each host also lists agent processes that have no record (`docs/specs/WEB-NOW-EVERY-AGENT-KIND.md`), and each row gives its last sign of life, its parent and its wait (`WEB-NEXT-NOW`, `WEB-NOW-TREE-AND-WAIT-REASON`).
- A process table that was read makes its host readable also when it holds no agent, so an agent that ended leaves the list. The scan of that table has the time limit of the measurement, so one that hangs costs a remote host only its process rows.
- An answer that was read or holds numbers but no `disks`, as a collector from before them gives, names the failed source `disks`.
- The tests of the built command set `PLANGRAPH_AGENTS_PROC` to a folder without processes, so the agents of the machine that runs them are not rows of their made computer.

### Resource history

The existing controller collection adds a history frame before values from unreachable
computers can be carried forward. The [history contract](WEB-NOW-RESOURCE-HISTORY.md)
specifies retention and publication.

Standalone fleet-role processes are listed once, with the provider of their current registration, and keep their process evidence when the session source is incomplete.
