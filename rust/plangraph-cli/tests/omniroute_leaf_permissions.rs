/// Both read-only roles override inherited shell and directory search tools.
#[test]
fn read_only_opencode_roles_deny_unscoped_tools() {
    let config = include_str!("../../../deploy/omniroute/clients/opencode.jsonc");
    for role in ["t3-reviewer", "l2-researcher"] {
        let block = config
            .split_once(&format!("    \"{role}\": {{\n"))
            .unwrap()
            .1;
        let block = block.split_once("\n    }").unwrap().0;
        for action in [
            "shell",
            "grep",
            "glob",
            "external_directory",
            "edit",
            "patch",
            "write",
        ] {
            let action = format!("\"action\": \"{action}\"");
            let rules: Vec<_> = block
                .lines()
                .filter(|rule| rule.contains(&action))
                .collect();
            assert_eq!(rules.len(), 1, "{role}: {rules:?}");
            assert!(
                rules[0].contains("\"resource\": \"*\", \"effect\": \"deny\""),
                "{role}: {rules:?}"
            );
        }
    }
}

#[test]
fn shared_shell_permissions_do_not_allow_rebase() {
    let config = include_str!("../../../deploy/omniroute/clients/opencode.jsonc");
    assert!(!config
        .lines()
        .any(|line| line.contains("\"resource\": \"git rebase")
            && line.contains("\"effect\": \"allow\"")));
}
