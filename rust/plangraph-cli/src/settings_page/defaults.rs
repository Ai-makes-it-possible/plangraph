//! Defaults that the code holds, read from the code.

/// The default of a key of a repository file, where the program that reads it has one.
pub(super) fn of(file: &str, key: &[String]) -> Option<String> {
    let key = key.join(".");
    match file {
        "deploy/feeder/policy.toml" => feeder(&key),
        "deploy/systemd/render.env.example" => {
            (key == "PLANGRAPH_ALARM_ITEM").then(|| crate::live_page::STUCK_ITEM.into())
        }
        "examples/site.toml.example" => site(&key),
        _ => None,
    }
}

/// The default of one key of the site file.
fn site(key: &str) -> Option<String> {
    let site = crate::site::config::SiteConfig::default();
    Some(match key {
        "host_run.repo" => site.host_run.repo,
        "host_run.base" => site.host_run.base,
        "host_run.jobs" => site.host_run.jobs.to_string(),
        "host_run.tail_lines" => site.host_run.tail_lines.to_string(),
        "keeper.timeout_s" => site.keeper.timeout_s.to_string(),
        "resume.stale_minutes" => site.resume.stale_minutes.to_string(),
        "lane_cleanup.max_deletes" => site.lane_cleanup.max_deletes.to_string(),
        _ => return None,
    })
}

/// The default of one key of the feeder policy.
fn feeder(key: &str) -> Option<String> {
    let policy = crate::feeder::Policy::default();
    let number = |value: &dyn std::fmt::Display| value.to_string();
    Some(match key {
        "ram_per_run_bytes" => number(&policy.ram_per_run_bytes),
        "ram_floor_bytes" => number(&policy.ram_floor_bytes),
        "windows_ram_floor_bytes" => number(&policy.windows_ram_floor_bytes),
        "disk_floor_bytes" => number(&policy.disk_floor_bytes),
        "quota_floor_percent" => number(&policy.quota_floor_percent),
        "cpu_pressure_max_percent" => number(&policy.cpu_pressure_max_percent),
        "facts_max_age_seconds" => number(&policy.facts_max_age_seconds),
        "quota_max_age_seconds" => number(&policy.quota_max_age_seconds),
        "quota_facts_max_age_seconds" => number(&policy.quota_facts_max_age_seconds),
        "estimate_tokens" => number(&policy.estimate_tokens),
        "batch_max_items" => number(&policy.batch_max_items),
        "tick_budget_seconds" => number(&policy.tick_budget_seconds),
        "barren_window_runs" => number(&policy.barren_window_runs),
        "barren_pause_runs" => number(&policy.barren_pause_runs),
        "barren_family_pause_runs" => number(&policy.barren_family_pause_runs),
        host => number(policy.max_writers.get(host.strip_prefix("max_writers.")?)?),
    })
}
