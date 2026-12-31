# Live placement reads

`pg-spawnd probe --json --drives` prints the host probe plus `work_drives` (each configured work drive with its free and total bytes or the reason it could not be read) and `build_guard` (the disk-pressure guard's refusal while it holds builds).

`admission::live::LiveProbe::refusal` judges that reading with the chooser's own limits: load per core and CPU pressure, the work floor on the best drive, and a held build guard. A held guard means no room, however idle the host is. A missing reading, such as a probe from a release without the drive list, is not a refusal.

Session placement asks each candidate host this way and skips a refused one with its reason; a named host that is refused fails with the reason. The free-memory rank stays as the fallback.

`pg-spawnd place --live --hosts a,b [--local a]` reads every listed computer at the same time (this one directly, the others over SSH through `pg-spawnd probe --json --drives`) and prints `chosen` and the ranking: open hosts first by load per core, then by free work-drive bytes; a host that does not answer is closed as `unreachable`. It reserves nothing and writes no state.
