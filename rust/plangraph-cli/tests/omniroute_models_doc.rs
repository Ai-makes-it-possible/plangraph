/// Keep the generated table as the reference for routing and identify the contributor exception.
#[test]
fn routing_guide_describes_unavailable_and_training_legs() {
    let guide = include_str!("../../../deploy/omniroute/clients/models.md");
    let (_, narrative) = guide
        .split_once("<!-- AUTOOS-MANAGED-END models-doc -->")
        .unwrap();
    let privacy = narrative.split_once("**Sensitive data work:**").unwrap().1;
    let privacy = privacy.split("\n\n").next().unwrap();
    for detail in ["l1-orchestrator-clean", "trains by contract", "unavailable"] {
        assert!(
            privacy.contains(detail),
            "missing {detail:?} in {privacy:?}"
        );
    }
    assert!(!narrative.contains("flowchart TB"));
    assert!(!narrative
        .lines()
        .any(|line| line.starts_with("| `l1-orchestrator` | cheap | 1M |")));
}

#[test]
fn effort_rows_have_the_columns_required_by_their_header() {
    let guide = include_str!("../../../deploy/omniroute/clients/models.md");
    let (_, table) = guide
        .split_once("| Model | Direct ref | Proven efforts | Marginal cost | Privacy |\n")
        .unwrap();
    for row in table.lines().take_while(|line| line.starts_with('|')) {
        assert_eq!(row.split('|').count(), 7, "{row}");
    }
}
