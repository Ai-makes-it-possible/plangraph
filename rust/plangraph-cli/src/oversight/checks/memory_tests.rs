use super::*;

fn reading(host: &str, free: u64, name: &str) -> Reading {
    Reading {
        host: host.to_owned(),
        mem_total_mb: 100,
        mem_available_mb: free,
        swap_total_mb: 20,
        swap_free_mb: 1,
        top_rss: vec![Rss {
            pid: 1,
            name: name.to_owned(),
            rss_mb: 30,
        }],
    }
}

#[test]
fn memory_split_names_the_loaded_and_spare_hosts_and_top_processes() {
    let low = reading("busy", 24, "fixture-compiler");
    assert!(signals(&[
        reading("busy", 25, "fixture-compiler"),
        reading("spare", 76, "fixture-runner")
    ])
    .is_empty());
    assert!(signals(&[low.clone(), reading("spare", 75, "fixture-runner")]).is_empty());
    let findings = signals(&[low, reading("spare", 76, "fixture-runner")]);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].subject, "busy");
    assert!(findings[0].summary.contains("fixture-compiler"));
    assert_eq!(findings[0].evidence["spare"]["host"], "spare");
    assert_eq!(findings[0].evidence["constrained"]["swap_free_mb"], 1);
}
