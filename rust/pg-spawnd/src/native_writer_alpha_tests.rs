use super::*;

#[test]
/// End both a successful and a failed run with its observed head recorded locally.
fn writer_launch_policy_retains_terminal_heads_without_alpha_publication() {
    for (result, expected_exit) in [(Ok(0), 0), (Err((7, "failed after commit".into())), 7)] {
        let mut driver = Fake {
            head_script: vec!["writer"],
            ..Default::default()
        };
        let record = finish(
            &mut driver,
            json!({"admitted_base_sha": "base", "final_head": "writer"}),
            result,
        );
        assert_eq!(record["exit_code"], expected_exit);
        assert_eq!(record["final_head"], "writer");
        assert!(record["alpha"].is_null());
    }
}
