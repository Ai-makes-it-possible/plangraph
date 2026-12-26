use super::*;

const KEY: &str = "deploy/feeder/policy.toml#batch_max_items";
const SOURCE: &str =
    "# Keep this comment\nbatch_max_items = 6 # and this one\nopen_pr_bound = 20\n";
const LINK: &str = "https://forge.example.invalid/owner/repo/pull/1";

#[derive(Default)]
struct Fixture {
    pulled: BTreeMap<i64, Pull>,
    edits: Vec<(i64, String)>,
    closed: Vec<i64>,
    discarded: Vec<i64>,
    active: String,
}

impl Forge for Fixture {
    fn find(&mut self, seq: i64) -> Result<Option<Pull>, String> {
        Ok(self.pulled.get(&seq).cloned())
    }

    fn propose(&mut self, seq: i64, edit: &Revision) -> Result<Proposal, String> {
        let target = policy::target(&edit.key)?;
        let source = if self.active.is_empty() {
            SOURCE
        } else {
            &self.active
        };
        let changed = target.change(source, edit.before, edit.value)?;
        self.edits.push((seq, changed));
        let pull = Pull {
            number: seq as u64,
            link: LINK.into(),
            state: PullState::Open,
        };
        self.pulled.insert(seq, pull.clone());
        Ok(Proposal::Opened(pull))
    }

    fn close(&mut self, pull: &Pull) -> Result<(), String> {
        self.pulled.get_mut(&(pull.number as i64)).unwrap().state = PullState::Closed;
        self.closed.push(pull.number as i64);
        Ok(())
    }

    fn discard(&mut self, seq: i64, _: &Revision) -> Result<BranchCleanup, String> {
        self.discarded.push(seq);
        Ok(BranchCleanup::Gone)
    }

    fn configured(&mut self, key: &str) -> Result<Option<u64>, String> {
        policy::target(key)?.current(if self.active.is_empty() {
            SOURCE
        } else {
            &self.active
        })
    }
}

/// A kept request makes one one-line proposal, and its undo closes it before merge.
#[test]
fn a_settings_wish_opens_one_proposal_and_undo_closes_it() {
    let mut forge = Fixture::default();
    let mut retired = BTreeSet::new();
    let edit = Revision {
        key: KEY.into(),
        before: 6,
        value: 3,
    };
    assert_eq!(placing(&mut forge, 12, &edit).unwrap()["link"], LINK);
    assert_eq!(placing(&mut forge, 12, &edit).unwrap()["state"], "waiting");
    assert_eq!(forge.edits, [(12, SOURCE.replacen(" = 6", " = 3", 1))]);
    assert_eq!(
        withdraw(&mut forge, 13, 12, &edit, &mut retired).unwrap()["state"],
        "undone"
    );
    assert_eq!(
        withdraw(&mut forge, 13, 12, &edit, &mut retired).unwrap()["state"],
        "undone"
    );
    assert_eq!(forge.closed, [12]);
}

/// After merge, undo proposes the inverse line, once.
#[test]
fn undo_after_merge_proposes_the_inverse_change() {
    let mut forge = Fixture::default();
    let mut retired = BTreeSet::new();
    let edit = Revision {
        key: KEY.into(),
        before: 6,
        value: 3,
    };
    placing(&mut forge, 12, &edit).unwrap();
    forge.pulled.get_mut(&12).unwrap().state = PullState::Merged;
    forge.active = SOURCE.replacen(" = 6", " = 3", 1);
    let undone = withdraw(&mut forge, 13, 12, &edit, &mut retired).unwrap();
    assert_eq!(undone["state"], "waiting");
    assert_eq!(undone["target"], 6);
    assert_eq!(
        withdraw(&mut forge, 13, 12, &edit, &mut retired).unwrap(),
        undone
    );
    assert_eq!(forge.edits[1], (13, SOURCE.into()));
}

/// One accepted wish in the Keeper chain for the batch size.
fn wish(seq: i64, replaces: i64, value: Option<u64>) -> Row<Wish> {
    Row {
        seq,
        key: KEY.into(),
        to: "owner-log".into(),
        delivery: "unconfirmed".into(),
        body: Wish {
            v: 1,
            kind: "setting".into(),
            login: "owner".into(),
            at: "test".into(),
            source: "web".into(),
            value,
            before: 6,
            replaces,
        },
    }
}

/// Exercise the ledger and the exact status attached to each head, including the undo target.
#[test]
fn reconciliation_retires_superseded_proposals_and_reads_the_undo_target() {
    let mut forge = Fixture::default();
    let mut wishes = BTreeMap::new();
    let mut retired = BTreeSet::new();
    for (seq, replaces, value) in [(12, 0, Some(3)), (13, 12, Some(4)), (14, 13, None)] {
        let head = wish(seq, replaces, value);
        wishes.insert(seq, head.clone());
        let heads = BTreeMap::from([(KEY.into(), head)]);
        let status = reconcile(&wishes, heads.clone(), &mut retired, &mut forge);
        let expected = match value {
            Some(target) => json!({"state":"waiting","seq":seq,"link":LINK,"target":target}),
            None => json!({"state":"undone","seq":seq}),
        };
        assert_eq!(status, BTreeMap::from([(KEY.into(), expected)]));
        assert_eq!(reconcile(&wishes, heads, &mut retired, &mut forge), status);
        if seq == 13 {
            assert_eq!(forge.closed, [12]);
        }
    }
    assert_eq!(forge.closed, [12, 13]);
    assert_eq!(retired, BTreeSet::from([12]));
    assert_eq!(forge.edits.len(), 2);
    assert_eq!(forge.discarded, [12, 13, 13]);
}

/// Retire a foreign branch after a successful comparison, including when undo closes its pull.
#[test]
fn reconciliation_keeps_foreign_settings_branches() {
    use std::{cell::RefCell, collections::VecDeque};

    let cases = [
        (
            Some(4),
            json!({"ahead_by": 1, "files": [{"filename": "another.toml", "status": "modified"}]}),
        ),
        (
            None,
            json!({"ahead_by": 2, "files": [{"filename": policy::FILE, "status": "modified"}]}),
        ),
    ];
    for (value, foreign) in cases {
        let branch = "codex/settings-12";
        let list = "pulls?state=all&base=main&head=owner:codex/settings-12";
        let matching = "git/matching-refs/heads/codex/settings-12";
        let compare = "compare/main...codex%2Fsettings-12";
        let refs = json!([{"ref": format!("refs/heads/{branch}")}]);
        let mut pull = json!({"state":"open","number":12,"html_url":LINK,
            "head":{"ref":branch,"repo":{"full_name":"owner/repo"}}});
        let open = json!([pull.clone()]);
        pull["state"] = json!("closed");
        let mut calls = VecDeque::from([
            (list, Ok(open)),
            ("pulls/12 -X PATCH -f state=closed", Ok(json!({}))),
            (matching, Ok(refs.clone())),
            (compare, Err("temporary forge failure".into())),
            (list, Ok(json!([pull]))),
            (matching, Ok(refs)),
            (compare, Ok(foreign)),
        ]);
        if value.is_some() {
            let next = "pulls?state=all&base=main&head=owner:codex/settings-13";
            let proposal = json!([{"state":"open","number":13,"html_url":LINK,
                "head":{"ref":"codex/settings-13","repo":{"full_name":"owner/repo"}}}]);
            calls.extend([(next, Ok(proposal.clone())), (next, Ok(proposal))]);
        }
        let calls = RefCell::new(calls);
        let mut forge = github::Github {
            repo: "owner/repo",
            request: &|args| {
                let actual = args.join(" ");
                let (expected, response) = calls
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or_else(|| panic!("unexpected forge call {actual}"));
                assert_eq!(actual, format!("repos/owner/repo/{expected}"));
                response
            },
        };
        let head = wish(13, 12, value);
        let wishes = BTreeMap::from([(12, wish(12, 0, Some(3))), (13, head.clone())]);
        let heads = BTreeMap::from([(KEY.into(), head)]);
        let mut retired = BTreeSet::new();
        let failed = reconcile(&wishes, heads.clone(), &mut retired, &mut forge);
        assert_eq!(failed[KEY]["reason"], "temporary forge failure");
        assert!(retired.is_empty());

        let done = reconcile(&wishes, heads.clone(), &mut retired, &mut forge);
        let expected = match value {
            Some(target) => json!({"state":"waiting","seq":13,"link":LINK,"target":target}),
            None => json!({"state":"undone","seq":13}),
        };
        assert_eq!(done[KEY], expected);
        assert_eq!(retired, BTreeSet::from([12]));
        assert_eq!(reconcile(&wishes, heads, &mut retired, &mut forge), done);
        assert!(calls.borrow().is_empty());
    }
}

/// An undo after a no-op cannot claim it changed the setting back on main.
#[test]
fn undo_of_an_already_configured_setting_refuses_and_discards_an_orphan() {
    let mut forge = Fixture {
        active: SOURCE.replacen(" = 6", " = 3", 1),
        ..Fixture::default()
    };
    let edit = revision(&wish(12, 0, Some(3))).unwrap();
    let status = withdraw(&mut forge, 13, 12, &edit, &mut BTreeSet::new()).unwrap();
    assert_eq!(status["state"], "refused", "{status}");
    assert_eq!(forge.discarded, [12]);
    assert!(forge.edits.is_empty());
}
