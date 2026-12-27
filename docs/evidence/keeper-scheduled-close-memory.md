# Resident memory across scheduled Keeper closes

The December 25, 2026 incident report supplied eight `close_merged_auto` RSS
deltas of 367,576–1,561,084 KiB, two earlyoom kills, and a stopped timer.
Concurrent requests and background work can contribute to each process delta.

The native scheduled apply uses the real refresh builder and frozen close path
over 3,600 items and 4,800 commits in three local repositories. The fixture
resets the cursor and drains deferred audits between requests. It uses SQLite
in place of PostgreSQL and needs no live Keeper, dump, credentials, remote
service, or asynchronous snapshot writer.
The fixture loads Keeper's alert migration so the applying pass can record
pending deployments. SQLite's WAL mode lets the writer commit while the
fixture holds a committed reader open, matching the PostgreSQL apply path.

Run from `rust/` with the Cargo wrapper. These runs used glibc 2.43 and CPython 3.14.4.

```sh
PG_RC=0 cargo test -p plangraph-cli --lib keeper_policy::refresh_preview::python::close_memory_test::scheduled_close_memory_fixture -- --exact --nocapture
```

Pass zero fills caches. Samples bracket each request and audit drain.
They record `VmRSS`, glibc `mallinfo2` live bytes, and CPython blocks. Wall time
brackets dispatch, and `hold_ms` comes from request timing. Full collection
and `malloc_trim(0)` run after the untreated sequence.

## Baseline on dell-build

| Pass | VmRSS before/after (KiB) | glibc live before/after (bytes) | CPython blocks before/after | Wall ms | Hold ms |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 55,792 / 94,236 | 9,892,352 / 21,817,152 | 136,720 / 274,729 | 1,040 | 0 |
| 1 | 94,300 / 97,964 | 21,835,184 / 22,525,792 | 274,625 / 306,614 | 827 | 0 |
| 2 | 98,028 / 101,772 | 22,520,720 / 23,272,000 | 306,525 / 339,773 | 879 | 0 |
| 3 | 101,772 / 105,368 | 23,267,696 / 24,022,608 | 339,684 / 372,846 | 936 | 0 |
| 4 | 105,368 / 108,916 | 24,021,904 / 23,227,776 | 372,758 / 340,788 | 878 | 0 |
| 5 | 108,916 / 109,552 | 23,223,120 / 23,972,080 | 340,700 / 371,755 | 869 | 0 |

RSS grew 16.2% from the warmed baseline. Four scans and two apply readers
still held warmed indexes. Full collection released all six views and
100,383 allocated Python blocks. RSS was 109,556 KiB immediately before
trim and 101,912 KiB after it. With cyclic collection disabled separately,
one scan and one apply reader survived each of an applying success and a failure.

## After releasing the private views

The warmer holds a weak reference to its Store. Private views drop the self-referencing
authentication hook and retain deferred operation audit.

| Pass | VmRSS before/after (KiB) | glibc live before/after (bytes) | CPython blocks before/after | Wall ms | Hold ms |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 55,444 / 93,108 | 9,892,352 / 21,677,584 | 136,740 / 272,345 | 1,156 | 0 |
| 1 | 93,172 / 94,904 | 21,695,728 / 21,719,872 | 272,207 / 274,381 | 959 | 0 |
| 2 | 94,956 / 95,016 | 21,714,816 / 21,726,176 | 274,294 / 274,700 | 948 | 0 |
| 3 | 95,016 / 95,060 | 21,721,600 / 21,737,312 | 274,610 / 274,910 | 900 | 0 |
| 4 | 95,060 / 95,088 | 21,733,120 / 21,744,384 | 274,822 / 275,079 | 969 | 0 |
| 5 | 95,088 / 95,116 | 21,740,400 / 21,745,664 | 274,988 / 275,182 | 996 | 0 |

The five-pass peak was 2.1% over the warmed baseline. No warmed private views
survived success or the injected apply failure with cyclic collection disabled.
That failure left no close events and did not advance the cursor. The before
and after decision fingerprints matched, covering 24 refusals and zero closes.
The fixture's RSS growth was far smaller than the incident's. Its wall times include
scheduler load, and live attribution on coding-vm remains open.
