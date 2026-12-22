//! PG-ANSWER-UI: the owner's write path, T1 to T9. Its parts are in `owner_web/`.
#![cfg(unix)]

#[path = "owner_web/doors.rs"]
mod doors;
#[path = "owner_web/saves.rs"]
mod saves;
#[path = "owner_web/support.rs"]
mod support;
