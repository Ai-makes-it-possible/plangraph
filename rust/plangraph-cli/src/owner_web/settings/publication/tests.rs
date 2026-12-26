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

    fn discard(&mut self, seq: i64, _: &Revision) -> Result<(), String> {
        self.discarded.push(seq);
        Ok(())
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
    let edit = Revision {
        key: KEY.into(),
        before: 6,
        value: 3,
    };
    assert_eq!(placing(&mut forge, 12, &edit).unwrap()["link"], LINK);
    assert_eq!(placing(&mut forge, 12, &edit).unwrap()["state"], "waiting");
    assert_eq!(forge.edits, [(12, SOURCE.replacen(" = 6", " = 3", 1))]);
    assert_eq!(
        withdraw(&mut forge, 13, 12, &edit).unwrap()["state"],
        "undone"
    );
    assert_eq!(
        withdraw(&mut forge, 13, 12, &edit).unwrap()["state"],
        "undone"
    );
    assert_eq!(forge.closed, [12]);
}

/// After merge, undo proposes the inverse line, once.
#[test]
fn undo_after_merge_proposes_the_inverse_change() {
    let mut forge = Fixture::default();
    let edit = Revision {
        key: KEY.into(),
        before: 6,
        value: 3,
    };
    placing(&mut forge, 12, &edit).unwrap();
    forge.pulled.get_mut(&12).unwrap().state = PullState::Merged;
    forge.active = SOURCE.replacen(" = 6", " = 3", 1);
    let undone = withdraw(&mut forge, 13, 12, &edit).unwrap();
    assert_eq!(undone["state"], "waiting");
    assert_eq!(undone["target"], 6);
    assert_eq!(withdraw(&mut forge, 13, 12, &edit).unwrap(), undone);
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

/// An undo after a no-op cannot claim it changed the setting back on main.
#[test]
fn undo_of_an_already_configured_setting_refuses_and_discards_an_orphan() {
    let mut forge = Fixture {
        active: SOURCE.replacen(" = 6", " = 3", 1),
        ..Fixture::default()
    };
    let edit = revision(&wish(12, 0, Some(3))).unwrap();
    let status = withdraw(&mut forge, 13, 12, &edit).unwrap();
    assert_eq!(status["state"], "refused", "{status}");
    assert_eq!(forge.discarded, [12]);
    assert!(forge.edits.is_empty());
}
