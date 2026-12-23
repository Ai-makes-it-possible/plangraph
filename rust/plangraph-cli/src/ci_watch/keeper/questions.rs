use super::{Http, Result};
use serde_json::Value;

impl Http {
    /// Every item with the parts the question report reads, and the old keys of renamed items.
    pub(crate) fn question_items(&self) -> Result<(Vec<Value>, Value)> {
        let mut response = self
            .agent
            .get(format!("{}/v1/snapshot", self.base))
            .query("fmt", "json")
            .query("blocks", "items,aliases")
            .query(
                "fields",
                "project,kind,state,owner,description,choices,created_at",
            )
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .map_err(|_| "keeper items unavailable".to_owned())?;
        // Descriptions of every item pass the default read limit of the client.
        let data: Value = response
            .body_mut()
            .with_config()
            .limit(256 << 20)
            .read_json()
            .map_err(|_| "invalid keeper snapshot".to_owned())?;
        let Value::Object(mut data) = data else {
            return Err("invalid keeper snapshot".into());
        };
        let aliases = data.remove("aliases").unwrap_or_default();
        match data.remove("items") {
            Some(Value::Array(items)) => Ok((items, aliases)),
            _ => Err("keeper snapshot missing items".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Serve one snapshot with `body` and return the request line beside what was read.
    fn read(body: &'static str) -> (Result<(Vec<Value>, Value), String>, String) {
        let directory = tempfile::tempdir().unwrap();
        let token = directory.path().join("token");
        std::fs::write(&token, "test-token").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let env = std::collections::BTreeMap::from([
            (
                "PG_URL".to_owned(),
                format!("http://{}", listener.local_addr().unwrap()),
            ),
            ("PG_TOKEN_FILE".to_owned(), token.display().to_string()),
        ]);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 2 {
                header.clear();
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            request
        });
        let answer = crate::ci_watch::keeper::http(&env)
            .unwrap()
            .question_items();
        (answer, server.join().unwrap())
    }

    #[test]
    fn the_report_reads_items_and_old_names_from_one_snapshot() {
        let (answer, request) =
            read(r#"{"items":[{"key":"demo:Q"}],"aliases":{"demo:OLD":"demo:Q"}}"#);
        let (items, aliases) = answer.unwrap();
        assert_eq!(items[0]["key"], "demo:Q");
        assert_eq!(aliases["demo:OLD"], "demo:Q");
        for wanted in ["/v1/snapshot?", "choices", "description", "created_at"] {
            assert!(request.contains(wanted), "{wanted} not in {request}");
        }
    }

    #[test]
    fn a_snapshot_that_is_no_object_is_an_error() {
        for body in ["[1]", "\"busy\"", "7", "null"] {
            assert_eq!(
                read(body).0.unwrap_err(),
                "invalid keeper snapshot",
                "{body}"
            );
        }
    }
}
