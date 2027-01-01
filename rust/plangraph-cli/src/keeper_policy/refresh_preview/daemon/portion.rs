//! Walk the close pages in bounded portions and keep the position between passes.
use super::Result;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Time one applying pass spends on pages; the request limit stays far above it.
pub(super) const PORTION: Duration = Duration::from_secs(90);

/// The last key whose page finished, stored beside the cursor state.
pub(super) struct Position(PathBuf);

impl Position {
    pub(super) fn beside(cursor_state: &Path) -> Self {
        let name = cursor_state
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        Self(cursor_state.with_file_name(format!("{name}.position")))
    }

    /// A missing or unreadable file starts the walk at the first key.
    pub(super) fn read(&self) -> Option<String> {
        let text = fs::read_to_string(&self.0).ok()?;
        let key = text.trim();
        (!key.is_empty()).then(|| key.to_owned())
    }

    fn store(&self, key: &str) -> Result<()> {
        let temporary = self.0.with_extension("position.tmp");
        fs::write(&temporary, format!("{key}\n"))
            .and_then(|()| fs::rename(&temporary, &self.0))
            .map_err(|error| format!("store merge close position: {error}"))
    }

    fn clear(&self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// How far one pass got.
pub(super) struct Walk {
    /// The key after which the next pass goes on; `None` when the whole list was looked at.
    pub(super) next: Option<String>,
}

/// Call `page` with the cursor until the list ends or the portion is used up. The position is
/// stored after every page, so a pass that is cut loses no page.
pub(super) fn walk(
    start: Option<String>,
    budget: Duration,
    position: &Position,
    now: impl Fn() -> Instant,
    mut page: impl FnMut(Option<&str>) -> Result<Option<String>>,
) -> Result<Walk> {
    let begun = now();
    let mut after = start;
    loop {
        let Some(next) = page(after.as_deref())? else {
            position.clear();
            return Ok(Walk { next: None });
        };
        if next.is_empty() || after.as_deref().is_some_and(|prior| prior >= next.as_str()) {
            return Err("Keeper close cursor did not advance".into());
        }
        position.store(&next)?;
        if now().saturating_duration_since(begun) >= budget {
            return Ok(Walk { next: Some(next) });
        }
        after = Some(next);
    }
}

/// The whole list in one pass, for requests that take no position.
pub(super) fn walk_all(
    page: &mut impl FnMut(Option<&str>) -> Result<Option<String>>,
) -> Result<()> {
    let mut after = None::<String>;
    while let Some(next) = page(after.as_deref())? {
        if next.is_empty() || after.as_deref().is_some_and(|prior| prior >= next.as_str()) {
            return Err("Keeper close cursor did not advance".into());
        }
        after = Some(next);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// 517 keys of 25 per page, each page taking ten fake seconds.
    fn run(position: &Position, clock: &Cell<Duration>, seen: &mut Vec<usize>) -> Walk {
        let origin = Instant::now();
        let start = position.read();
        walk(
            start,
            Duration::from_secs(90),
            position,
            || origin + clock.get(),
            |after| {
                let first = after.map_or(0, |key| key.parse::<usize>().unwrap() + 1);
                clock.set(clock.get() + Duration::from_secs(10));
                let last = (first + 25).min(517);
                seen.extend(first..last);
                Ok((last < 517).then(|| format!("{:04}", last - 1)))
            },
        )
        .unwrap()
    }

    #[test]
    fn five_hundred_seventeen_items_end_over_several_portions_and_each_gets_a_turn() {
        let dir = tempfile::tempdir().unwrap();
        let position = Position::beside(&dir.path().join("cursors.json"));
        let (mut seen, mut passes) = (Vec::new(), 0);
        loop {
            let clock = Cell::new(Duration::ZERO);
            passes += 1;
            let walked = run(&position, &clock, &mut seen);
            assert!(
                clock.get() <= Duration::from_secs(90),
                "a portion stays bounded"
            );
            if walked.next.is_none() {
                break;
            }
            assert!(passes < 10);
        }
        assert!(passes > 1);
        assert_eq!(seen, (0..517).collect::<Vec<_>>());
        assert_eq!(position.read(), None);
    }

    #[test]
    fn a_cut_pass_loses_no_page() {
        let dir = tempfile::tempdir().unwrap();
        let position = Position::beside(&dir.path().join("cursors.json"));
        let origin = Instant::now();
        let mut pages = 0;
        let cut = walk(
            None,
            Duration::from_secs(90),
            &position,
            || origin,
            |_| {
                pages += 1;
                if pages == 3 {
                    return Err("request cut".into());
                }
                Ok(Some(format!("{:04}", pages * 25 - 1)))
            },
        );
        assert!(cut.is_err());
        assert_eq!(position.read().as_deref(), Some("0049"));
    }
}
