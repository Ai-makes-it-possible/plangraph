use super::*;
const SCHEMA: &str = include_str!("../tests/fixtures/memory.pg");
fn refused(e: &Envelope, schema: &str, want: Refusal) {
    assert_eq!(
        validate(e, &Capabilities::from_schema(schema)).unwrap_err(),
        want
    );
}
pub(super) fn fact() -> Envelope {
    Envelope {
        version: 1,
        project: "global".into(),
        kind: "Decision".into(),
        slug: "use-rust".into(),
        content: "Use typed facts".into(),
        source: Source {
            r#type: "file".into(),
            path: "notes.md".into(),
            hash: "h1".into(),
        },
        actor: "builder".into(),
        relations: vec![],
    }
}
#[test]
fn every_slug_rejects_routing_and_bad_grammar() {
    for field in 0..3 {
        for slug in ["routing-owner", "Bad!"] {
            let mut e = fact();
            e.relations.push(Relation {
                edge: "DecidedIn".into(),
                target_slug: "global".into(),
            });
            *[&mut e.project, &mut e.slug, &mut e.relations[0].target_slug][field] = slug.into();
            let want = if slug.starts_with("routing-") {
                Refusal::RoutingSlug
            } else if field == 0 {
                Refusal::InvalidProject
            } else {
                Refusal::InvalidSlug
            };
            refused(&e, SCHEMA, want);
        }
    }
}
#[test]
fn edges_require_live_kind_and_project_endpoints() {
    let mut e = fact();
    e.relations.push(Relation {
        edge: "ConstrainsProject".into(),
        target_slug: "global".into(),
    });
    refused(&e, SCHEMA, Refusal::MissingEdge);
    e.relations[0].edge = "DecidedIn".into();
    assert!(validate(&e, &Capabilities::from_schema(SCHEMA)).is_ok());
    for endpoints in ["Rule -> Project", "Decision -> Decision"] {
        let schema = SCHEMA.replace("Decision -> Project", endpoints);
        refused(&e, &schema, Refusal::MissingEdge);
    }
}
#[test]
fn all_kinds_and_global() {
    for kind in ["Decision", "Rule", "Convention", "Preference"] {
        let mut e = fact();
        e.kind = kind.into();
        let v = validate(&e, &Capabilities::from_schema(SCHEMA)).unwrap();
        assert_eq!(v.envelope().project, "global");
        assert!(!v.properties().is_empty());
        assert_eq!(v.hub_edge().is_empty(), kind == "Preference");
    }
}
#[test]
fn each_refusal() {
    type Case = (Refusal, fn(&mut Envelope));
    let cases: Vec<Case> = vec![
        (Refusal::UnsupportedVersion, |e| e.version = 2),
        (Refusal::UnknownKind, |e| e.kind = "Other".into()),
        (Refusal::Task, |e| e.kind = "Task".into()),
        (Refusal::RoutingSlug, |e| e.slug = "routing-owner".into()),
        (Refusal::InvalidProject, |e| e.project.clear()),
        (Refusal::InvalidProject, |e| e.project = "Bad Hub".into()),
        (Refusal::InvalidSlug, |e| e.slug.clear()),
        (Refusal::InvalidSlug, |e| e.slug = "Bad!".into()),
        (Refusal::MissingSourceHash, |e| e.source.hash.clear()),
        (Refusal::MissingEdge, |e| {
            e.relations.push(Relation {
                edge: "Absent".into(),
                target_slug: "other".into(),
            })
        }),
    ];
    for (want, edit) in cases {
        let mut e = fact();
        edit(&mut e);
        refused(&e, SCHEMA, want);
    }
}
#[test]
fn live_schema_gates_every_mapped_property() {
    for m in V1 {
        for (property, _) in m.2 {
            let mut caps = Capabilities::from_schema(SCHEMA);
            caps.nodes.get_mut(m.0).unwrap().remove(*property);
            let mut e = fact();
            if m.0 != "Project" {
                e.kind = m.0.into();
            }
            assert_eq!(
                validate(&e, &caps).unwrap_err(),
                Refusal::MissingProperty(m.0, property)
            );
        }
    }
    let mut e = fact();
    e.kind = "Preference".into();
    e.relations.push(Relation {
        edge: V1[2].1.into(),
        target_slug: "global".into(),
    });
    refused(&e, SCHEMA, Refusal::MissingEdge);
    let schema = SCHEMA.replace("node Decision {", "node Removed {");
    refused(&fact(), &schema, Refusal::MissingType("Decision"));
    let schema = SCHEMA.replace("edge DecidedIn:", "edge Removed:");
    refused(&fact(), &schema, Refusal::MissingEdge);
}
#[test]
fn secrets_in_every_text_field_are_payload_free() {
    let secrets = [
        format!("{}{}", "sk-", "privatevalue123"),
        format!("Bearer {}", "a1".repeat(12)),
        format!(
            "{}PRIVATE KEY-----\nprivate\n-----END PRIVATE KEY-----",
            "-----BEGIN "
        ),
    ];
    for secret in secrets {
        for field in 0..10 {
            let mut e = fact();
            e.relations.push(Relation {
                edge: "Supersedes".into(),
                target_slug: "old".into(),
            });
            let r = &mut e.relations[0];
            *[
                &mut e.project,
                &mut e.kind,
                &mut e.slug,
                &mut e.content,
                &mut e.source.r#type,
                &mut e.source.path,
                &mut e.source.hash,
                &mut e.actor,
                &mut r.edge,
                &mut r.target_slug,
            ]
            .into_iter()
            .nth(field)
            .unwrap() = secret.clone();
            let err = validate(&e, &Capabilities::from_schema(SCHEMA)).unwrap_err();
            assert_eq!(err, Refusal::Secret);
            assert_eq!(format!("{err}"), "Secret");
            assert_eq!(format!("{err:?}"), "Secret");
        }
    }
}

#[test]
fn memory_accepts_operational_prose_but_refuses_credentials() {
    let caps = Capabilities::from_schema(SCHEMA);
    let mut e = fact();
    // Synthetic examples model the reported false positives without copying memory files.
    for text in [
        "ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION",
        "local/share/plangraph/handoffs/20261214/notes.md",
        "writers-from-main-beat-successor-20261212",
        "origin/feature/measure-context-per-run-20261214",
        "TOKEN_BUDGET=bounded for the first turn",
        "TOKEN_COUNT=12 in the example",
        "secret: configured through the service",
        "CHANGE-TO-CHECKPOINT-RECOVERY-WITH-MULTIPLE-RUNNERS",
        "MIGRATE-SCHEDULED-SCAN-AND-KEEP-RECEIPTS-2026",
        "RUN-MEMORY-REPLAY-WHEN-THE-TRANSPORT-RECOVERS",
        "WAIT-UNTIL-SNAPSHOT-HAS-THE-VERIFIED-RECORD",
        "PUBLISH-BEFORE-READING-SAVED-STATE-FOR-VERIFICATION",
        "CHECK-LAG-WITH-AN-INJECTED-NOW-AND-NO-SLEEP",
        "docs/examples/memory/memory-scan-notes-20260201.md",
        "crates/memory/tests/fixtures/repository-case-20261204",
        "refs/heads/feature/retry-pending-files-20261212",
        "fixtures/notes/memory-scan/memory-scan-notes-20261213.md",
        "memory-writer-retries-on-verified-readback-20261211",
        "session-instructions-start-at-newest-base-20261210",
        "test-selector-carries-new-files-through-run-20261209",
        "replay-after-receipt-on-worker-restart-20261208",
    ] {
        e.content = text.into();
        assert!(validate(&e, &caps).is_ok(), "{text}");
    }
    let random = [
        "aH7mQ9", "XT4cPe", "1DWq6Z", "3fY2Ls", "UJ0bgR", "5NvK8w", "eC9d",
    ]
    .concat();
    for text in [
        random.clone(),
        format!("repo/subdir/{random}"),
        format!("PASSWORD={}!", "short-test"),
        format!("TOKEN_MODE=normal PASSWORD={}", "short-test"),
        format!("TOKEN_MODE={} for the service", "fixture-value"),
        format!("TOKEN_COUNT={} for the service", "fixture-value"),
        format!("API_KEY_FILE={}", "fixture-value"),
        format!("password: {} for later", "short-test"),
        format!("API_KEY=\"{}\"", "synthetic"),
        format!("{}{}", "ghp_", "a".repeat(24)),
        format!(
            "{}{}.{}.{}",
            "eyJ",
            "a".repeat(8),
            "b".repeat(8),
            "c".repeat(8)
        ),
    ] {
        e.content = text;
        assert_eq!(validate(&e, &caps).unwrap_err(), Refusal::Secret);
    }
}

/// Refuse literal tails after an otherwise allowed setting or prose prefix.
#[test]
fn beta_regression_secret_assignment() {
    for text in ["password: configured sample", "TOKEN_MODE=normal sample"] {
        assert!(crate::secret::contains(text));
    }
}

/// Detect a mixed-character token even when it has internal separators.
#[test]
fn beta_regression_segmented_tokens() {
    let pieces = ["aH7mQ9XT4cPe1DWq6Z3fY", "2LsUJ0bgR5NvK8weC9d9"];
    for separator in ["_", "-", "/", "."] {
        assert!(crate::secret::contains(&pieces.join(separator)));
    }
}
