use super::*;
use std::{fs, io::Cursor, os::unix::fs::PermissionsExt};

fn baseline(commit: &str) -> Vec<u8> {
    format!(
        r#"{{"type":"Project","data":{{"slug":"plangraph"}}}}
{{"baseline":{{"snapshot_commit_id":"{commit}","resume_cursor":"fixture"}}}}
"#
    )
    .into_bytes()
}

#[test]
fn publish_requires_the_terminal_commit_and_preserves_the_previous_copy() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("state");
    // All inputs and the storage budget are fixtures, including the clock.
    let publish = |bytes: Vec<u8>, now| {
        pull(
            &dir,
            || now,
            |_, _| Ok(MAX_BYTES),
            || Ok(Cursor::new(bytes)),
        )
    };
    assert_eq!(publish(baseline("first"), 10).unwrap().commit, "first");
    let path = dir.join(FILE);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let saved = fs::read(&path).unwrap();
    assert!(matches!(
        publish(b"{\"type\":\"Project\",\"data\":{}}\n".to_vec(), 20),
        Err(CopyError::Incomplete)
    ));
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert!(matches!(
        pull(
            &dir,
            || 21,
            |_, _| Ok(1),
            || Ok(Cursor::new(baseline("large")))
        ),
        Err(CopyError::SizeLimit { .. })
    ));
    assert_eq!(fs::read(&path).unwrap(), saved);
    let recovered = "hb1.01ARZ3NDEKTSV4RRFFQ69G5FAV.1.01ARZ3NDEKTSV4RRFFQ69G5FAV";
    let refreshed = publish(baseline(recovered), 22).unwrap();
    assert_eq!(refreshed.commit, recovered);
    assert_eq!(doctor(&dir).unwrap().unwrap().age(25), 3);
}

#[test]
fn the_copy_reserves_a_fixed_floor_not_a_quarter_of_the_disk() {
    const GB: u64 = 1 << 30;
    assert!(room(246 * GB, 57 * GB, None, MAX_HEADER + 1).is_ok());
    assert!(matches!(
        room(246 * GB, 4 * GB, None, MAX_HEADER + 1),
        Err(CopyError::DiskFloor { .. })
    ));
    // A small disk reserves a tenth of its size.
    assert!(room(20 * GB, 3 * GB, None, MAX_HEADER + 1).is_ok());
    assert!(matches!(
        room(20 * GB, 2 * GB, None, MAX_HEADER + 1),
        Err(CopyError::DiskFloor { .. })
    ));
}

#[test]
fn rejects_records_after_the_terminal_marker() {
    let temp = tempfile::tempdir().unwrap();
    let mut data = baseline("finished");
    data.extend_from_slice(b"{\"type\":\"Project\",\"data\":{}}\n");
    assert!(matches!(
        pull(
            temp.path(),
            || 1,
            |_, _| Ok(MAX_BYTES),
            || Ok(Cursor::new(data))
        ),
        Err(CopyError::Invalid)
    ));
    assert!(!temp.path().join(FILE).exists());
}

/// A full disk names what is free and what reserve plus copy need.
#[test]
fn disk_floor_names_free_and_needed_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let floor = NonZeroU64::new(u64::MAX - 10);
    let Err(error) = available(temp.path(), floor, 4) else {
        panic!("an impossible floor must refuse");
    };
    let needed = u64::MAX - 6;
    assert!(error.to_string().starts_with("DiskFloor { free_bytes: "));
    assert!(error
        .to_string()
        .ends_with(&format!("needed_bytes: {needed} }}")));
    assert!(matches!(available(temp.path(), NonZeroU64::new(1), 1), Ok(room) if room > 0));
}

/// A copy that outgrows the room above the reserve is a disk refusal, not a size limit.
#[test]
fn a_copy_larger_than_the_free_room_names_the_disk_figures() {
    let temp = tempfile::tempdir().unwrap();
    let room = MAX_HEADER + 1;
    let capacity = |_: &Path, need: u64| {
        (need <= room).then_some(room).ok_or(CopyError::DiskFloor {
            free_bytes: room,
            needed_bytes: need,
        })
    };
    let result = pull(
        temp.path(),
        || 1,
        capacity,
        || Ok(Cursor::new(baseline("large"))),
    );
    assert!(matches!(
        result,
        Err(CopyError::DiskFloor { needed_bytes, .. }) if needed_bytes == MAX_HEADER + 2
    ));
}

/// Room freed while the body arrives is used instead of refusing with the old figure.
#[test]
fn room_freed_during_the_download_lets_the_pull_finish() {
    let temp = tempfile::tempdir().unwrap();
    let asked = std::cell::Cell::new(0);
    let capacity = |_: &Path, _: u64| {
        asked.set(asked.get() + 1);
        Ok(if asked.get() == 1 {
            MAX_HEADER + 1
        } else {
            MAX_BYTES
        })
    };
    let result = pull(
        temp.path(),
        || 1,
        capacity,
        || Ok(Cursor::new(baseline("freed"))),
    );
    assert_eq!(result.unwrap().commit, "freed");
}

/// A fallback can only serve the graph that produced the copy.
#[test]
fn central_copy_is_unavailable_to_other_graphs() {
    use crate::io::Memory;
    use std::net::TcpListener;
    use std::time::Duration;

    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("state");
    pull(
        &directory,
        || 1,
        |_, _| Ok(MAX_BYTES),
        || Ok(Cursor::new(baseline("central-copy"))),
    )
    .unwrap();
    let token = temp.path().join("token");
    atomic_write_private(&token, b"fixture-token").unwrap();
    let terms = temp.path().join("terms");
    atomic_write_private(&terms, b"fixture-private-term\n").unwrap();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let base = format!("http://{}/graphs", listener.local_addr().unwrap());
    let timeout = Duration::from_millis(100);
    let central = Http::new(&format!("{base}/plangraph"), &token, timeout).unwrap();
    let writer = Http::new_writer(
        &format!("{base}/plangraph-writers"),
        &token,
        &terms,
        timeout,
    )
    .unwrap();
    let other = Http::new(&format!("{base}/fixture"), &token, timeout).unwrap();
    for transport in [writer, other] {
        let mut reader = Memory::new(transport);
        reader.set_local_copy(directory.clone(), 2);
        assert!(matches!(reader.recall("global"), Err(Error::Outage)));
    }
    let mut reader = Memory::new(central);
    reader.set_local_copy(directory, 2);
    let recall = reader.recall("global").unwrap();
    assert_eq!(recall.graph_commit, "central-copy");
    assert!(recall.stale);
}

#[test]
fn killing_a_pull_leaves_the_previous_commit_readable() {
    use std::process::{Command, Stdio};

    let temp = tempfile::tempdir().unwrap();
    pull(
        temp.path(),
        || 1,
        |_, _| Ok(MAX_BYTES),
        || Ok(Cursor::new(baseline("previous"))),
    )
    .unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "local_copy::tests::killed_pull_worker",
            "--nocapture",
        ])
        .env("OG_MEMORY_KILL_TEST_STATE", temp.path())
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    assert!(output
        .lines()
        .any(|line| line.unwrap() == "snapshot download in progress"));
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert_eq!(doctor(temp.path()).unwrap().unwrap().commit, "previous");
    assert_eq!(
        load(temp.path(), "global", 2).unwrap().0.graph_commit,
        "previous"
    );
}

#[test]
fn killed_pull_worker() {
    let Some(directory) = std::env::var_os("OG_MEMORY_KILL_TEST_STATE") else {
        return;
    };
    struct Paused(Cursor<&'static [u8]>);
    impl Read for Paused {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(output)?;
            if n == 0 {
                use std::io::Write;
                println!("snapshot download in progress");
                io::stdout().flush()?;
                // The parent keeps the pipe open until it kills this process.
                io::stdin().read_exact(&mut [0u8; 1])?;
            }
            Ok(n)
        }
    }
    let _ = pull(
        Path::new(&directory),
        || 2,
        |_, _| Ok(MAX_BYTES),
        || Ok(Paused(Cursor::new(b"{\"type\":\"Project\",\"data\":{}}\n"))),
    );
    panic!("snapshot pull exited before the fixture killed it");
}

/// The central copy leaves out a held row the same way the live read does.
#[test]
fn local_copy_uses_the_same_key_only_quarantine() {
    let secret = format!("{}{}", "sk-", "privatevalue123");
    let row = |kind: &str, slug: &str, content: &str| {
        serde_json::json!({"type":"MemoryRecord","data":{"project":"plangraph","kind":kind,
            "slug":slug,"content":content,"version":1,"sourceType":"file",
            "sourcePath":"notes.md","sourceHash":"h1","actor":"builder","relationsJson":"[]"}})
    };
    let state = |kind: &str, slug: &str| {
        let receipt = serde_json::json!({"graph_commit_id":"released","created_at":1,
            "graph_manifest_version":1});
        serde_json::json!({"type":"MemorySavedState","data":{"project":"plangraph","kind":kind,
            "slug":slug,"receiptJson":receipt.to_string(),"superseded":false}})
    };
    let text = String::from_utf8(baseline("copy-held")).unwrap();
    let (project, marker) = text.split_once('\n').unwrap();
    let mut bytes = format!("{project}\n");
    for line in [
        row("Rule", "leaked", &secret),
        state("Rule", "leaked"),
        row("Rule", "good", "Good."),
        state("Rule", "good"),
    ] {
        bytes += &format!("{line}\n");
    }
    bytes += marker;
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("state");
    pull(
        &directory,
        || 1,
        |_, _| Ok(MAX_BYTES),
        || Ok(Cursor::new(bytes.clone().into_bytes())),
    )
    .unwrap();
    let (snapshot, _) = load(&directory, "plangraph", 2).unwrap();
    let slugs: Vec<_> = snapshot
        .facts
        .iter()
        .map(|f| f.envelope.slug.as_str())
        .collect();
    assert_eq!(slugs, ["good"]);
    let held: Vec<_> = snapshot.held.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(held, ["Rule/leaked"]);
}
