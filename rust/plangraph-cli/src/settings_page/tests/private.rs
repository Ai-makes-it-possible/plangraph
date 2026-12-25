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

/// Settings publish the state of the readers file and no detail about its readers.
#[test]
fn web_reader_settings_publish_only_file_presence() {
    let mut fixture = Fixture::new(include_str!(
        "../../../../../configuration/settings-page.toml"
    ));
    let id = "deploy/systemd/render.env.example#PLANGRAPH_WEB_READERS";
    let file = "restricted-list.toml";
    let contents = "[readers]\nexample-reader = [\"restricted-project\"]\n";
    fixture.home(file, contents);
    fixture.home(
        ".config/plangraph/owner-web.toml",
        &format!(
            "sign_out_url = \"https://sign-out.example.invalid\"\ntest_login = \"example-probe\"\n\
             test_key = \"demo:RESTRICTED-ITEM\"\n{contents}"
        ),
    );
    let document = fixture.document();
    assert!(row(&document, id)["value"].is_null());
    assert_eq!(row(&document, id)["running"], "not set");

    fixture.home(
        ".config/plangraph/render.env",
        &format!("PLANGRAPH_WEB_READERS={file}\n"),
    );
    let document = fixture.document();
    assert_eq!(row(&document, id)["value"], "set");
    assert_eq!(row(&document, id)["running"], "not set");
    assert_eq!(row(&document, id)["in_force"], "no");
    fixture.set("PLANGRAPH_WEB_READERS", file);
    let document = fixture.document();
    assert_eq!(row(&document, id)["running"], "set");
    assert_eq!(row(&document, id)["in_force"], "yes");
    for key in ["sign_out_url", "test_login", "test_key"] {
        let setting = row(
            &document,
            &format!("deploy/systemd/owner-web.toml.example#{key}"),
        );
        assert_eq!(setting["value"], "hidden");
        assert_ne!(setting["subject"], "Not in the list");
    }
    let text = document.to_string();
    for private in [
        file,
        "example-reader",
        "restricted-project",
        "sign-out.example.invalid",
        "example-probe",
        "RESTRICTED-ITEM",
    ] {
        assert!(!text.contains(private), "{private} is published");
    }
    fixture.set("PLANGRAPH_WEB_READERS", "");
    assert_eq!(row(&fixture.document(), id)["running"], "not set");
}

/// A broken owner-web file must not bring back login keys published by an older catalogue.
#[test]
fn excluded_reader_logins_are_not_kept_from_previous_settings() {
    let mut fixture = Fixture::new(include_str!(
        "../../../../../configuration/settings-page.toml"
    ));
    fixture.home(".config/plangraph/owner-web.toml", "[readers");
    fixture.previous = Some(
        json!({"settings":[
            {"id":"deploy/systemd/owner-web.toml.example#readers.example-reader",
             "subject":"Not in the list","name":"Unlisted key readers.example-reader",
             "hosts":"the publishing computer","projects":"all"}
        ]})
        .to_string()
        .into_bytes(),
    );
    assert!(!fixture.document().to_string().contains("example-reader"));
}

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
