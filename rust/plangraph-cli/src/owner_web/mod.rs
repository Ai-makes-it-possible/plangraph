//! The owner's write path of the web interface: the service behind `/next/api/`.
//! Every write is a keeper message of the principal `owner-web`; reference: `docs/owner-web.md`.
mod history;
mod lists;
mod profile;
mod requests;
mod rights;
mod serve;
mod store;
mod test_login;

pub(crate) use rights::check_readers;
pub use serve::{bind, serve};
pub(crate) use store::{answer_head, stored_digest, ANSWER_TRACE, SENDER};
pub use store::{body_bytes, question_digest};

use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use crate::site::config::expand;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: plangraph owner serve [--config FILE]
       plangraph owner answers [--since SEQ] [--key KEY] [--json]
       plangraph owner answers --take SEQ [--json]
       plangraph owner answers --test [--since SEQ] [--key KEY] [--json]
       plangraph owner order [--json]";

/// `plangraph owner …`: the service and the two read commands.
pub fn run(home: &Path, env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    match command(home, env, args) {
        Ok(()) => 0,
        Err(Failure::Refused(message)) => {
            eprintln!("refused: {message}");
            2
        }
        Err(Failure::Transport(message)) => {
            eprintln!("error: {message}");
            1
        }
    }
}

fn usage() -> Failure {
    Failure::Refused(USAGE.into())
}

fn command(home: &Path, env: &BTreeMap<String, String>, args: &[String]) -> Result<(), Failure> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let (name, flags) = args.split_first().ok_or_else(usage)?;
    match name.as_str() {
        "serve" => {
            let file = match flags {
                [] => crate::paths::config_from_env(home, env).join("owner-web.toml"),
                [flag, file] if flag == "--config" => PathBuf::from(file),
                _ => return Err(usage()),
            };
            start(home, &file).map_err(Failure::Refused)
        }
        "answers" => {
            let flags = Flags::parse(flags)?;
            let keeper = keeper(env)?;
            match flags.test {
                true => test_login::print(&keeper, flags.key.as_deref(), flags.since, flags.json),
                false => print_answers(&keeper, &flags),
            }
        }
        "order" => {
            let json = match flags {
                [] => false,
                [flag] if flag == "--json" => true,
                _ => return Err(usage()),
            };
            let order = store::saved_order(&keeper(env)?)?;
            print!(
                "{}",
                if json {
                    format!("{order}\n")
                } else {
                    order_text(&order)
                }
            );
            all_read(
                order["unreadable"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice),
            )
        }
        _ => Err(usage()),
    }
}

/// The binary admits the proxy's user only, and that may not be its own user.
fn start(home: &Path, file: &Path) -> Result<(), String> {
    let config = Config::load(file, home)?;
    // SAFETY: getuid cannot fail and has no preconditions.
    if config.proxy_uid == unsafe { libc::getuid() } {
        return Err("proxy_uid is the user of this service; name the user of the proxy".into());
    }
    let proxy = config.proxy_uid;
    let listener = bind(&config)?;
    serve(listener, config, move |uid| uid == proxy)
}

/// The caller's own keeper profile.
fn keeper(env: &BTreeMap<String, String>) -> Result<Keeper, Failure> {
    let setting = |name: &str| {
        env.get(name)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Failure::Refused(format!("{name} is not set")))
    };
    let url = setting("PG_URL")?;
    let token = std::fs::read_to_string(setting("PG_TOKEN_FILE")?)
        .map_err(|_| Failure::Refused("cannot read the keeper token file".into()))?;
    Ok(Keeper::direct(url, &token))
}

#[derive(Default)]
struct Flags {
    since: i64,
    key: Option<String>,
    take: Option<i64>,
    json: bool,
    /// The rows of the test login, which are no answers.
    test: bool,
}

impl Flags {
    fn parse(args: &[String]) -> Result<Self, Failure> {
        let mut flags = Self::default();
        let mut args = args.iter();
        let number = |value: Option<&String>| value.and_then(|v| v.parse().ok()).ok_or_else(usage);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--json" => flags.json = true,
                "--test" => flags.test = true,
                "--since" => flags.since = number(args.next())?,
                "--take" => flags.take = Some(number(args.next())?),
                "--key" => flags.key = Some(args.next().ok_or_else(usage)?.clone()),
                _ => return Err(usage()),
            }
        }
        if flags.take.is_some() && (flags.since != 0 || flags.key.is_some() || flags.test) {
            return Err(usage());
        }
        Ok(flags)
    }
}

/// A command that could not read a row says which and fails.
fn all_read(unreadable: &[serde_json::Value]) -> Result<(), Failure> {
    let said: Vec<String> = unreadable.iter().map(store::unreadable_line).collect();
    match said.is_empty() {
        true => Ok(()),
        false => Err(Failure::Refused(said.join("\n"))),
    }
}

/// With `--take`, print the answer first and then acknowledge it to the keeper.
fn print_answers(keeper: &Keeper, flags: &Flags) -> Result<(), Failure> {
    let (mut answers, mut unreadable, newer) =
        store::answers(keeper, flags.key.as_deref(), flags.take, None)?;
    // Every answer in effect, to show the one that replaced a number.
    let in_effect = answers.clone();
    answers.retain(|answer| {
        let seq = answer["seq"].as_i64().unwrap_or_default();
        flags.take.map_or(seq > flags.since, |take| seq == take)
    });
    let mut taken = false;
    if let Some(take) = flags.take {
        let Some(answer) = answers.first_mut() else {
            let (requests, unread, newer_request) =
                store::requests(keeper, None, Some(take), None)?;
            let unread = unread.into_iter().map(of_a_request);
            if let Some(request) = requests.iter().find(|row| row["seq"] == take) {
                unreadable.extend(unread);
                unreadable.retain(|row| row["key"] == request["key"]);
                return take_request(keeper, request.clone(), &unreadable, flags.json);
            }
            unreadable.extend(unread);
            let newer = newer.or(newer_request);
            if let Some(row) = unreadable.iter().find(|row| row["seq"] == take) {
                return all_read(std::slice::from_ref(row));
            }
            let said = match newer {
                Some(newer) => match unreadable.iter().find(|row| row["seq"] == newer) {
                    Some(row) => format!(
                        "message {take} was replaced by {}",
                        store::unreadable_line(row)
                    ),
                    None => {
                        let said = format!("message {take} was replaced by {newer}; take that one");
                        let answer = in_effect.iter().find(|row| row["seq"] == newer);
                        let request = requests.iter().find(|row| row["seq"] == newer);
                        let row = answer
                            .map(answer_text)
                            .or_else(|| request.map(request_text));
                        match row {
                            Some(row) => format!("{said}\nin force now:\n{row}"),
                            None => said,
                        }
                    }
                },
                None => format!("message {take} is not an answer in effect"),
            };
            return Err(Failure::Refused(said));
        };
        answer["item_changed"] = store::item_changed(keeper, answer)?.into();
        taken = taken_already(answer);
        // A take concerns one item.
        unreadable.retain(|row| row["key"] == answer["key"]);
    }
    let mut open = Vec::new();
    if flags.take.is_none() {
        let (requests, unread, _) = store::requests(keeper, flags.key.as_deref(), None, None)?;
        unreadable.extend(unread.into_iter().map(of_a_request));
        open.extend(requests.into_iter().filter(|request| {
            let seq = request["seq"].as_i64().unwrap_or_default();
            seq > flags.since && request["withdrawn"] != true && request["delivery"] != "confirmed"
        }));
    }
    if flags.json {
        let mut listed = serde_json::json!({ "answers": answers });
        // Never among the answers, which a reader acts on as decided.
        if !open.is_empty() {
            listed["requests"] = open.into();
        }
        if !unreadable.is_empty() {
            listed["unreadable"] = unreadable.clone().into();
        }
        println!("{listed}");
    } else {
        print!("{}", answers.iter().map(answer_text).collect::<String>());
        print!("{}", open.iter().map(request_text).collect::<String>());
    }
    if let Some(take) = flags.take.filter(|_| !taken) {
        keeper.post("ack_message", &serde_json::json!({ "seq": take }), None)?;
    }
    all_read(&unreadable)
}

/// Whether the row was taken before; said on stderr, so the printed row stays as it is.
fn taken_already(row: &serde_json::Value) -> bool {
    let taken = row["delivery"] == "confirmed";
    if taken {
        eprintln!("message {} is taken already", row["seq"]);
    }
    taken
}

/// Mark a row that cannot be read as one of a request: nothing else in a list says so.
fn of_a_request(mut row: serde_json::Value) -> serde_json::Value {
    row["request"] = true.into();
    row
}

/// Print a request for more information and acknowledge it, as an answer is. `unreadable` are
/// the rows of its item that cannot be read.
fn take_request(
    keeper: &Keeper,
    mut request: serde_json::Value,
    unreadable: &[serde_json::Value],
    json: bool,
) -> Result<(), Failure> {
    if request["withdrawn"] == true {
        let seq = &request["seq"];
        let said = format!("message {seq} takes a request for more information back");
        return Err(Failure::Refused(said));
    }
    request["item_changed"] = store::text_changed(keeper, &request)?.into();
    let seq = request["seq"].clone();
    let taken = taken_already(&request);
    if json {
        let mut listed = serde_json::json!({"answers": [], "requests": [request]});
        if !unreadable.is_empty() {
            listed["unreadable"] = unreadable.into();
        }
        println!("{listed}");
    } else {
        print!("{}", request_text(&request));
    }
    if !taken {
        keeper.post("ack_message", &serde_json::json!({ "seq": seq }), None)?;
    }
    all_read(unreadable)
}

/// A request in effect as the commands print it.
fn request_text(request: &serde_json::Value) -> String {
    let (seq, key) = (&request["seq"], printable(&request["key"]));
    if request["withdrawn"] == true {
        return format!("#{seq} {key} takes the request back\n");
    }
    let mut text = format!(
        "#{seq} {key} by {} at {} to {} ({}) asks for more information\n  text: {}\n",
        printable(&request["login"]),
        printable(&request["at"]),
        printable(&request["to"]),
        printable(&request["delivery"]),
        printable(&request["text"]),
    );
    if let Some(changed) = request["item_changed"].as_bool() {
        let changed = if changed { "yes" } else { "no" };
        text.push_str(&format!("  item changed since: {changed}\n"));
    }
    text
}

/// Stored text on a terminal: no control character but the line break, which stays indented.
fn printable(value: &serde_json::Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect::<String>()
        .replace('\n', "\n        ")
}

fn answer_text(answer: &serde_json::Value) -> String {
    let options: Vec<String> = answer["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(printable)
        .collect();
    // One line per chosen option with stored words.
    let ids = answer["options"].as_array().into_iter().flatten();
    let chosen: String = ids
        .zip(answer["labels"].as_array().into_iter().flatten())
        .map(|(id, words)| format!("  chosen {}: {}\n", printable(id), printable(words)))
        .collect();
    let mut text = format!(
        "#{} {} by {} at {} to {} ({})\n  options: {}\n{chosen}  text: {}\n  epoch {}, question {}\n",
        answer["seq"],
        printable(&answer["key"]),
        printable(&answer["login"]),
        printable(&answer["at"]),
        printable(&answer["to"]),
        printable(&answer["delivery"]),
        options.join(", "),
        printable(&answer["text"]),
        answer["epoch"],
        printable(&answer["question_sha256"]),
    );
    if let Some(changed) = answer["item_changed"].as_bool() {
        let changed = if changed { "yes" } else { "no" };
        text.push_str(&format!("  item changed since: {changed}\n"));
    }
    text
}

fn order_text(order: &serde_json::Value) -> String {
    if order["order"].is_null() {
        return "the order in effect cannot be read\n".into();
    }
    if order["seq"] == 0 {
        return "no order saved\n".into();
    }
    let mut text = format!(
        "#{} by {} at {}\n",
        order["seq"],
        printable(&order["login"]),
        printable(&order["at"])
    );
    for (place, project) in order["order"].as_array().into_iter().flatten().enumerate() {
        text.push_str(&format!("  {}. {}\n", place + 1, printable(project)));
    }
    text
}

/// `owner-web.toml`. It holds no secret; `token_file` names the principal's token.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub owner_login: String,
    /// Scheme and host of the page; requests must name exactly this host and origin.
    pub origin: String,
    pub socket: PathBuf,
    /// The user id of the sidecar's worker process, the only peer of the socket.
    pub proxy_uid: u32,
    pub keeper_url: String,
    pub token_file: PathBuf,
    pub start_order: Vec<String>,
    /// Keeper principal that receives the answers of a project.
    #[serde(default)]
    pub receivers: BTreeMap<String, String>,
    pub default_receiver: String,
    /// A login that saves for `test_key` only and never speaks for the owner; both or neither.
    pub test_login: Option<String>,
    pub test_key: Option<String>,
    /// The sign-out address of the login proxy, for "Change user".
    pub sign_out_url: Option<String>,
    /// Logins that read, with the projects given to each.
    #[serde(default)]
    pub readers: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    token: String,
}

impl Config {
    /// Read and check the file and the token file it names. No refusal shows the token.
    pub fn load(path: &Path, home: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|_| "cannot read owner-web.toml")?;
        let mut config: Self = toml::from_str(&text)
            .map_err(|error| format!("owner-web.toml: {}", error.message()))?;
        let invalid = |field: &str| Err(format!("owner-web.toml: {field} is not usable"));
        if let Err(field) = config.check_rights() {
            return invalid(field);
        }
        let authority = config.authority();
        if authority.is_empty()
            || !authority
                .bytes()
                .all(|b| b.is_ascii_graphic() && !b"/?#@".contains(&b))
        {
            return invalid("origin");
        }
        if !config.keeper_url.starts_with("http://") && !config.keeper_url.starts_with("https://") {
            return invalid("keeper_url");
        }
        config.socket = expand(home, &config.socket.to_string_lossy());
        if !config.socket.is_absolute() {
            return invalid("socket");
        }
        if store::check_order(&config.start_order).is_err() {
            return invalid("start_order");
        }
        let default = std::iter::once(&config.default_receiver);
        if !(config.receivers.values().chain(default)).all(|name| is_principal(name)) {
            return invalid("receivers");
        }
        config.token_file = expand(home, &config.token_file.to_string_lossy());
        let unread = "cannot read the token file of owner-web.toml";
        let file = std::fs::metadata(&config.token_file).map_err(|_| unread)?;
        // SAFETY: getuid cannot fail and has no preconditions.
        if !is_private(file.mode(), file.uid(), unsafe { libc::getuid() }) {
            return Err(format!(
                "the token file {} must belong to the user of the service, with mode 0600",
                config.token_file.display()
            ));
        }
        config.token = std::fs::read_to_string(&config.token_file)
            .map(|token| token.trim().to_owned())
            .map_err(|_| unread)?;
        if config.token.is_empty() {
            return invalid("token_file");
        }
        Ok(config)
    }

    /// The `Host` header of the page: the origin without its scheme.
    fn authority(&self) -> &str {
        self.origin
            .strip_prefix("https://")
            .or_else(|| self.origin.strip_prefix("http://"))
            .unwrap_or_default()
    }

    fn receiver(&self, key: &str) -> &str {
        key.split_once(':')
            .and_then(|(project, _)| self.receivers.get(project))
            .unwrap_or(&self.default_receiver)
    }
}

/// A secret file belongs to this user and is closed to all others.
fn is_private(mode: u32, owner: u32, user: u32) -> bool {
    owner == user && mode & 0o077 == 0
}

/// The keeper's form of a message recipient.
fn is_principal(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && !name.starts_with(['.', '-'])
        && !name.ends_with(['.', '-'])
        && name != "bus-ack"
}

#[cfg(test)]
mod tests {
    use super::{is_private, question_digest};
    use serde_json::json;
    use sha2::{Digest, Sha256};

    /// The example the page tests too.
    #[test]
    fn a_question_has_the_digest_the_page_computes() {
        let item = json!({"title": "Which colour?", "description": "Two signs.\nÄ",
            "choices": {"default": "blue", "deadline": null, "blocks": null, "options": [
                {"id": "blue", "label": "Blue", "consequence": "Reads well"},
                {"id": "green", "label": "Green"}]}});
        assert_eq!(
            question_digest(&item),
            "c70c882c7d7f8d417f0973b40afd25cd20df3357e258d059acc35c87eedd75be"
        );
        // Without choices the list ends after the default.
        let bare = json!({"title": "t", "choices": null});
        assert_eq!(
            question_digest(&bare),
            format!("{:x}", Sha256::digest("t\u{1f}\u{1f}"))
        );
    }

    #[test]
    fn a_token_file_of_another_user_is_not_private() {
        assert!(is_private(0o100600, 1000, 1000));
        assert!(is_private(0o100400, 1000, 1000));
        assert!(!is_private(0o100600, 0, 1000));
        assert!(!is_private(0o100640, 1000, 1000));
        assert!(!is_private(0o100602, 1000, 1000));
    }
}
