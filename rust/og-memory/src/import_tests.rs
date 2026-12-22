use super::*;
use crate::io::MockTransport;

fn caps() -> Capabilities {
    Capabilities::from_schema(include_str!("../tests/fixtures/memory.pg"))
}
fn plan(actor: &str) -> Plan<'_> {
    Plan {
        project: "plangraph",
        actor,
        source_prefix: "-srv-code-plangraph",
    }
}
fn mem(claude_type: &str, body: &str) -> Vec<u8> {
    format!("---\nname: n\ndescription: d\nmetadata:\n  type: {claude_type}\n---\n\n{body}\n")
        .into_bytes()
}
fn files(list: &[(&str, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
    list.iter()
        .map(|(n, b)| (n.to_string(), b.clone()))
        .collect()
}
fn run(
    m: &mut Memory<MockTransport>,
    actor: &str,
    input: &[(String, Vec<u8>)],
    dry: bool,
) -> Vec<Entry> {
    let c = caps();
    let p = plan(actor);
    let candidates = prepare(&c, &p, input);
    apply(m, &c, &p, candidates, dry)
}
fn statuses(entries: &[Entry]) -> Vec<Status> {
    entries.iter().map(|e| e.status).collect()
}

#[test]
fn import_verifies_then_repeat_is_duplicate_without_writes() {
    let mut m = Memory::new(MockTransport::default());
    let input = files(&[
        ("user-pref.md", mem("user", "Terse output.")),
        ("rule-one.md", mem("feedback", "Never force push.")),
        ("decision.md", mem("project", "Rust only.")),
        ("pointer.md", mem("reference", "Docs live in docs/.")),
    ]);
    let first = run(&mut m, "importer@a", &input, false);
    assert_eq!(statuses(&first), [Status::Verified; 4]);
    assert!(first.iter().all(|e| e.receipt.is_some()));
    let writes = m.transport.writes;
    let again = run(&mut m, "importer@b", &input, false);
    assert_eq!(statuses(&again), [Status::Duplicate; 4]);
    assert_eq!(m.transport.writes, writes);
    let kinds: Vec<_> = m
        .transport
        .facts
        .iter()
        .map(|f| f.envelope.kind.as_str())
        .collect();
    assert_eq!(kinds, ["Preference", "Rule", "Decision", "Convention"]);
    let fact = &m.transport.facts[0].envelope;
    assert_eq!(fact.source.path, "-srv-code-plangraph:user-pref.md");
    assert_eq!(fact.source.r#type, SOURCE_TYPE);
    assert_eq!(fact.content.as_bytes(), mem("user", "Terse output."));
}
#[test]
fn changed_file_from_same_actor_supersedes_and_other_actor_conflicts() {
    let mut m = Memory::new(MockTransport::default());
    run(
        &mut m,
        "importer@a",
        &files(&[("fact.md", mem("feedback", "v1"))]),
        false,
    );
    let changed = files(&[("fact.md", mem("feedback", "v2"))]);
    let other = run(&mut m, "importer@b", &changed, false);
    assert_eq!(statuses(&other), [Status::Blocked]);
    assert_eq!(other[0].reason.as_deref(), Some(CONFLICT));
    assert!(!other[0].transport_failure());
    let same = run(&mut m, "importer@a", &changed, false);
    assert_eq!(statuses(&same), [Status::Verified]);
    assert!(same[0].supersedes);
    let recall = m.recall("plangraph").unwrap();
    assert_eq!((recall.saved.len(), recall.superseded.len()), (1, 1));
    assert!(recall.saved[0].content.contains("v2"));
}
#[test]
fn secrets_are_refused_before_upload_and_never_enter_the_manifest() {
    let mut m = Memory::new(MockTransport::default());
    let secret = format!("{}{}", "sk-", "privatevalue123");
    let input = files(&[("leak.md", mem("user", &format!("key {secret}")))]);
    let entries = run(&mut m, "importer@a", &input, false);
    assert_eq!(statuses(&entries), [Status::Blocked]);
    assert_eq!(entries[0].reason.as_deref(), Some("RefusedSecret"));
    assert_eq!(entries[0].slug, None);
    assert_eq!(m.transport.writes, 0);
    let manifest = serde_json::to_string(&entries).unwrap();
    assert!(!manifest.contains(&secret));
    let named = files(&[(&format!("{secret}.md"), mem("user", "x"))]);
    let entries = run(&mut m, "importer@a", &named, true);
    assert_eq!(entries[0].file, "<redacted-name>");
    assert!(!serde_json::to_string(&entries)
        .unwrap()
        .contains("privatevalue"));
}
#[test]
fn malformed_files_and_batch_duplicates_are_retained_blocked_with_reasons() {
    let mut m = Memory::new(MockTransport::default());
    let input = files(&[
        ("bad.md", b"no frontmatter".to_vec()),
        ("Same.md", mem("user", "one")),
        ("same.md", mem("user", "two")),
        ("twin.md", mem("user", "one")),
        ("Twin.md", mem("user", "one")),
    ]);
    let entries = run(&mut m, "importer@a", &input, false);
    assert_eq!(entries.len(), input.len(), "every input is accounted for");
    assert_eq!(entries[0].reason.as_deref(), Some("MissingFrontmatter"));
    assert_eq!(entries[0].status, Status::Blocked);
    assert_eq!(entries[2].reason.as_deref(), Some(BATCH_DUPLICATE));
    assert_eq!(entries[4].status, Status::Duplicate);
    assert!(entries.iter().all(|e| !e.transport_failure()));
}
#[test]
fn a_blocked_file_does_not_make_a_later_twin_a_duplicate() {
    let mut m = Memory::new(MockTransport::default());
    let secret = format!("{}{}", "sk-", "privatevalue123");
    let blocked = mem("user", &format!("key {secret}"));
    let input = files(&[("Leak.md", blocked.clone()), ("leak.md", blocked)]);
    let entries = run(&mut m, "importer@a", &input, false);
    assert_eq!(statuses(&entries), [Status::Blocked, Status::Blocked]);
    assert!(entries
        .iter()
        .all(|e| e.reason.as_deref() == Some("RefusedSecret")));
    assert_eq!(m.transport.writes, 0);
}
#[test]
fn unicode_and_long_bodies_import_whole() {
    let mut m = Memory::new(MockTransport::default());
    let long = "ä".repeat(60_000);
    let input = files(&[
        ("Grüße.md", mem("project", &long)),
        ("日本.md", mem("user", "✓")),
    ]);
    let entries = run(&mut m, "importer@a", &input, false);
    assert_eq!(statuses(&entries), [Status::Verified; 2]);
    assert!(m.transport.facts[0].envelope.content.contains(&long));
}
#[test]
fn outage_blocks_every_ready_input_as_a_transport_failure() {
    let mut m = Memory::new(MockTransport::default());
    m.transport.outage = true;
    let input = files(&[("a.md", mem("user", "a")), ("bad.md", b"x".to_vec())]);
    let entries = run(&mut m, "importer@a", &input, false);
    assert_eq!(entries[0].reason.as_deref(), Some("Outage"));
    assert!(entries[0].transport_failure());
    assert!(!entries[1].transport_failure());
}
#[test]
fn dry_run_and_offline_write_nothing() {
    let mut m = Memory::new(MockTransport::default());
    let input = files(&[("a.md", mem("user", "a"))]);
    assert_eq!(
        statuses(&run(&mut m, "importer@a", &input, true)),
        [Status::WouldWrite]
    );
    assert_eq!(m.transport.writes, 0);
    let c = caps();
    let p = plan("importer@a");
    let entries = offline(prepare(&c, &p, &input));
    assert_eq!(statuses(&entries), [Status::WouldWrite]);
}

/// Answers every read with a transport failure and names the status behind it.
struct Down;
impl crate::io::Transport for Down {
    fn failure_detail(&self) -> Option<String> {
        Some("http=500".into())
    }
    fn read(&mut self, _: &str) -> Result<crate::io::Snapshot, crate::io::Error> {
        Err(crate::io::Error::Outage)
    }
    fn commit(
        &mut self,
        _: &crate::Validated,
        _: &str,
    ) -> Result<crate::io::Receipt, crate::io::Error> {
        Err(crate::io::Error::Outage)
    }
}

/// Rejects the write and then reads back cleanly, which forgets the last failure.
#[derive(Default)]
struct Rejecting(std::cell::RefCell<Option<String>>, bool, u32);
impl crate::io::Transport for Rejecting {
    fn failure_detail(&self) -> Option<String> {
        self.0.borrow().clone()
    }
    fn keep_failure(&self, detail: Option<String>) {
        self.0.replace(detail);
    }
    fn read(&mut self, _: &str) -> Result<crate::io::Snapshot, crate::io::Error> {
        self.0.replace(None);
        if self.1 && self.2 > 0 {
            self.0.replace(Some("http=503".into()));
            return Err(crate::io::Error::Outage);
        }
        Ok(crate::io::Snapshot {
            graph_commit: "head".into(),
            facts: vec![],
        })
    }
    fn commit(
        &mut self,
        _: &crate::Validated,
        _: &str,
    ) -> Result<crate::io::Receipt, crate::io::Error> {
        self.2 += 1;
        self.0.replace(Some("http=400".into()));
        Err(crate::io::Error::Unknown)
    }
}

/// A rejected write keeps its status although the read-back succeeded.
#[test]
fn a_rejected_write_names_its_status_after_the_read_back() {
    let c = caps();
    let p = plan("claude-auto-memory@h");
    let input = files(&[("a.md", mem("project", "A fact."))]);
    let candidates = prepare(&c, &p, &input);
    let entries = apply(
        &mut Memory::new(Rejecting::default()),
        &c,
        &p,
        candidates,
        false,
    );
    assert_eq!(entries[0].reason.as_deref(), Some("Unverified (http=400)"));
}

/// A read-back that fails as well keeps the status of the write.
#[test]
fn a_rejected_write_names_its_status_after_a_failed_read_back() {
    let c = caps();
    let p = plan("claude-auto-memory@h");
    let input = files(&[("a.md", mem("project", "A fact."))]);
    let candidates = prepare(&c, &p, &input);
    let unreadable = Rejecting(Default::default(), true, 0);
    let entries = apply(&mut Memory::new(unreadable), &c, &p, candidates, false);
    assert_eq!(entries[0].reason.as_deref(), Some("Outage (http=400)"));
}

/// The sync line carries what the first failed request answered.
#[test]
fn a_transport_failure_names_the_status_of_the_first_failed_input() {
    let c = caps();
    let p = plan("claude-auto-memory@h");
    let input = files(&[("a.md", mem("project", "A fact."))]);
    let candidates = prepare(&c, &p, &input);
    let entries = apply(&mut Memory::new(Down), &c, &p, candidates, false);
    let mut manifest = crate::manifest::Manifest::new("sync", "a", 1);
    manifest.projects.push(crate::manifest::ProjectReport {
        dir: "d".into(),
        project: Some("plangraph".into()),
        entries,
        excluded: vec![],
    });
    assert_eq!(manifest.first_failure(), Some("Outage (http=500)"));
}
