//! The lift list of a question, as the keeper holds it: the state shows it, and an answer is
//! saved only with the hash of the list in effect. The page holds no list of its own.
use super::requests::{changed, Session};
use super::store::Reply;
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// What a keeper answers for a verb it does not serve: an older one, or one without `lift`.
const NO_ROUTE: &str = "not_found: no route ";
/// The keeper's refusal of an answer whose list is not in effect.
const LIST_CHANGED: &str = "list_changed: ";

/// Send one message. An answer that carries a list hash, the one of the question `lift`, goes
/// to `lift-answer`, which checks the list and appends in one transaction; a keeper without
/// that verb stores nothing.
pub(super) fn post(
    keeper: &Keeper,
    lift: Option<&Value>,
    message: &Value,
    limit: Option<Duration>,
) -> Result<Value, Failure> {
    match lift {
        Some(_) => keeper.post("lift-answer", &json!({ "message": message }), limit),
        None => keeper.post("post_message", message, limit),
    }
}

/// The reply to a write that the keeper refused. One that cannot take the shown list is answered
/// like a changed question.
pub(super) fn refusal(lift: Option<&Value>, reason: String) -> Reply {
    match lift {
        Some(item) if reason.starts_with(NO_ROUTE) || reason.starts_with(LIST_CHANGED) => {
            changed(item)
        }
        _ => Failure::Refused(reason).into(),
    }
}

impl Session<'_> {
    /// The lists of all questions or of one; `None` from a keeper that does not know the verb.
    fn lists(&self, question: Option<&str>) -> Result<Option<Vec<Value>>, Failure> {
        let query: Vec<_> = question.map(|key| ("key", key)).into_iter().collect();
        match self.get("lift_list", &query) {
            Ok(mut reply) => match reply["lists"].take() {
                Value::Array(lists) => Ok(Some(lists)),
                _ => Err(Failure::Transport("the keeper returned no lists".into())),
            },
            Err(Failure::Refused(reason)) if reason.starts_with(NO_ROUTE) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    /// Add `lists`, by question key, when there is one.
    pub(super) fn show_lists(&self, state: &mut Value) -> Result<(), Failure> {
        let lists: Map<String, Value> = self
            .lists(None)?
            .into_iter()
            .flatten()
            .filter_map(|mut list| {
                let key = list.as_object_mut()?.remove("key")?.as_str()?.to_owned();
                Some((key, list))
            })
            .collect();
        if !lists.is_empty() {
            state["lists"] = json!(lists);
        }
        Ok(())
    }

    /// An answer is saved only with the hash of the list in effect, and without one when there
    /// is none; otherwise the question has changed.
    pub(super) fn check_list(&self, item: &Value, shown: Option<&str>) -> Result<(), Reply> {
        let lists = self.lists(item["key"].as_str())?.unwrap_or_default();
        let current = lists.first().and_then(|list| list["sha256"].as_str());
        if current == shown {
            Ok(())
        } else {
            Err(changed(item))
        }
    }
}
