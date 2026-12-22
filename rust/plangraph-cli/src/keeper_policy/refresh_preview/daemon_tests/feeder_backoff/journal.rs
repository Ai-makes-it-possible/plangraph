// The feeder budget fixture: one sqlite Keeper journal, its clock, claims and routes.

const T0: i64 = 1_800_000_000;
const TABLES: [&str; 8] = [
    "CREATE TABLE principals (name TEXT PRIMARY KEY, role TEXT, projects TEXT, family TEXT, active INTEGER)",
    "CREATE TABLE items (key TEXT PRIMARY KEY, project TEXT, title TEXT, description TEXT, done_criteria TEXT, state TEXT, epoch INTEGER, claimed_by TEXT, delegate TEXT, owner TEXT, agent_id TEXT, updated_at TEXT)",
    "CREATE TABLE edges (src TEXT, dst TEXT, rel TEXT)",
    "CREATE TABLE cards (key TEXT PRIMARY KEY, outcome TEXT, write_set TEXT, updated_at TEXT)",
    "CREATE TABLE events (seq INTEGER PRIMARY KEY, ts TEXT, actor TEXT, role TEXT, model TEXT, key TEXT, type TEXT, payload TEXT, prev_hash TEXT, hash TEXT)",
    "CREATE TABLE event_audience (seq INTEGER, recipient TEXT, project TEXT)",
    "CREATE TABLE audit_log (ts TEXT, actor TEXT, role TEXT, action TEXT, key TEXT, ok INTEGER, code TEXT, msg TEXT)",
    "CREATE TABLE aliases (old_key TEXT, new_key TEXT)",
];

/// One durable Keeper database with a controllable clock and a real spec repository.
struct Journal<'py> {
    py: &'py Python,
    root: tempfile::TempDir,
    clock: Object<'py>,
    store: std::cell::RefCell<Object<'py>>,
}

impl<'py> Journal<'py> {
    fn new(py: &'py Python) -> Self {
        crate::keeper_policy::refresh_preview::python::feeder_backoff::install(py).unwrap();
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-qb", "main"]);
        commit(root.path(), "empty main");
        let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
        let clock = mock.call(&[], &[]).unwrap();
        clock
            .set("return_value", &py.json(&T0).unwrap())
            .unwrap();
        let store = Self::open(py, root.path(), &clock);
        let journal = Self {
            py,
            root,
            clock,
            store: store.into(),
        };
        for table in TABLES {
            journal.sql(table, &[]);
        }
        for (name, role) in [
            ("alpha", "worker"),
            ("beta", "worker"),
            ("router", "router"),
            ("outsider", "worker"),
        ] {
            let projects = if name == "outsider" {
                r#"["peer"]"#
            } else {
                r#"["demo"]"#
            };
            journal.sql(
                "INSERT INTO principals VALUES(?,?,?,NULL,1)",
                &[json!(name), json!(role), json!(projects)],
            );
        }
        for item in ["ONE", "TWO", "THREE"] {
            journal.sql(
                "INSERT INTO items(key,project,title,description,done_criteria,state,epoch) VALUES(?,'demo',?,'work','done','open',0)",
                &[json!(format!("demo:{item}")), json!(item)],
            );
        }
        journal
    }

    /// Open the same database file as a restarted Keeper would.
    fn open(py: &'py Python, root: &Path, clock: &Object<'py>) -> Object<'py> {
        let sqlite = py.module("sqlite3").unwrap();
        let path = py.text(root.join("keeper.db").to_str().unwrap()).unwrap();
        let none = py.json(&Value::Null).unwrap();
        let conn = sqlite
            .attr("connect")
            .unwrap()
            .call(&[&path], &[("isolation_level", &none)])
            .unwrap();
        conn.set("row_factory", &sqlite.attr("Row").unwrap())
            .unwrap();
        let adapter = py
            .module("plangraph.keeper.evidence_git")
            .unwrap()
            .method("GitAdapter", &[&py.json(&json!({"demo":root})).unwrap()])
            .unwrap();
        let ctx = py
            .module("types")
            .unwrap()
            .method("SimpleNamespace", &[])
            .unwrap();
        ctx.set("git", &adapter).unwrap();
        py.module("plangraph.keeper.store")
            .unwrap()
            .attr("Store")
            .unwrap()
            .call(
                &[&conn],
                &[
                    ("clock", clock),
                    ("verifiers", &py.dict().unwrap()),
                    ("ctx", &ctx),
                ],
            )
            .unwrap()
    }

    fn reopen(&self) {
        let conn = self.store.borrow().attr("conn").unwrap();
        conn.method("close", &[]).unwrap();
        let store = Self::open(self.py, self.root.path(), &self.clock);
        *self.store.borrow_mut() = store;
    }

    fn at(&self, seconds: i64) {
        self.clock
            .set("return_value", &self.py.json(&(T0 + seconds)).unwrap())
            .unwrap();
    }

    fn sql(&self, statement: &str, values: &[Value]) -> Vec<Value> {
        let py = self.py;
        let args: Vec<_> = values.iter().map(|value| py.json(value).unwrap()).collect();
        let args = py.arguments(&args.iter().collect::<Vec<_>>()).unwrap();
        let cursor = self
            .store
            .borrow()
            .attr("conn")
            .unwrap()
            .method("execute", &[&py.text(statement).unwrap(), &args])
            .unwrap();
        let builtins = py.module("builtins").unwrap();
        let rows = builtins
            .method("map", &[&builtins.attr("dict").unwrap(), &cursor])
            .unwrap();
        builtins
            .method("list", &[&rows])
            .unwrap()
            .decode_json()
            .unwrap()
    }

    /// Give `who` the live claim of an item and return the new epoch.
    fn claim(&self, key: &str, who: &str) -> u64 {
        self.sql(
            "UPDATE items SET state='claimed', claimed_by=?, epoch=epoch+1 WHERE key=?",
            &[json!(who), json!(key)],
        );
        self.sql("SELECT epoch FROM items WHERE key=?", &[json!(key)])[0]["epoch"]
            .as_u64()
            .unwrap()
    }

    fn release_claim(&self, key: &str) {
        self.sql(
            "UPDATE items SET state='open', claimed_by=NULL WHERE key=?",
            &[json!(key)],
        );
    }

    fn principal(&self, name: &str) -> Object<'py> {
        let py = self.py;
        let (role, projects) = match name {
            "router" => ("router", "demo"),
            "outsider" => ("worker", "peer"),
            _ => ("worker", "demo"),
        };
        py.module("plangraph.keeper.auth")
            .unwrap()
            .method(
                "Principal",
                &[
                    &py.text(name).unwrap(),
                    &py.text(role).unwrap(),
                    &py.json(&[projects]).unwrap(),
                    &py.json(&Value::Null).unwrap(),
                ],
            )
            .unwrap()
    }

    /// Call the registered POST route; a refusal returns its `code: message`.
    fn post(&self, who: &str, body: Value) -> std::result::Result<Value, String> {
        let py = self.py;
        let route = py
            .module("plangraph.keeper.api_routes")
            .unwrap()
            .attr("ROLE_CHECKED_VERBS")
            .unwrap()
            .method("__getitem__", &[&py.text("feeder_backoff").unwrap()])
            .unwrap();
        self.answer(&route, &[&self.principal(who), &py.json(&body).unwrap()], true)
    }

    /// Call the registered read route for one project.
    fn inspect(&self, who: &str) -> std::result::Result<Value, String> {
        let py = self.py;
        let route = py
            .module("plangraph.keeper.api_routes")
            .unwrap()
            .attr("READ_CALLS")
            .unwrap()
            .method("__getitem__", &[&py.text("feeder_backoff").unwrap()])
            .unwrap();
        self.answer(&route, &[&self.principal(who), &py.text("demo").unwrap()], false)
    }

    /// The read without a project filter.
    fn inspect_all(&self, who: &str) -> std::result::Result<Value, String> {
        let py = self.py;
        let route = py
            .module("plangraph.keeper.api_routes")
            .unwrap()
            .attr("READ_CALLS")
            .unwrap()
            .method("__getitem__", &[&py.text("feeder_backoff").unwrap()])
            .unwrap();
        let every = py.json(&Value::Null).unwrap();
        self.answer(&route, &[&self.principal(who), &every], false)
    }

    fn answer(
        &self,
        route: &Object<'py>,
        args: &[&Object<'py>],
        write: bool,
    ) -> std::result::Result<Value, String> {
        let store = self.store.borrow();
        let need = self.py.json(&Value::Null).unwrap();
        let mut all = vec![&*store];
        all.extend_from_slice(args);
        if write {
            all.push(&need);
        }
        match route.call_preserving_error(&all, || Ok(())).unwrap() {
            Some(reply) => Ok(reply.decode_json().unwrap()),
            None => Err(self.py.exception_summary().unwrap()),
        }
    }

    fn reserve(&self, who: &str, attempt: &str, members: &[(&str, u64)]) -> Value {
        self.post(
            who,
            json!({"op":"reserve","attempt":attempt,"host":who,"members":members_json(members)}),
        )
        .unwrap()
    }

    /// Ask for the dispatch grant of exactly these members.
    fn dispatch(
        &self,
        who: &str,
        attempt: &str,
        members: &[(&str, u64)],
    ) -> std::result::Result<Value, String> {
        self.post(
            who,
            json!({"op":"dispatch","attempt":attempt,"status":"status",
                   "members":members_json(members)}),
        )
    }

    fn settle(&self, who: &str, attempt: &str, key: &str, outcome: &str) -> Value {
        self.post(
            who,
            json!({"op":"settle","attempt":attempt,"key":key,"outcome":outcome,
                   "reason":"fixture refusal"}),
        )
        .unwrap()
    }

    /// Claim, reserve, settle and release one complete start.
    fn start(&self, who: &str, attempt: &str, key: &str, outcome: &str) -> Value {
        let epoch = self.claim(key, who);
        let reserved = self.reserve(who, attempt, &[(key, epoch)]);
        assert_eq!(reserved["granted"], true, "{attempt}: {reserved}");
        if outcome == "success" {
            assert_eq!(self.dispatch(who, attempt, &[(key, epoch)]).unwrap()["dispatch"], true);
        }
        let settled = self.settle(who, attempt, key, outcome);
        self.release_claim(key);
        settled
    }

    /// Journal rows of one event type, or of one feeder record kind.
    fn count(&self, kind: &str) -> usize {
        self.sql("SELECT type,payload FROM events", &[])
            .iter()
            .filter(|row| {
                let payload = row["payload"].as_str().unwrap_or_default();
                let payload: Value = serde_json::from_str(payload).unwrap_or_default();
                row["type"] == kind || row["type"] == "apply_revoked" && payload["kind"] == kind
            })
            .count()
    }

    /// Insert one journal row as another writer left it.
    fn event(&self, kind: &str, key: Option<&str>, payload: Value) {
        self.sql(
            "INSERT INTO events(ts,actor,role,key,type,payload,prev_hash,hash) \
             VALUES(?,'router','router',?,?,?,'','')",
            &[stamp(0), json!(key), json!(kind), json!(payload.to_string())],
        );
    }

    fn view(&self, key: &str) -> Value {
        self.inspect("alpha").unwrap()["items"][key].clone()
    }
}

fn members_json(members: &[(&str, u64)]) -> Vec<Value> {
    members
        .iter()
        .map(|(key, epoch)| json!({"key":key,"epoch":epoch}))
        .collect()
}

fn stamp(seconds: i64) -> Value {
    json!(chrono::DateTime::from_timestamp(T0 + seconds, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}
