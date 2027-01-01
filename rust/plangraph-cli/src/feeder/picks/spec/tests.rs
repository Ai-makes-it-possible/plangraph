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
        Some(&[scope.trim_end_matches('/').to_owned()]),
        &[],
    )
}

/// One closed rule, written as cases: a question heading holds the pick unless it stands in a
/// closed top-level fence, or its section is one `none` line.
#[test]
fn landed_questions_hold_unless_code_or_plainly_none() {
    for (md, held) in [
        ("## Open questions\n\nWhich host?", true),
        ("## Open questions\n\nNone.\n### Rollout\nWhich host?", true),
        ("## Open questions\n\nNone.\n#12 is not settled.", true),
        ("## Open questions\n\nNone.\n- Which host?", true),
        ("## Open questions", true),
        ("## Open questions\n\n- None.\n- None.", true),
        ("####### Open questions\n\nWhich host?", true),
        ("> ## Open questions\n> Which host?", true),
        ("- ## Open questions\n  Which host?", true),
        ("Open\nquestions\n---------\n\nWhich host?", true),
        ("Open questions\n---\nNone.", true),
        ("Open questions for\n<https://example.invalid>\n--------------\n\nWhich host?", true),
        ("- Item\n2. continued\nmore text\n\n  ~~~\n## Open questions\n\nWhich host?\n  ~~~", true),
        ("- ```\n  ## Open questions\n\n  Which host?", true),
        ("- ```\n  example\n\n## Open questions\n\nWhich host?", true),
        ("```\n## Open questions\nWhich host?", true),
        ("text\n```\n## Open questions\nWhich host?\n```", true),
        ("  ```\n\n```\n## Open questions\n```", true),
        ("```\n```\n```\n## Open questions\n\nWhich host?", true),
        ("<!--\n```\n-->\n## Open questions\nWhich host?", true),
        ("## Examples\n\n- Example\n\n  ```markdown\n  ## Open questions\n  Which fixture?\n  ```", true),
        ("## Examples\n\n   ~~~\n## Open questions\nWhich host?\n   ~~~", true),
        ("## Open questions\n\nNone.\n\n```\n```\n\nWhich host?", true),
        ("## Questions\n\nNone.\n\n### Detail\n\nText", true),
        ("## Open questions\n\nNone.", false),
        ("## Open questions\n\n- None.\n\n## Next\n\nText", false),
        ("## Open questions\nNone.\n## Result\nWhich host?", false),
        ("## Open questions\n\nNone.\n\n# Top\n\nWhich host?", false),
        ("## Examples\n\n```markdown\n## Open questions\nWhich host?\n```", false),
        ("```markdown\n## Open questions\nWhich host?\n```\n\nText", false),
        ("## Examples\n\n````markdown\n```\nOpen questions\n---------\nWhich host?\n```\n````", false),
        ("## Examples\n\n~~~\n####### Open questions\nWhich host?\n~~~\n\n## Open questions\n\nNone.", false),
    ] {
        assert_eq!(landed_open_question(md).is_some(), held, "{md:?}");
    }
}

/// The rows a hold names are the heading, one based.
#[test]
fn landed_question_hold_names_the_line() {
    let md = "## Examples\n\n```\nsample\n```\n\n## Open questions\n\nWhich host?";
    assert_eq!(landed_open_question(md), Some(7));
    assert_eq!(landed_open_question("## Open questions\n\nNone."), None);
}

/// Texts built from lines that stress every rule: a pick is never sealed when the plain-line
/// reading of main holds, except when a closed fence opened at column zero after a blank line
/// stands in the text.
#[test]
fn a_sealed_pick_never_holds_in_main_outside_a_closed_top_fence() {
    const PIECES: [&str; 24] = [
        "## Open questions",
        "### Rollout",
        "## Result",
        "# Top",
        "None.",
        "- None.",
        "Which host?",
        "",
        "```",
        "~~~",
        "  ```",
        "- ```",
        "> ```",
        "- Example",
        "2. continued",
        "#12 is open.",
        "  ## Open questions",
        "---",
        "Open questions",
        "<!--",
        "    code",
        "####### Open questions",
        "> ## Open questions",
        "## Questions",
    ];
    let check = |lines: &[&str]| {
        let text = lines.join("\n");
        if landed_open_question(&text).is_some() || !specs::has_open_question(&text) {
            return;
        }
        let fenced = (0..lines.len()).any(|open| {
            matches!(lines[open], "```" | "~~~")
                && (open == 0 || lines[open - 1].is_empty())
                && lines[open + 1..]
                    .iter()
                    .any(|l| l.trim_start() == lines[open])
        });
        assert!(fenced, "sealed although main holds: {text:?}");
    };
    let mut lines = Vec::new();
    let mut walk = |length: usize, mut state: u64| {
        lines.clear();
        for _ in 0..length {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            lines.push(PIECES[(state >> 33) as usize % PIECES.len()]);
        }
        check(&lines);
        state
    };
    let mut seed = 7;
    for round in 0..150_000 {
        seed = walk(2 + round % 9, seed);
    }
    for first in PIECES {
        for second in PIECES {
            for third in PIECES {
                check(&[first, second, third]);
                for fourth in PIECES {
                    check(&[first, second, third, fourth]);
                }
            }
        }
    }
}

/// The same rule through the committed-packet boundary of the dry timer.
#[test]
fn landed_packets_hold_or_pass_by_the_rule() {
    for (md, held) in [
        ("## Open questions\n\nNone.\n### Rollout\nWhich host?", true),
        ("## Open questions\n\nNone.\n#12 is not settled.", true),
        (
            "- Item\n2. continued\nmore text\n\n  ~~~\n## Open questions\n\nWhich host?\n  ~~~",
            true,
        ),
        ("- ```\n  ## Open questions\n\n  Which host?", true),
        ("## Open questions\n\nNone.", false),
        (
            "## Examples\n\n```markdown\n## Open questions\nWhich host?\n```",
            false,
        ),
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
