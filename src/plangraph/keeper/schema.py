from __future__ import annotations

from importlib.resources import files


_LEGACY_LANDING_STAGES = (
    "writing", "review", "fast_checks", "push", "ci", "delta_review", "go", "merge", "host_sync",
)
LANDING_STAGE_NAMES = _LEGACY_LANDING_STAGES + (
    "claim", "worktree", "write", "fix", "ci_class", "train_join",
)


def _landing_stage_check(names):
    return "CHECK (stage IN (" + ", ".join(f"'{name}'" for name in names) + "))"


_LANDING_STAGE_TABLE = files(__package__).joinpath("landing_stages.sql").read_text(encoding="utf-8")
LANDING_STAGE_CONSTRAINT = "CONSTRAINT landing_stages_kind_check " + _landing_stage_check(LANDING_STAGE_NAMES)
LANDING_STAGES_V18_DDL = _LANDING_STAGE_TABLE.format(stage_constraint=_landing_stage_check(_LEGACY_LANDING_STAGES))
LANDING_TRAINS_DDL = files(__package__).joinpath("landing_trains.sql").read_text(encoding="utf-8")
LANDING_CLAIMS_DDL = files(__package__).joinpath("landing_claim_bases.sql").read_text(encoding="utf-8")
LANDING_JOBS_DDL = files(__package__).joinpath("landing_ci_jobs.sql").read_text(encoding="utf-8")


STATES = ("open", "ready", "claimed", "in_review", "done", "cancelled", "running",
          "needs_input", "waiting", "failed", "parked")

EXIT_CLASSES = ("ok", "check_fail", "no_change", "flaky_check", "usage_limit",
                "outage", "lease_lost", "worker_crash", "stall", "timeout",
                "rebase_conflict", "merge_refused", "probe_fail",
                "contract_defect", "needs_input", "cancelled")

WINDOW_CLASSES = ("128k", "256k", "1m")
RISK_TAGS = ("auth", "secrets", "money", "migration", "public-contract", "live-step")

JEV_KINDS = ("harness", "window", "budget", "review", "qc_accept")
JEV_STATUSES = ("ok", "timeout", "unavailable", "error")

ROLES = ("router", "l1", "worker", "reviewer", "system", "reader", "spawner", "oversight", "phase-worker", "sweep")

EVENT_TYPES = (
    "item_created", "item_defined", "premise_reconfirmed", "claimed", "delegated", "released",
    "lease_expired", "evidence_added", "submitted", "changes_requested",
    "review_verdict", "review_passed", "closed_on_decision", "cancelled",
    "priority_set", "heartbeat",
    "waiver_set", "legacy_state_set", "run_recorded", "answered",
    "token_minted", "outage_recorded", "review_withdrawn", "item_reopened",
    "kind_set", "state_set", "exec_owner_changed", "oversight_token_minted",
    "apply_granted", "apply_revoked", "question_asked", "question_resolved",
    "incident_appended",
)


ATTEMPT_SPAWN_COLUMNS = (
    ("attempt_id", "TEXT"), ("card_key", "TEXT REFERENCES cards(key)"), ("item_key", "TEXT"),
    ("role", "TEXT"), ("leg", "TEXT"), ("requested_model", "TEXT"),
    ("served_model", "TEXT"), ("effort", "TEXT"), ("level", "TEXT"),
    ("level_reason", "TEXT"), ("task_class", "TEXT"), ("risk_band", "TEXT"),
    ("bucket", "TEXT"), ("host", "TEXT"), ("plan_hash", "TEXT"), ("route", "TEXT"),
)

ATTEMPT_SPAWN_INDEXES = """
CREATE UNIQUE INDEX IF NOT EXISTS idx_attempts_spawn_id ON attempts(attempt_id);
CREATE INDEX IF NOT EXISTS idx_attempts_spawn_since ON attempts(started_at) WHERE attempt_id IS NOT NULL;
"""


INCIDENTS_DDL = """
CREATE INDEX IF NOT EXISTS idx_events_incidents ON events(key, seq)
    WHERE type = 'incident_appended';
"""

EVENT_AUDIENCE_DDL = """
CREATE TABLE IF NOT EXISTS event_audience (
    seq BIGINT NOT NULL REFERENCES events(seq),
    recipient TEXT NOT NULL,
    project TEXT,
    PRIMARY KEY (seq, recipient)
);
"""

DEFINITION_EVENTS = "type IN ('item_created','item_defined')"
CLAIM_DEFINITION_INDEX_DDL = (
    "CREATE INDEX IF NOT EXISTS idx_events_definition_seq ON events(seq) "
    f"WHERE {DEFINITION_EVENTS};"
)

CRITERIA_AMENDMENTS_TABLE = """
CREATE TABLE IF NOT EXISTS criteria_amendments (
    seq BIGINT PRIMARY KEY NOT NULL REFERENCES events(seq),
    key TEXT NOT NULL REFERENCES items(key),
    original_text TEXT,
    new_text TEXT,
    reason TEXT NOT NULL,
    evidence TEXT NOT NULL,
    authority TEXT NOT NULL,
    ts TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_criteria_amendments_key ON criteria_amendments(key, seq);
"""
