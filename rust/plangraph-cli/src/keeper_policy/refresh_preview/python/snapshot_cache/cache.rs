//! Elect a committed generation and retain a single completed artifact.
#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;

use super::views::Views;
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// Event number, event hash and the deployment rows, which can change without an event.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::keeper_policy) struct Head(pub u64, pub Option<String>, pub Option<String>);

pub(in crate::keeper_policy) struct Generation {
    pub head: Head,
    /// Taken before the builder's reader pinned its database snapshot.
    pub reader_start: Instant,
    pub body: Vec<u8>,
    pub file: Vec<u8>,
    pub signature: Option<Vec<u8>>,
    pub(in crate::keeper_policy) views: Views,
    pub(super) reads: super::reads::Reads,
}

/// The first head one request saw, which every generation it takes must reach.
#[derive(Clone)]
pub(in crate::keeper_policy) struct Required {
    head: Head,
    read_at: Instant,
}

impl Required {
    pub(in crate::keeper_policy) fn new(head: &Head) -> Self {
        Self {
            head: head.clone(),
            read_at: Instant::now(),
        }
    }

    /// Deployment marks have no order of their own, so at one event number only the whole head
    /// or a reader that started after this request's read is as new as the request.
    fn reached_by(&self, generation: &Generation) -> bool {
        let (need, have) = (&self.head, &generation.head);
        have == need
            || have.0 > need.0
            || have.0 == need.0 && have.1 == need.1 && generation.reader_start > self.read_at
    }
}

#[derive(Default)]
pub(in crate::keeper_policy) struct Cache {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    observed: Option<(Head, Instant)>,
    complete: Option<Arc<Generation>>,
    flight: Option<Arc<Flight>>,
}

pub(in crate::keeper_policy) struct Flight {
    pub(super) head: Head,
    outcome: Mutex<Option<bool>>,
    changed: Condvar,
}

pub(in crate::keeper_policy) enum Admission<'a> {
    Hit(Arc<Generation>),
    Build(Build<'a>),
    Wait(Arc<Flight>),
    Stale,
    Lineage,
}

impl Cache {
    /// Record what the server knew before starting the committed head read.
    pub(super) fn observed(&self) -> Option<Head> {
        self.state
            .lock()
            .unwrap()
            .observed
            .as_ref()
            .map(|(head, _)| head.clone())
    }

    /// Distinguish a live regression from a reader pinned before a concurrent commit.
    pub(super) fn regressed(&self, head: &Head, start: Instant) -> bool {
        self.state
            .lock()
            .unwrap()
            .observed
            .as_ref()
            .is_some_and(|(prior, sampled)| prior.0 > head.0 && *sampled <= start)
    }

    /// Share one in-flight capture.
    pub(in crate::keeper_policy) fn admit(&self, head: &Head) -> Admission<'_> {
        let mut state = self.state.lock().unwrap();
        if let Some((observed, _)) = &state.observed {
            if head.0 < observed.0 {
                return Admission::Stale;
            }
            if head.0 == observed.0 && head.1 != observed.1 {
                return Admission::Lineage;
            }
        }
        if state
            .observed
            .as_ref()
            .is_none_or(|(observed, _)| head != observed)
        {
            state.observed = Some((head.clone(), Instant::now()));
        }
        if let Some(complete) = &state.complete {
            if &complete.head == head {
                return Admission::Hit(Arc::clone(complete));
            }
        }
        if let Some(flight) = &state.flight {
            return Admission::Wait(Arc::clone(flight));
        }
        let flight = Arc::new(Flight {
            head: head.clone(),
            outcome: Mutex::new(None),
            changed: Condvar::new(),
        });
        state.flight = Some(Arc::clone(&flight));
        Admission::Build(Build {
            cache: self,
            flight,
            finished: false,
        })
    }

    /// A direct reader can reuse only a finished artifact for its own committed view.
    pub(super) fn finished(&self, head: &Head) -> Option<Arc<Generation>> {
        self.kept(head, |value| &value.head == head)
    }

    /// The kept generation, when it is new enough for the request.
    pub(in crate::keeper_policy) fn completed(
        &self,
        required: &Required,
    ) -> Option<Arc<Generation>> {
        self.kept(&required.head, |value| required.reached_by(value))
    }

    /// The kept generation, when its reader started at most `max_age` ago.
    pub(in crate::keeper_policy) fn recent(
        &self,
        head: &Head,
        max_age: Duration,
    ) -> Option<Arc<Generation>> {
        self.kept(head, |value| value.reader_start.elapsed() <= max_age)
    }

    /// Nothing is served to a reader whose head forks from the observed one; `admit` names it.
    fn kept(
        &self,
        head: &Head,
        accept: impl FnOnce(&Generation) -> bool,
    ) -> Option<Arc<Generation>> {
        let state = self.state.lock().unwrap();
        let forked = state
            .observed
            .as_ref()
            .is_some_and(|(seen, _)| seen.0 == head.0 && seen.1 != head.1);
        state
            .complete
            .as_ref()
            .filter(|value| !forked && accept(value))
            .cloned()
    }
}

impl Flight {
    /// Wait for a builder to finish or an HTTP follower's total budget to expire.
    pub(in crate::keeper_policy) fn wait(&self, deadline: Option<Instant>) -> Option<bool> {
        let outcome = self.outcome.lock().unwrap();
        match deadline {
            Some(end) => {
                *self
                    .changed
                    .wait_timeout_while(
                        outcome,
                        end.saturating_duration_since(Instant::now()),
                        |value| value.is_none(),
                    )
                    .unwrap()
                    .0
            }
            None => *self
                .changed
                .wait_while(outcome, |value| value.is_none())
                .unwrap(),
        }
    }
}

/// Below the CLI's 15 s request timeout. No client repeats a snapshot 503, so a follower
/// waits for the build in flight instead of refusing while the client still listens.
pub(super) const HTTP_WAIT: Duration = Duration::from_secs(12);

pub(in crate::keeper_policy) struct Build<'a> {
    cache: &'a Cache,
    flight: Arc<Flight>,
    finished: bool,
}

impl Build<'_> {
    /// Keep the newest successful generation by event number, also when a commit overtook it.
    pub(in crate::keeper_policy) fn finish(mut self, generation: Generation) -> Arc<Generation> {
        let generation = Arc::new(generation);
        let mut state = self.cache.state.lock().unwrap();
        let newer = state.complete.as_ref().is_none_or(|kept| {
            (generation.head.0, generation.reader_start) >= (kept.head.0, kept.reader_start)
        });
        let retired = newer
            .then(|| state.complete.replace(Arc::clone(&generation)))
            .flatten();
        state.flight = None;
        drop(state);
        self.finished = true;
        *self.flight.outcome.lock().unwrap() = Some(true);
        self.flight.changed.notify_all();
        drop(retired);
        generation
    }
}

impl Drop for Build<'_> {
    /// Release followers on all failed capture and encoding exits.
    fn drop(&mut self) {
        if !self.finished {
            let mut state = self.cache.state.lock().unwrap();
            state.flight = None;
            *self.flight.outcome.lock().unwrap() = Some(false);
            self.flight.changed.notify_all();
        }
    }
}

use super::{
    bridge::{Exception, SnapshotResult},
    Object, Python, Raw, Result as BridgeResult,
};
use std::ffi::CStr;

const OWNER: &CStr = c"plangraph.native_snapshot_cache";

pub(super) struct Owner<'py> {
    _capsule: Object<'py>,
    cache: *const Cache,
}

impl Owner<'_> {
    /// Borrow the cache while this request retains its capsule.
    pub(super) fn cache(&self) -> &Cache {
        unsafe { &*self.cache }
    }
}

/// Atomically attach the empty native owner to this server's instance dictionary.
pub(super) fn owner<'py>(py: &'py Python, server: &Object<'py>) -> BridgeResult<Owner<'py>> {
    let dictionary = server.attr("__dict__")?;
    let name = py.text("_native_snapshot_cache")?;
    // Direct dictionary operations on the known instance do not invoke Python hooks.
    let mut raw = unsafe { (py.0.dict_item)(dictionary.value, name.value) };
    if raw.is_null() {
        let state = Box::into_raw(Box::new(Cache::default()));
        raw = unsafe { (py.0.capsule)(state.cast(), OWNER.as_ptr(), drop_owner) };
        if raw.is_null() {
            unsafe { drop(Box::from_raw(state)) };
            return Err(py.error("allocate snapshot cache"));
        }
        let capsule = py.object(raw, "snapshot cache")?;
        if unsafe { (py.0.dict_set)(dictionary.value, c"_native_snapshot_cache".as_ptr(), raw) }
            != 0
        {
            return Err(py.error("install snapshot cache"));
        }
        return Ok(Owner {
            _capsule: capsule,
            cache: state,
        });
    }
    let state = unsafe { (py.0.capsule_pointer)(raw, OWNER.as_ptr()) };
    if state.is_null() {
        return Err(py.error("read snapshot cache"));
    }
    unsafe { (py.0.incref)(raw) };
    Ok(Owner {
        _capsule: py.object(raw, "snapshot cache")?,
        cache: state.cast(),
    })
}

/// Free native data with its server and any outstanding bridge references.
unsafe extern "C" fn drop_owner(raw: Raw) {
    if let Some(api) = super::super::CALLBACK_API.get() {
        let state = unsafe { (api.capsule_pointer)(raw, OWNER.as_ptr()) }.cast::<Cache>();
        if !state.is_null() {
            unsafe { drop(Box::from_raw(state)) };
        }
    }
}

/// Convert retained bytes directly to the HTTP or file writer's bytes object.
pub(super) fn bytes<'py>(py: &'py Python, data: &[u8]) -> BridgeResult<Object<'py>> {
    py.object(
        unsafe { (py.0.bytes)(data.as_ptr().cast(), data.len() as isize) },
        "snapshot bytes",
    )
}

/// Capture graph and persisted fleet inputs in the same validated committed reader.
pub(super) fn capture<'py>(
    store: &Object<'py>,
    publication: &Object<'py>,
    conn: &Object<'py>,
    now: &Object<'py>,
    head: &Head,
) -> SnapshotResult<'py, super::reads::Captured<'py>> {
    Exception::call(&publication.attr("validate_reader")?, &[conn], &[])?;
    let captures_trains = head
        .2
        .as_deref()
        .is_some_and(|mark| mark.starts_with("read:"));
    let (graph, reads) = super::reads::capture(store, now, captures_trains)?;
    let field = |name| graph.method("__getitem__", &[&store.python.text(name)?]);
    if field("head_seq")?.decode_json::<u64>()? != head.0
        || field("head")?.decode_json::<Option<String>>()? != head.1
    {
        return Err("snapshot capture does not match the committed head".into());
    }
    Ok(super::reads::Captured {
        graph,
        reads,
        hosts: Exception::call(&store.attr("list_bus_hosts")?, &[], &[])?,
    })
}
