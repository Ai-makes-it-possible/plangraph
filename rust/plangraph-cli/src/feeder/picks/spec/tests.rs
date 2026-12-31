use super::*;
use crate::runner::download::sha256_bytes;
use pg_worker_core::git_test_support;
use std::{
    fs,
    time::{Duration, Instant},
};

/// Pin a fixture through the same committed-packet boundary as the dry timer.
fn landed(scope: &str, body: &str, approvals: &[&str]) -> (tempfile::TempDir, String) {
    let repo = git_test_support::main_checkout();
    let root = repo.path();
    let git = |args: &[&str]| {
        let output = git_test_support::command(root).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let base = git(&["rev-parse", "HEAD"]);
    let card = json!({
        "project":"plangraph",
        "spec_facts":{"open_approvals":approvals},
        "cards":{"AAA-1":{"outcome":"Fixture", "read_set":[], "write_set":[scope],
                           "check_cmd":"fixture"}}
    })
    .to_string();
    let tree_path = if scope.ends_with('/') {
        format!("{scope}fixture.txt")
    } else {
        scope.to_owned()
    };
    let tree = format!(
        "path\tdisposition\trequired\trow IDs\tlabel\n{tree_path}\twrite\tyes\tE1\tpredicted\n"
    );
    let plan_digest = sha256_bytes(b"synthetic fixture plan");
    let spec = format!(
        "# AAA-1\n\n- plan_source. plan.yaml#AAA-1 SHA-256 {plan_digest}\n\
         - base commit. {base}\n- card SHA-256. {}\n- tree SHA-256. {}\n\
         - evidence_after_deploy. Fixture\n\n## Entry points\n\n- E1. Fixture\n\n\
         ## Acceptance\n\n| B1 | E1 | Fixture output | X1 |\n\n\
         ## Tests\n\n- X1. E1, changed. cargo target fixture::sample. Asserts B1's observable result.\n\
         \n{body}\n",
        sha256_bytes(card.as_bytes()), sha256_bytes(tree.as_bytes())
    );
    let directory = root.join("docs/specs");
    fs::create_dir_all(&directory).unwrap();
    for (suffix, bytes) in [("md", spec), ("tree.tsv", tree), ("card.yaml", card)] {
        fs::write(directory.join(format!("AAA-1.{suffix}")), bytes).unwrap();
    }
    git(&["add", "--", "docs/specs"]);
    git(&["commit", "-qm", "fixture packet"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let commit = git(&["rev-parse", "refs/remotes/origin/main"]);
    (repo, commit)
}

fn pin_fixture(root: &Path, commit: &str, scope: &str) -> Result<Spec, &'static str> {
    let tree = Inventory::read(root, commit, Instant::now() + Duration::from_secs(30)).unwrap();
    pin(
        root,
        &tree,
        commit.to_owned(),
        &json!({"key":"plangraph:AAA-1", "project":"plangraph"}),
        &[scope.trim_end_matches('/').to_owned()],
        &[],
    )
}

#[test]
fn landed_questions_respect_lists_and_code_blocks() {
    for (md, held) in [
        ("## Open questions\n\n- ## Rollout\n  Which host?", true),
        ("## Open questions\n\n- Example\n\n  Rollout\n  -------\n  Which host?", true),
        ("## Open questions\n\nNone.\n\n## Rollout\n\nWhich host?", false),
        ("- ```\n  example\n\n## Open questions\n\nWhich host?", true),
        ("- ```\n  example\n\nOpen\nquestions\n---------\n\nWhich host?", true),
        ("Open\nquestions\n---------\n\nWhich host?", true),
        ("## Examples\n\n  ~~~\n## Open questions\nWhich host?\n ~~~~", false),
        ("## Examples\n\n````markdown\nOpen questions\n--------------\nWhich fixture?\n````", false),
        ("## Examples\n\n- Example\n\n  ```markdown\n  ## Open questions\n  Which fixture?\n  ```", false),
        ("## Examples\n\n````markdown\n```\nOpen questions\n---------\nWhich host?\n```\n````", false),
        ("## Examples\n\n- ~~~\n  ## Open questions\n  Which host?\n  ~~~~", false),
        ("## Examples\n\n- ```\n  Open questions\n  ---------\n  Which host?\n  ```", false),
        ("## Examples\n\n- Example\ncontinued\n\n  ~~~\n  ## Open questions\n  Which fixture?\n  ~~~", false),
        ("## Examples\n\n- Example\n2. continued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?", true),
        ("## Examples\n\n- Example\n9. continued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?", true),
        ("## Examples\n\n10. Example\n9. Another\n\n   ~~~\n   sample\n## Open questions\n\nWhich host?", true),
        ("## Examples\n\n- Example\n\n9. Another\n\n~~~\n## Open questions\nWhich fixture?\n~~~", false),
        ("## Examples\n\n1. Example\n   - ```\n     ## Open questions\n     Which host?\n\n## Result\n\nNone.", false),
        ("<!--\n```\n-->\n## Open questions\nWhich host?", true),
        ("## Examples\n\n- Example\n2. continued\n9. chained\n\n  ~~~\n  sample\n\n## Open questions\n\nWhich host?\n~~~", true),
    ] {
        let (repo, commit) = landed("src/one.rs", md, &[]);
        let result = pin_fixture(repo.path(), &commit, "src/one.rs");
        if held {
            assert_eq!(result.err(), Some("waits_for_owner"), "{md}");
        } else {
            let pinned = result.unwrap_or_else(|reason| panic!("{md}: {reason}"));
            assert_eq!(pinned.path, "docs/specs/AAA-1.md");
            assert_eq!(pinned.commit, commit);
        }
    }
}

/// The block tree alone is never trusted to hide a question heading: a heading the plain text
/// shows inside any list, ordinal chain or indented fence holds, whatever the parser made of it.
#[test]
fn landed_questions_in_nested_and_chained_blocks_always_hold() {
    let prefixes = [
        "- Example",
        "- Example\n2. continued",
        "- Example\n2. continued\n9. chained",
        "10. Example\n9. Another",
        "1. Example\n   - nested",
        "- one\n  - two\n    - three",
    ];
    let indents = ["", " ", "  ", "   ", "    ", "      "];
    let marks = ["```", "~~~", "````"];
    for prefix in prefixes {
        for indent in indents {
            for mark in marks {
                for close in [false, true] {
                    let closer = if close {
                        format!("\n{mark}")
                    } else {
                        String::new()
                    };
                    let md = format!(
                        "## Examples\n\n{prefix}\n\n{indent}{mark}\n{indent}sample\n\
                         ## Open questions\n\nWhich host?{closer}"
                    );
                    // Only a fence opened at column zero and closed after the heading is
                    // code; every other shape holds.
                    let code = indent.is_empty() && close;
                    let (repo, commit) = landed("src/one.rs", &md, &[]);
                    let result = pin_fixture(repo.path(), &commit, "src/one.rs");
                    // A closed fence indented one to three columns may still be top level.
                    if (1..=3).contains(&indent.len()) && close {
                        continue;
                    }
                    assert_eq!(result.is_err(), !code, "{md:?}: {result:?}");
                }
            }
        }
    }
}

#[test]
fn landed_question_hold_names_the_line() {
    let md = "## Examples\n\n- Example\n2. continued\n9. chained\n\n  ```\n  sample\n\n\
              ## Open questions\n\nWhich host?\n```";
    assert_eq!(landed_open_question(md), Some(10));
    assert_eq!(landed_open_question("## Open questions\n\nNone."), None);
}

#[test]
fn landed_packet_keeps_scope_and_approval_holds() {
    for (scope, reason) in [
        ("config/service.secret", "touches_secrets"),
        ("config/service.secrets", "touches_secrets"),
        (concat!("config/", "service.credentials"), "touches_secrets"),
        ("config/service.auth", "touches_access"),
        ("config/service.authz", "touches_access"),
        ("config/service.access", "touches_access"),
        ("config/service.network", "touches_network"),
        ("config/service.firewall", "touches_network"),
        ("config/service.permission", "touches_permissions"),
        ("config/service.permissions", "touches_permissions"),
        ("config/service.sudoers", "touches_permissions"),
        (".github/workflows/fixture.yml", "waits_for_owner"),
        (".github/workflows/", "waits_for_owner"),
        (".github/", "waits_for_owner"),
    ] {
        let (repo, commit) = landed(scope, "## Result\n\nFixture.", &[]);
        assert_eq!(
            pin_fixture(repo.path(), &commit, scope).err(),
            Some(reason),
            "{scope}"
        );
    }

    let (repo, commit) = landed("src/one.rs", "## Result\n\nFixture.", &["Choose the host"]);
    assert_eq!(
        pin_fixture(repo.path(), &commit, "src/one.rs").err(),
        Some("waits_for_owner")
    );
    fs::write(repo.path().join("docs/specs/AAA-1.md"), "Unlanded edit").unwrap();
    assert_eq!(
        pin_fixture(repo.path(), &commit, "src/one.rs").err(),
        Some("spec_not_on_main")
    );
}
