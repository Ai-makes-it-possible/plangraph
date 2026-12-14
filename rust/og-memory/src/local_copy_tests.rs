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
    let publish =
        |bytes: Vec<u8>, now| pull(&dir, || now, |_| Ok(MAX_BYTES), || Ok(Cursor::new(bytes)));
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
            |_| Ok(1),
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
fn rejects_records_after_the_terminal_marker() {
    let temp = tempfile::tempdir().unwrap();
    let mut data = baseline("finished");
    data.extend_from_slice(b"{\"type\":\"Project\",\"data\":{}}\n");
    assert!(matches!(
        pull(
            temp.path(),
            || 1,
            |_| Ok(MAX_BYTES),
            || Ok(Cursor::new(data))
        ),
        Err(CopyError::Invalid)
    ));
    assert!(!temp.path().join(FILE).exists());
}

#[test]
fn killing_a_pull_leaves_the_previous_commit_readable() {
    use std::process::{Command, Stdio};

    let temp = tempfile::tempdir().unwrap();
    pull(
        temp.path(),
        || 1,
        |_| Ok(MAX_BYTES),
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
        |_| Ok(MAX_BYTES),
        || Ok(Paused(Cursor::new(b"{\"type\":\"Project\",\"data\":{}}\n"))),
    );
    panic!("snapshot pull exited before the fixture killed it");
}
