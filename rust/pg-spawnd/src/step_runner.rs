//! Runs the per-batch step list of the batch step contract (`pg_worker_core::batch_steps`).
//!
//! The runner owns the order: claim, worktree, write, then fast checks and review with fix
//! rounds until a review accepts, then push, CI class and landing handover. Every attempt of every
//! step becomes one contract row (`StepAttempt`) that is validated by the contract itself
//! before it is recorded, so a stage row exists per step and the list can be resumed.
//! What a step does is behind `StepActions`; deterministic and agent steps use one seam.

use pg_worker_core::batch_steps::{BatchSteps, ResultOf, Stage, Step, StepAttempt};

#[path = "step_runner_state.rs"]
mod state;
use state::State;

#[path = "step_runner_ports.rs"]
mod ports;
pub use ports::{ReviewAttempt, StageSink, StepActions};

pub const BATCH_REVIEW_TOO_LARGE: &str =
    "batch exceeds the limit of one review; split batch review is unavailable";
pub const BATCH_REVIEW_PAIR_REQUIRED: &str =
    "batch review policy requires two independent readers; two families are unavailable";
pub const REVIEW_TRIES: usize = 3;

enum Attempt {
    Row(Step),
    Waiting { head: String, reason: String },
    Poll(chrono::DateTime<chrono::Utc>),
}

/// What the batch starts from. All of it is data from the caller.
#[derive(Clone, Debug)]
pub struct Inputs {
    pub repo: String,
    pub batch_key: String,
    pub items: Vec<String>,
    pub base: String,
    pub brief: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Attempts of one step before the batch stops.
    pub attempts: u32,
    /// Review rounds that may end in a fix (the writer round cap).
    pub fix_rounds: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            attempts: 2,
            fix_rounds: 8,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Waiting {
        head: String,
        reason: String,
    },
    Queued {
        head: String,
        pr: u64,
    },
    /// CI classified the head red; the autofix item decides what follows.
    CiRed {
        head: String,
        pr: u64,
    },
    Failed {
        step: &'static str,
        step_index: usize,
        reason: String,
    },
    FixRoundsExhausted {
        rounds: u32,
    },
    /// The sink could not keep the list; resuming would lose the rows after the last save.
    NotSaved {
        step_index: usize,
        reason: String,
    },
    /// An action returned output the contract refuses; nothing was recorded for it.
    Invalid {
        step: &'static str,
        step_index: usize,
        reason: String,
    },
}

/// Wraps an action result; the contract refuses a failed attempt without a reason.
fn wrap<T>(result: Result<T, String>) -> ResultOf<T> {
    match result {
        Ok(output) => ResultOf::Completed { output },
        Err(reason) if reason.trim().is_empty() => ResultOf::Failed {
            reason: "step failed without a reason".into(),
        },
        Err(reason) => ResultOf::Failed { reason },
    }
}

/// The step type name, also the key of its stage row.
pub fn step_name(step: &Step) -> &'static str {
    match step {
        Step::Claim { .. } => "claim",
        Step::Worktree { .. } => "worktree",
        Step::Write { .. } => "write",
        Step::FastChecks { .. } => "fast_checks",
        Step::Review { .. } => "review",
        Step::Fix { .. } => "fix",
        Step::Push { .. } => "push",
        Step::CiClass { .. } => "ci_class",
        Step::Handover { .. } => "handover",
    }
}

fn failure(step: &Step) -> Option<&str> {
    macro_rules! failed {
        ($result:expr) => {
            match $result {
                ResultOf::Failed { reason } => Some(reason.as_str()),
                ResultOf::Completed { .. } => None,
            }
        };
    }
    match step {
        Step::Claim { result, .. } => failed!(result),
        Step::Worktree { result, .. } => failed!(result),
        Step::Write { result, .. } => failed!(result),
        Step::FastChecks { result, .. } => failed!(result),
        Step::Review { result, .. } => failed!(result),
        Step::Fix { result, .. } => failed!(result),
        Step::Push { result, .. } => failed!(result),
        Step::CiClass { result, .. } => failed!(result),
        Step::Handover { result, .. } => failed!(result),
    }
}

/// Where the list stands: the state, and the step index and attempt the next row gets.
struct Progress {
    state: State,
    index: usize,
    attempt: u32,
    fix_rounds: u32,
}

impl Progress {
    /// Move on after a recorded step, or count one more attempt; true when it moved on.
    fn advance(&mut self, step: &Step) -> bool {
        let Some(next) = self.state.after(step) else {
            self.attempt += 1;
            return false;
        };
        if matches!(next, State::Fix { .. }) {
            self.fix_rounds += 1;
        }
        self.state = next;
        self.index += 1;
        self.attempt = 1;
        true
    }
}

pub struct Runner {
    inputs: Inputs,
    limits: Limits,
    steps: BatchSteps,
    progress: Progress,
    last_end: i64,
}

impl Runner {
    pub fn new(inputs: Inputs, limits: Limits) -> Self {
        let steps = BatchSteps {
            version: pg_worker_core::batch_steps::VERSION,
            repo: inputs.repo.clone(),
            batch_key: inputs.batch_key.clone(),
            rows: Vec::new(),
        };
        Self::resume(inputs, limits, steps).expect("an empty step list is valid")
    }

    /// Continue from a recorded prefix. The contract validates it and the same transition
    /// function replays it, so a resumed batch is in the state a live one would be in.
    /// Inputs already recorded in the prefix must match the caller's inputs.
    pub fn resume(inputs: Inputs, limits: Limits, steps: BatchSteps) -> Result<Self, String> {
        steps.validate()?;
        if steps.repo != inputs.repo || steps.batch_key != inputs.batch_key {
            return Err("recorded steps belong to another repo or batch".into());
        }
        let mut progress = Progress {
            state: State::Claim,
            index: 0,
            attempt: 1,
            fix_rounds: 0,
        };
        let mut last_end = i64::MIN;
        for row in &steps.rows {
            let mismatch = match &row.step {
                Step::Claim { items, .. } if items != &inputs.items => Some("items"),
                Step::Worktree { base, .. } if base != &inputs.base => Some("base"),
                Step::Write { brief, .. } if brief != &inputs.brief => Some("brief"),
                _ => None,
            };
            if let Some(field) = mismatch {
                return Err(format!(
                    "recorded step {} has different {field}",
                    row.stage.step_index
                ));
            }
            last_end = row.stage.ended_at_ms;
            progress.advance(&row.step);
        }
        Ok(Self {
            inputs,
            limits,
            steps,
            progress,
            last_end,
        })
    }

    pub fn steps(&self) -> &BatchSteps {
        &self.steps
    }

    /// Bind an unfinished intent to the next attempt of the durable prefix.
    #[cfg(target_os = "linux")]
    pub(super) fn pending(&self, step: &str, index: usize, attempt: u32) -> bool {
        use State::*;
        let name = match &self.progress.state {
            Claim => "claim",
            Worktree { .. } => "worktree",
            Write { .. } => "write",
            FastChecks { .. } => "fast_checks",
            Review { .. } => "review",
            Fix { .. } => "fix",
            Push { .. } => "push",
            CiClass { .. } => "ci_class",
            Handover { .. } => "handover",
            Queued { .. } | Red { .. } => return false,
        };
        (name, self.progress.index, self.progress.attempt) == (step, index, attempt)
    }

    /// Report a terminal outcome from the saved prefix without opening another step.
    pub fn terminal(&self) -> Option<Outcome> {
        if let Some(row) = self.steps.rows.last() {
            if let Some(reason) = failure(&row.step).filter(|reason| {
                (matches!(row.step, Step::Review { .. }) && self.review_exhausted(row, reason))
                    || reason.starts_with("gate timed out:")
                    || matches!(*reason, BATCH_REVIEW_TOO_LARGE | BATCH_REVIEW_PAIR_REQUIRED)
            }) {
                return Some(Outcome::Failed {
                    step: step_name(&row.step),
                    step_index: row.stage.step_index,
                    reason: reason.into(),
                });
            }
        }
        match &self.progress.state {
            State::Queued { head, pr } => Some(Outcome::Queued {
                head: head.clone(),
                pr: *pr,
            }),
            State::Red { head, pr } => Some(Outcome::CiRed {
                head: head.clone(),
                pr: *pr,
            }),
            State::Fix { .. } if self.progress.fix_rounds > self.limits.fix_rounds => {
                Some(Outcome::FixRoundsExhausted {
                    rounds: self.limits.fix_rounds,
                })
            }
            _ => None,
        }
    }

    /// Count stale-basis answers separately from ordinary errors on the current review step.
    fn review_exhausted(&self, last: &StepAttempt, reason: &str) -> bool {
        let stale = reason.starts_with("base_stale:");
        let limit = if stale {
            REVIEW_TRIES
        } else {
            self.limits.attempts as usize
        };
        self.steps
            .rows
            .iter()
            .rev()
            .take_while(|row| row.stage.step_index == last.stage.step_index)
            .filter(|row| {
                failure(&row.step).is_some_and(|reason| reason.starts_with("base_stale:") == stale)
            })
            .take(limit)
            .count()
            >= limit
    }

    /// Run the current step once using the recorded inputs, or settle a deferred review.
    fn attempt_step(
        &self,
        actions: &mut dyn StepActions,
        sink: &mut dyn StageSink,
    ) -> Result<Attempt, String> {
        macro_rules! attempt {
            ($name:literal, $action:expr) => {{
                sink.before_attempt($name, self.progress.index, self.progress.attempt)?;
                wrap($action)
            }};
        }
        let inputs = &self.inputs;
        Ok(Attempt::Row(match &self.progress.state {
            State::Claim => Step::Claim {
                items: inputs.items.clone(),
                result: attempt!("claim", actions.claim(&inputs.items)),
            },
            State::Worktree { claim } => Step::Worktree {
                claim: claim.clone(),
                base: inputs.base.clone(),
                result: attempt!("worktree", actions.worktree(claim, &inputs.base)),
            },
            State::Write { worktree } => Step::Write {
                worktree: worktree.clone(),
                brief: inputs.brief.clone(),
                result: attempt!("write", actions.write(worktree, &inputs.brief)),
            },
            State::FastChecks { head, .. } => Step::FastChecks {
                head: head.clone(),
                result: attempt!("fast_checks", actions.fast_checks(head)),
            },
            State::Review { head, stamp, .. } => {
                sink.before_attempt("review", self.progress.index, self.progress.attempt)?;
                actions.bind_review_attempt(self.progress.index, self.progress.attempt);
                let review = match actions.review_attempt(head, stamp) {
                    Ok(ReviewAttempt::Waiting(reason)) if reason.starts_with("base_stale:") => {
                        Err(reason)
                    }
                    Ok(ReviewAttempt::Waiting(reason)) => {
                        sink.defer_review()?;
                        return Ok(Attempt::Waiting {
                            head: head.clone(),
                            reason,
                        });
                    }
                    Ok(ReviewAttempt::Running { next_poll }) => {
                        sink.defer_review()?;
                        return Ok(Attempt::Poll(next_poll));
                    }
                    Ok(ReviewAttempt::Decided(review)) => Ok(review),
                    Err(reason) => Err(reason),
                };
                Step::Review {
                    head: head.clone(),
                    stamp: stamp.clone(),
                    result: wrap(review),
                }
            }
            State::Fix {
                head,
                session,
                review,
            } => Step::Fix {
                head: head.clone(),
                session: session.clone(),
                review: review.clone(),
                result: attempt!("fix", actions.fix(head, session, review)),
            },
            State::Push {
                head,
                stamp,
                review,
            } => Step::Push {
                head: head.clone(),
                stamp: stamp.clone(),
                review: review.clone(),
                result: attempt!("push", actions.push(head, stamp, review)),
            },
            State::CiClass { head, pr } => Step::CiClass {
                head: head.clone(),
                pr: *pr,
                result: attempt!("ci_class", actions.ci_class(head, *pr)),
            },
            State::Handover { head, pr, evidence } => {
                let (run, attempt, checks) = evidence.step_fields();
                Step::Handover {
                    head: head.clone(),
                    pr: *pr,
                    run,
                    attempt,
                    checks: checks.map(<[_]>::to_vec),
                    result: attempt!("handover", actions.handover(head, *pr, evidence)),
                }
            }
            State::Queued { .. } | State::Red { .. } => unreachable!("terminal state"),
        }))
    }

    /// Run to a terminal outcome or an admission wait. Poll dispatched reviews after
    /// settling their intent, so a restart can recover the same seat.
    pub fn run(
        &mut self,
        actions: &mut dyn StepActions,
        sink: &mut dyn StageSink,
        clock: &mut dyn FnMut() -> i64,
    ) -> Outcome {
        loop {
            if let Some(outcome) = self.terminal() {
                return outcome;
            }
            let started = clock().max(self.last_end);
            let (index, attempt) = (self.progress.index, self.progress.attempt);
            let step = match self.attempt_step(actions, sink) {
                Ok(Attempt::Row(step)) => step,
                Ok(Attempt::Waiting { head, reason }) => return Outcome::Waiting { head, reason },
                Ok(Attempt::Poll(next_poll)) => {
                    std::thread::sleep(
                        (next_poll - chrono::Utc::now())
                            .to_std()
                            .unwrap_or_default(),
                    );
                    continue;
                }
                Err(reason) => {
                    return Outcome::NotSaved {
                        step_index: index,
                        reason,
                    }
                }
            };
            let ended = clock().max(started);
            let row = StepAttempt {
                step,
                stage: Stage {
                    step_index: index,
                    attempt,
                    started_at_ms: started,
                    ended_at_ms: ended,
                },
            };
            let name = step_name(&row.step);
            self.steps.rows.push(row);
            if let Err(reason) = self.steps.validate() {
                self.steps.rows.pop();
                return Outcome::Invalid {
                    step: name,
                    step_index: index,
                    reason,
                };
            }
            if let Err(reason) = sink.record(&self.steps) {
                return Outcome::NotSaved {
                    step_index: index,
                    reason,
                };
            }
            self.last_end = ended;
            let step = &self.steps.rows.last().expect("row just pushed").step;
            if !self.progress.advance(step)
                && !matches!(step, Step::Review { .. })
                && self.progress.attempt > self.limits.attempts
            {
                return Outcome::Failed {
                    step: name,
                    step_index: index,
                    reason: failure(step).unwrap_or_default().into(),
                };
            }
        }
    }
}
