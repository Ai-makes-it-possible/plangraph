//! Time to merge: one value per pull request, from the old lander's rows and the queue lookup.
use super::*;
use crate::throughput::database::table_exists;

/// The pull request numbers of an old lander row's parts; 0 is none.
fn old_parts(parts: &str) -> impl Iterator<Item = u64> {
    serde_json::from_str::<Vec<Value>>(parts)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|part| {
            part.as_u64()
                .or_else(|| part["pr"].as_u64())
                .or_else(|| part.as_str()?.parse().ok())
        })
        .filter(|pr| *pr > 0)
}

impl Charts {
    /// A row of the old lander gives build start to landing; a queue pull request gives ready for
    /// review to merged. A pull request an old row measured is not counted a second time.
    pub(super) fn read_merge_time(
        &mut self,
        db: &Connection,
        repo: &str,
        start: i64,
        until: i64,
        scope: &Dimensions,
    ) {
        if self.add_merge_times(db, repo, start..until, scope).is_err() {
            self.merge_time.missing = "The merge time stores could not be read.";
        }
    }

    fn add_merge_times(
        &mut self,
        db: &Connection,
        repo: &str,
        window: std::ops::Range<i64>,
        scope: &Dimensions,
    ) -> Result<(), String> {
        let exists = |name| table_exists(db, name).map_err(|error| error.to_string());
        let mut counted = BTreeSet::new();
        let mut add = |at: i64, seconds: i64| {
            self.merge_time
                .add(scope.clone(), point(at, seconds as f64));
            note(&mut self.merge_time.through, at);
        };
        if exists("landing")? {
            let rows = query(
                db,
                "SELECT parts, unixepoch(build_started_at) AS began, unixepoch(landed_at) AS landed
                 FROM landing WHERE repo COLLATE NOCASE=?1 ORDER BY landed, landed_sha",
                repo,
            )?;
            for row in rows {
                let Some((began, landed)) = row["began"].as_i64().zip(row["landed"].as_i64())
                else {
                    continue;
                };
                // Only a landing inside the span marks its pull requests as measured.
                if landed < began || !window.contains(&landed) {
                    continue;
                }
                for pr in old_parts(row["parts"].as_str().unwrap_or_default()) {
                    if counted.insert(pr) {
                        add(landed, landed - began);
                    }
                }
            }
        }
        if exists("throughput_pr_time")? {
            let rows = query(
                db,
                "SELECT pr, ready, merged FROM throughput_pr_time WHERE repo COLLATE NOCASE=?1 ORDER BY merged, pr",
                repo,
            )?;
            for row in rows {
                let Some((ready, merged)) = row["ready"].as_i64().zip(row["merged"].as_i64())
                else {
                    continue;
                };
                let number = row["pr"].as_u64().filter(|pr| *pr > 0);
                if merged >= ready
                    && window.contains(&merged)
                    && number.is_some_and(|pr| counted.insert(pr))
                {
                    add(merged, merged - ready);
                }
            }
        }
        if exists("throughput_landing_membership_gap")? {
            let waiting = query(
                db,
                &format!(
                    "SELECT COUNT(*) AS n FROM throughput_landing_membership_gap
                     WHERE repo COLLATE NOCASE=?1 AND reason='queue_association_unavailable'
                     AND observed_at>={} AND observed_at<{}",
                    window.start, window.end
                ),
                repo,
            )?;
            if let Some(n) = waiting[0]["n"].as_u64().filter(|n| *n > 0) {
                let waiting = match n {
                    1 => "landing in this span still waits for its",
                    _ => "landings in this span still wait for their",
                };
                self.merge_time.reason = Some(format!("{n} {waiting} pull request answer."));
            }
        }
        Ok(())
    }
}
