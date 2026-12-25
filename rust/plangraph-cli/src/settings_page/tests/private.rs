use super::*;

const LIST: &str = r#"
schema = 1

[[source]]
file = "deploy/systemd/owner-web.toml.example"
installed = ".config/plangraph/owner-web.toml"
format = "toml"
hosts = "the publishing computer"
projects = "all"
setting = [
  { key = "owner_login", subject = "Who may write", name = "The login that may write", hidden = true },
  { key = "origin", subject = "Who may write", name = "Address of the page" },
  { key = "socket", subject = "Who may write", name = "Socket of the write service" },
  { key = "default_receiver", subject = "Who may write", name = "Receiver of answers" },
  { key = "note", subject = "Who may write", name = "A note" },
  { key = "legs", subject = "Models", name = "Legs" },
]
"#;

#[test]
fn no_secret_value_private_path_or_host_address_is_published() {
    // Put together here, so that the repository holds none of them as written.
    let token = format!("gh{}_{}", "p", "Zq7".repeat(12));
    let path = format!("/{}/invented-person/keys", "home");
    let windows = format!("C:{0}Users{0}invented-person", "\\");
    let address = format!("192.0.{}.7", 2);
    let url = format!("https:{}plan.invented.invalid:12345", "//");
    let login = format!("invented-person{}build-box", "@");
    let local = format!("build-box{}lan", ".");
    let mut fixture = Fixture::new(LIST);
    fixture.home(
        ".config/plangraph/owner-web.toml",
        &format!(
            "owner_login = \"invented-person\"\norigin = \"{url}\"\nsocket = \"~/run/w.sock\"\n\
             default_receiver = \"{token}\"\nnote = \"ssh {login}\"\nlegs = [\"vendor/model-2.1:free\"]\n\
             {token} = 1\n[unlisted]\nwhere = \"{path}\"\nwin = '{windows}'\nip = \"{address}\"\n\
             env = \"API_TOKEN={token}\"\nhome = \"$HOME/private\"\nnamed = \"{local}\"\nword = \"plain-private-word\"\n"
        ),
    );
    fixture.set("PLANGRAPH_GH_TOKEN_FILE", &path);
    let document = fixture.document();
    let text = document.to_string();
    for secret in [
        token.as_str(),
        "invented-person",
        "192.0.2.7",
        "invented.invalid",
        "build-box",
        "w.sock",
        "$HOME",
        "plain-private-word",
    ] {
        assert!(!text.contains(secret), "{secret} is published: {text}");
    }
    let id = |key: &str| format!("deploy/systemd/owner-web.toml.example#{key}");
    for key in [
        "owner_login",
        "origin",
        "socket",
        "default_receiver",
        "note",
        "unlisted.word",
    ] {
        let row = row(&document, &id(key));
        assert_eq!(
            (row["value"].as_str(), row["hidden"].as_bool()),
            (Some("hidden"), Some(true)),
            "{key}"
        );
    }
    // A model id has slashes and a colon and is neither a path nor an address.
    assert_eq!(
        row(&document, &id("legs"))["value"],
        "vendor/model-2.1:free"
    );
    assert_eq!(
        row(&document, &id("unlisted.where"))["name"],
        "Unlisted key unlisted.where"
    );
}

const REGISTRY: &str = r#"
schema = 1

[[source]]
file = "hosts.json"
installed = ".config/plangraph/hosts.json"
no_example = true
format = "json"
hosts = "every computer"
projects = "all"
setting = [
  { key = "hosts.*.writer_places", subject = "Places", name = "Writer places set for {1}", hosts = "{1}" },
  { key = "hosts.*.ssh_target", subject = "Places", name = "Address of {1}", hidden = true },
  { key = "hosts.*.id", not_a_setting = "names the row" },
]
"#;

#[test]
fn a_list_of_objects_is_read_key_by_key() {
    let fixture = Fixture::new(REGISTRY);
    let target = format!("invented{}build-box{}lan", "@", ".");
    fixture.home(
        ".config/plangraph/hosts.json",
        &format!("{{\"hosts\": [\n {{\"id\": \"alpha\",\n \"ssh_target\": \"{target}\",\n \"writer_places\": 4}}\n]}}"),
    );
    let document = fixture.document();
    let places = row(&document, "hosts.json#hosts.alpha.writer_places");
    assert_eq!(
        (places["value"].as_str(), places["line"].as_i64()),
        (Some("4"), Some(4))
    );
    assert_eq!(places["name"], "Writer places set for alpha");
    assert_eq!(
        row(&document, "hosts.json#hosts.alpha.ssh_target")["value"],
        "hidden"
    );
    assert!(!document.to_string().contains("build-box"));
}
