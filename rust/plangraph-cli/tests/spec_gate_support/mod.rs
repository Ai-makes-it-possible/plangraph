//! A Git repository whose main holds complete spec packets, and a loopback Keeper.
#![allow(dead_code)]
use pg_worker_core::git_test_support;
use plangraph_cli::keeper_policy::project_spec_gate::Tree;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    path::Path,
};

/// Serve JSON POST bodies from `answer` on a loopback URL; an error becomes a 409 refusal.
pub fn keeper(answer: impl Fn(Value) -> Result<Value, String> + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut length = 0;
            for header in reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
            {
                if let Some(value) = header.strip_prefix("Content-Length: ") {
                    length = value.parse::<usize>().unwrap();
                }
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            let (status, reply) = match answer(serde_json::from_slice(&request).unwrap()) {
                Ok(reply) => ("200 OK", reply.to_string()),
                Err(error) => ("409 Conflict", json!({ "msg": error }).to_string()),
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    url
}

pub struct Repo(pub tempfile::TempDir);

impl Repo {
    pub fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-qb", "main"]);
        repo.git(&["commit", "--allow-empty", "-qm", "root"]);
        repo
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    pub fn git(&self, args: &[&str]) -> String {
        let output = git_test_support::command(self.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    pub fn tree(&self) -> Tree {
        Tree::read(self.path(), "main").unwrap()
    }

    /// Land the code of `paths`, then a packet based on that commit.
    pub fn spec(&self, id: &str, paths: &[&str]) {
        for path in paths {
            if !self.path().join(path).exists() {
                self.write(path, path);
            }
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", "code"]);
        let base = self.git(&["rev-parse", "HEAD"]);
        let card = json!({"project":"plangraph","cards":{(id):{"write_set":paths,"read_set":[]}}})
            .to_string();
        let rows = "path\tdisposition\trequired\trow IDs\tlabel\n";
        let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
        self.write(&format!("docs/specs/{id}.card.yaml"), &card);
        self.write(&format!("docs/specs/{id}.tree.tsv"), rows);
        self.write(
            &format!("docs/specs/{id}.md"),
            &format!(
                "# {id}\n\n- base commit. {base}\n- card SHA-256. {}\n- tree SHA-256. {}\n\nDesign of {id}.\n",
                digest(&card),
                digest(rows)
            ),
        );
        self.commit(&format!("spec {id}"));
    }
}
