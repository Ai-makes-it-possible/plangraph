//! Use one deterministic forge branch per Keeper event and verify its patch before opening a PR.
use super::{policy, Forge, Proposal, Pull, PullState, Revision};
use crate::ci_watch::github::{authenticated_api, same_head_repository};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;

pub(super) struct Github<'a> {
    pub repo: &'a str,
    pub token: &'a str,
}

struct Content {
    blob: String,
    text: String,
}

/// A branch dedicated to the message, including an inverse change after merge.
fn branch(seq: i64) -> String {
    format!("codex/settings-{seq}")
}

/// A pull request must give its number, state and an HTTPS link.
fn pull(value: &Value) -> Result<Pull, String> {
    let link = value["html_url"]
        .as_str()
        .ok_or("the forge did not give a pull request link")?;
    if !url::Url::parse(link).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    }) {
        return Err("the forge returned an unusable pull request link".into());
    }
    let state = match value["state"].as_str() {
        Some("open") => PullState::Open,
        Some("closed") if value["merged_at"].is_string() => PullState::Merged,
        Some("closed") => PullState::Closed,
        _ => return Err("the forge did not give a pull request state".into()),
    };
    let number = value["number"]
        .as_u64()
        .filter(|number| *number > 0)
        .ok_or("the forge did not give a pull request number")?;
    Ok(Pull {
        number,
        state,
        link: link.into(),
    })
}

impl Github<'_> {
    /// One authenticated REST call below the configured repository.
    fn api(&self, path: &str, fields: &[&str]) -> Result<Value, String> {
        let endpoint = format!("repos/{}/{path}", self.repo);
        let mut args = vec![endpoint.as_str()];
        args.extend_from_slice(fields);
        authenticated_api(self.token, &args)
    }

    /// Read the source from a pinned commit or branch.
    fn content(&self, reference: &str) -> Result<Content, String> {
        let file = self.api(&format!("contents/{}?ref={reference}", policy::FILE), &[])?;
        if file["encoding"] != "base64" || file["type"] != "file" {
            return Err("the forge did not return the policy file".into());
        }
        let encoded = file["content"]
            .as_str()
            .ok_or("the forge omitted the policy contents")?;
        let encoded: String = encoded
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        let text = STANDARD
            .decode(encoded)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or("the forge returned unreadable policy contents")?;
        let blob = file["sha"]
            .as_str()
            .ok_or("the forge omitted the policy blob")?
            .into();
        Ok(Content { blob, text })
    }

    /// Return the matching branch object without interpreting request failures as absence.
    fn head_exists(&self, name: &str) -> Result<bool, String> {
        let refs = self.api(&format!("git/matching-refs/heads/{name}"), &[])?;
        let rows = refs
            .as_array()
            .ok_or("the forge did not list matching branches")?;
        Ok(rows
            .iter()
            .any(|row| row["ref"] == format!("refs/heads/{name}")))
    }

    /// Verify a resumed branch changes the intended token and has no other changed file.
    fn verify(
        &self,
        name: &str,
        edit: &Revision,
        target: &policy::Target<'_>,
    ) -> Result<(), String> {
        let encoded_name: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        let compare = self.api(&format!("compare/main...{encoded_name}"), &[])?;
        let only = compare["files"].as_array().is_some_and(|files| {
            files.len() == 1
                && files[0]["filename"] == policy::FILE
                && files[0]["status"] == "modified"
        });
        let base = compare["merge_base_commit"]["sha"]
            .as_str()
            .ok_or("the forge did not give the comparison base")?;
        let expected = target.change(&self.content(base)?.text, edit.before, edit.value)?;
        if !only || self.content(name)?.text != expected {
            return Err("the settings branch has changes outside the requested line".into());
        }
        Ok(())
    }
}

impl Forge for Github<'_> {
    /// Look up open, closed and merged proposals, so repeats cannot reopen one.
    fn find(&mut self, seq: i64) -> Result<Option<Pull>, String> {
        let (owner, _) = self
            .repo
            .split_once('/')
            .ok_or("expected a repository owner and name")?;
        let name = branch(seq);
        let response = self.api(
            &format!("pulls?state=all&base=main&head={owner}:{name}"),
            &[],
        )?;
        let pulls = response
            .as_array()
            .ok_or("the forge did not list pull requests")?;
        let mut matching = pulls
            .iter()
            .filter(|value| value["head"]["ref"] == name && same_head_repository(value, self.repo));
        let found = matching.next().map(pull).transpose()?;
        if matching.next().is_some() {
            return Err("more than one pull request names this settings event".into());
        }
        Ok(found)
    }

    /// Make an isolated one-file commit and open its pull request.
    fn propose(&mut self, seq: i64, edit: &Revision) -> Result<Proposal, String> {
        let name = branch(seq);
        let target = policy::target(&edit.key)?;
        let head = self.api("git/ref/heads/main", &[])?;
        let sha = head["object"]["sha"]
            .as_str()
            .ok_or("the forge did not name main's commit")?;
        let main = self.content(sha)?;
        if target.current(&main.text)? == edit.value {
            return Ok(Proposal::AlreadyThere);
        }
        if let Err(reason) = target.change(&main.text, edit.before, edit.value) {
            return Ok(Proposal::Refused(reason));
        }
        if !self.head_exists(&name)? {
            self.api(
                "git/refs",
                &[
                    "-X",
                    "POST",
                    "-f",
                    &format!("ref=refs/heads/{name}"),
                    "-f",
                    &format!("sha={sha}"),
                ],
            )?;
        }
        let before = self.content(&name)?;
        if target.current(&before.text)? != edit.value {
            let after = match target.change(&before.text, edit.before, edit.value) {
                Ok(after) => after,
                Err(reason) => return Ok(Proposal::Refused(reason)),
            };
            let encoded = STANDARD.encode(after);
            let message = format!("message=Change feeder setting\n\nKeeper settings event #{seq}.\n\nWriter: plangraph settings publisher");
            self.api(
                &format!("contents/{}", policy::FILE),
                &[
                    "-X",
                    "PUT",
                    "-f",
                    &format!("branch={name}"),
                    "-f",
                    &format!("sha={}", before.blob),
                    "-f",
                    &format!("content={encoded}"),
                    "-f",
                    &message,
                ],
            )?;
        }
        self.verify(&name, edit, &target)?;
        if let Some(existing) = self.find(seq)? {
            return Ok(Proposal::Opened(existing));
        }
        let title = format!(
            "title=Change feeder setting {}",
            edit.key.split_once('#').map_or("", |(_, key)| key)
        );
        let body =
            format!("body=Settings request recorded by the owner service in Keeper event #{seq}.");
        let response = self.api(
            "pulls",
            &[
                "-X",
                "POST",
                "-f",
                "base=main",
                "-f",
                &format!("head={name}"),
                "-f",
                &title,
                "-f",
                &body,
            ],
        )?;
        pull(&response).map(Proposal::Opened)
    }

    /// Close that proposal without changing its branch or the default branch.
    fn close(&mut self, pull: &Pull) -> Result<(), String> {
        self.api(
            &format!("pulls/{}", pull.number),
            &["-X", "PATCH", "-f", "state=closed"],
        )?;
        Ok(())
    }
}
