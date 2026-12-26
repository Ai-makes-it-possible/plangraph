//! What the page knows about who is signed in: the way out, a profile per login and the projects
//! of a reader. A profile is one chain per login, in messages that no receiver reads.
use super::requests::{now, parse, shown_to_nobody, Session, Write, REPLY_RESERVE};
use super::rights::Who;
use super::store::{in_effect, note_unreadable, refuse, Body, Chains, Reply, Row, ORDER_TO};
use crate::fleet_msg::Failure;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const NAME_MAX: usize = 64;
const COLOURS: [&str; 3] = ["system", "light", "dark"];

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct ProfileBody {
    v: u8,
    kind: String,
    login: String,
    at: String,
    source: String,
    name: String,
    colours: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    /// An omitted language preserves the prior value but is a distinct request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    language_chosen: bool,
    order: Vec<String>,
    replaces: i64,
}

impl Body for ProfileBody {
    const TRACE: &'static str = "owner-profile";
    const KIND: &'static str = "profile";
    /// The key is the login.
    const KEYED: bool = true;
    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }
    fn replaces(&self) -> i64 {
        self.replaces
    }
    fn value(&self) -> Value {
        let mut value = json!({"name": self.name, "colours": self.colours, "order": self.order});
        if let Some(language) = &self.language {
            value["language"] = json!(language);
        }
        value
    }
    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileRequest {
    request_id: String,
    name: String,
    colours: String,
    language: Option<String>,
    order: Vec<String>,
    replaces: i64,
}

fn check(request: &ProfileRequest, given: &[String]) -> Result<(), &'static str> {
    let name = &request.name;
    if name.chars().count() > NAME_MAX || name.chars().any(char::is_control) {
        Err("the name is too long or holds a line break")
    } else if !COLOURS.contains(&request.colours.as_str()) {
        Err("there are no such colours")
    } else if request
        .language
        .as_deref()
        .is_some_and(|language| !is_language(language))
    {
        Err("use a language code such as en or de-DE")
    } else if !request.order.iter().all(|project| given.contains(project)) {
        Err("a project of the order is not given to you")
    } else if request.order.iter().collect::<BTreeSet<_>>().len() != request.order.len() {
        Err("a project is listed twice")
    } else {
        Ok(())
    }
}

/// A language, with an optional script and region; empty uses the page default.
fn is_language(language: &str) -> bool {
    if language.is_empty() {
        return true;
    }
    let mut parts = language.split('-');
    let Some(first) = parts.next() else {
        return false;
    };
    let alpha = |part: &str| part.bytes().all(|byte| byte.is_ascii_alphabetic());
    if !(2..=3).contains(&first.len()) || !alpha(first) {
        return false;
    }
    let mut rest = parts.next();
    if rest.is_some_and(|part| part.len() == 4 && alpha(part)) {
        rest = parts.next();
    }
    rest.is_none_or(|part| {
        (part.len() == 2 && alpha(part))
            || (part.len() == 3 && part.bytes().all(|byte| byte.is_ascii_digit()))
    }) && parts.next().is_none()
}

/// The projects given, those of the saved order first.
fn ordered(saved: &[String], given: &[String]) -> Vec<String> {
    let mut order: Vec<String> = saved.to_vec();
    order.retain(|project| given.contains(project));
    let rest = given.iter().filter(|project| !saved.contains(project));
    order.extend(rest.cloned());
    order
}

impl Session<'_> {
    /// The profile chain of the login that asks; `None` when it cannot be read in time, and the
    /// state is then given without it.
    pub(super) fn read_profile(&self) -> Option<Chains<ProfileBody>> {
        let last = self.deadline.checked_sub(REPLY_RESERVE)?;
        match in_effect::<ProfileBody>(self.keeper, Some(self.login), Some(last)) {
            Ok(chains) => {
                note_unreadable(&chains.unreadable);
                Some(chains)
            }
            Err(Failure::Refused(reason) | Failure::Transport(reason)) => {
                eprintln!("owner-web: the profile was not read: {reason}");
                None
            }
        }
    }

    /// Adds to a state what belongs to who is signed in.
    pub(super) fn signed_in(
        &self,
        who: &Who,
        mut state: Reply,
        profile: Option<Chains<ProfileBody>>,
    ) -> Reply {
        if let Some(url) = &self.config.sign_out_url {
            state.1["sign_out"] = json!(url);
        }
        let given: &[String] = match who {
            Who::Owner => &[],
            Who::Reader(projects) => projects,
            Who::Other => return state,
        };
        let mut saved = Vec::new();
        let mut seq = 0;
        if let Some(mut chains) = profile {
            seq = chains.head(self.login);
            // One that cannot be read still says which number a new one replaces.
            if seq > 0 {
                let (name, colours, language) = match chains.rows.remove(self.login) {
                    Some(row) => {
                        saved = row.body.order;
                        (row.body.name, row.body.colours, row.body.language)
                    }
                    None => (String::new(), "system".into(), None),
                };
                let order: Vec<&String> = saved.iter().filter(|p| given.contains(p)).collect();
                state.1["profile"] =
                    json!({"name": name, "colours": colours, "order": order, "seq": seq});
                if let Some(language) = language {
                    state.1["profile"]["language"] = json!(language);
                }
            }
        }
        if matches!(who, Who::Reader(_)) {
            state.1["order"]["order"] = json!(ordered(&saved, given));
            // The page takes an order only with a number.
            if saved.iter().any(|project| given.contains(project)) {
                state.1["order"]["seq"] = json!(seq);
            }
            state.1["reader"] = json!({"projects": given});
        }
        state
    }

    /// Save the profile of this login; `given` are the projects it may put in an order.
    pub(super) fn save_profile(&self, given: &[String], body: &[u8]) -> Result<Reply, Reply> {
        let request: ProfileRequest = parse(body)?;
        let who = self.login;
        let path = format!("/next/api/profile#{who}");
        let id = self.id(&path, &request.request_id)?;
        check(&request, given).map_err(|reason| refuse(422, reason))?;
        let same = |row: &Row<ProfileBody>| {
            Ok(row.key == self.login
                && row.body.name == request.name
                && row.body.colours == request.colours
                && row.body.language_chosen == request.language.is_some()
                && request
                    .language
                    .as_ref()
                    .is_none_or(|language| row.body.language.as_ref() == Some(language))
                && row.body.order == request.order
                && row.body.replaces == request.replaces)
        };
        // Also a conflict names no project that is not given.
        let told = |mut reply: Reply| {
            let order = reply.1.pointer_mut("/value/order");
            if let Some(order) = order.and_then(Value::as_array_mut) {
                order.retain(|project| given.iter().any(|one| *project == *one));
            }
            shown_to_nobody(reply)
        };
        if let Some(reply) = self.repeat(&id, &same).map_err(told)? {
            return Ok(told(reply));
        }
        let write = Write {
            key: self.login,
            to: ORDER_TO,
            replaces: request.replaces,
            lift: None,
        };
        let saved = self.write(&id, write, same, |previous| {
            Ok(ProfileBody {
                v: 1,
                kind: ProfileBody::KIND.into(),
                login: self.login.into(),
                at: now(),
                source: "web".into(),
                name: request.name.clone(),
                colours: request.colours.clone(),
                language_chosen: request.language.is_some(),
                language: request
                    .language
                    .clone()
                    .or_else(|| previous.and_then(|row| row.body.language)),
                order: request.order.clone(),
                replaces: request.replaces,
            })
        });
        saved.map(told).map_err(told)
    }
}
