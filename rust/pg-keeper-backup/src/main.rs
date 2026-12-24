use pg_keeper_backup::{
    copy, docker::Docker, names, prune_dumps, publish_dump, restore_test, Verify, KEEP, LOCK_NAME,
};
use pg_worker_core::lockfile::{lock_private, LockError};
use pg_worker_core::run::record_io::ensure_private_dir;
use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "usage: pg-keeper-backup dump --dir DIR [--verify] [--tables N] [--schema keeper] [--keep 14] [--image postgres:17] [--docker PATH] [--copy] [--hosts FILE]\n       \
pg-keeper-backup restore-test --file DUMP [--schema keeper] [--tables N] [--image postgres:17]\n\
The connection comes from the libpq environment variables (see docs/keeper-backup.md).";

struct Opts {
    dir: Option<PathBuf>,
    file: Option<PathBuf>,
    schema: String,
    keep: usize,
    tables: Option<usize>,
    image: String,
    verify: bool,
    docker: String,
    /// Copy the dump to the other hosts; only the systemd unit asks for it.
    copy: bool,
    hosts: Option<PathBuf>,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        dir: None,
        file: None,
        schema: "keeper".into(),
        keep: KEEP,
        tables: None,
        image: "postgres:17".into(),
        verify: false,
        docker: "docker".into(),
        copy: false,
        hosts: None,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--verify" => {
                o.verify = true;
                continue;
            }
            "--copy" => {
                o.copy = true;
                continue;
            }
            _ => {}
        }
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let number = |v: &str| {
            v.parse::<usize>()
                .map_err(|_| format!("{flag}: not a number"))
        };
        match flag.as_str() {
            "--dir" => o.dir = Some(value.into()),
            "--file" => o.file = Some(value.into()),
            "--schema" => o.schema = value.clone(),
            "--docker" => o.docker = value.clone(),
            "--hosts" => o.hosts = Some(value.into()),
            "--image" => o.image = value.clone(),
            "--keep" => o.keep = number(value)?.max(1),
            "--tables" => o.tables = Some(number(value)?),
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    Ok(o)
}

fn run() -> Result<String, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    let o = parse(rest)?;
    let pg = Docker {
        program: o.docker.clone(),
        image: o.image.clone(),
    };
    match cmd.as_str() {
        "dump" => {
            let dir = o.dir.ok_or("dump needs --dir")?;
            ensure_private_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let _lock = match lock_private(&dir.join(LOCK_NAME), Duration::from_secs(60)) {
                Err(LockError::Timeout) => return Ok("another backup run is active".into()),
                lock => lock.map_err(|e| format!("run lock: {e}"))?,
            };
            let verify = o.verify.then_some(Verify {
                tables: o.tables,
                min_seq: names::MIN_SEQ,
            });
            let registry = o
                .copy
                .then(|| o.hosts.unwrap_or_else(copy::default_registry));
            let (now, to) = (names::now_secs(), registry.as_deref().map(|r| (r, o.keep)));
            let entry = publish_dump(&pg, &dir, &o.schema, now, verify.as_ref(), to)?;
            // Copies come before any pruning, so that a pruning error never stops one.
            let copies = if let Some(registry) = registry.filter(|_| entry.verified == "yes") {
                let copies = copy::to_hosts(&registry, &dir, &entry);
                Some(copies.map_err(|e| format!("ledger: {e}; copies not recorded"))?)
            } else {
                None
            };
            let pruned = prune_dumps(&dir, &entry, o.keep);
            if let Some(copies) = &copies {
                copy::prune_hosts(copies, &entry.file, o.keep);
            }
            let pruned = pruned.map_err(|e| format!("pruning {}: {e}", dir.display()))?;
            let mut report = format!("{}\npruned {}", entry.line(), pruned.len());
            if let Some(copies) = copies {
                report = format!("{report}\n{}", copies.line);
            }
            Ok(report)
        }
        "restore-test" => {
            let file = o.file.ok_or("restore-test needs --file")?;
            let r = restore_test(&pg, &file, &o.schema, o.tables, names::MIN_SEQ)?;
            Ok(format!("restore ok: seq {} tables {}", r.seq, r.tables))
        }
        _ => Err(USAGE.into()),
    }
}

fn main() {
    match run() {
        Ok(text) => println!("{text}"),
        Err(error) => {
            eprintln!("pg-keeper-backup: {error}");
            std::process::exit(2);
        }
    }
}
