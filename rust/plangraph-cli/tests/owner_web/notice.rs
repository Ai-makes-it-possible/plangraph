use super::support::{answer, call, own_uid, Web};
use serde_json::json;
use std::fs;

/// Save through the service in all three states and confirm the stored Keeper message.
#[test]
fn owner_web_saves_with_each_notice_destination() {
    for roles in [&[][..], &["writer"][..], &["writer", "overseer"][..]] {
        let web = Web::new();
        let pass = web.dir.path().join("notice-pass");
        fs::create_dir(&pass).unwrap();
        for role in roles {
            fs::write(pass.join(format!("{role}.seen")), "0\n").unwrap();
        }
        let socket = web.instance_with(
            "notice",
            "[\"demo\", \"tools\"]",
            &format!("pass_dir = {pass:?}\n"),
            own_uid,
        );
        let request = answer(1, "demo:ASK", &["a"], "Fixture answer", 0)
            .showing(web.keeper().find("demo:ASK").unwrap());
        let (status, reply) = call(&socket, &request);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["saved"], true);
        assert_eq!(reply["sent"], json!({"seq": 1, "state": "saved"}));
        let (status, repeated) = call(&socket, &request);
        assert_eq!(status, 200, "{repeated}");
        assert_eq!(repeated["saved"], true);
        assert_eq!(repeated["seq"], reply["seq"]);
        let keeper = web.keeper();
        assert_eq!(keeper.posts, 1);
        assert_eq!(keeper.rows[0]["body"]["text"], "Fixture answer");
    }
}
