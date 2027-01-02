//! PG-ANSWER-UI: the owner's write path, T1 to T9. Its parts are in `owner_web/`.
#![cfg(unix)]

#[path = "owner_web/commands.rs"]
mod commands;
#[path = "owner_web/deliver.rs"]
mod deliver;
#[path = "owner_web/doors.rs"]
mod doors;
#[path = "owner_web/history.rs"]
mod history;
#[path = "owner_web/keeper.rs"]
mod keeper;
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "owner_web/kept.rs"]
mod kept;
#[path = "owner_web/kept_parts.rs"]
mod kept_parts;
#[path = "owner_web/lists.rs"]
mod lists;
#[path = "./owner_web/login_header.rs"]
mod login_header;
#[path = "owner_web/notes.rs"]
mod notes;
#[path = "owner_web/notice.rs"]
mod notice;
#[path = "owner_web/probe.rs"]
mod probe;
#[path = "owner_web/profiles.rs"]
mod profiles;
#[path = "owner_web/repeats.rs"]
mod repeats;
#[path = "owner_web/replies.rs"]
mod replies;
#[path = "owner_web/saves.rs"]
mod saves;
#[path = "owner_web/settings.rs"]
mod settings;
#[path = "owner_web/shown.rs"]
mod shown;
#[path = "owner_web/stub.rs"]
mod stub;
#[path = "owner_web/support.rs"]
mod support;
#[path = "owner_web/taken.rs"]
mod taken;
#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;
#[path = "owner_web/unreadable.rs"]
mod unreadable;
#[path = "owner_web/words.rs"]
mod words;
