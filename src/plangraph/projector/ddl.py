"""Projector tables (keeper migration 3): idempotency ledger, watermarks, drift alarms.

No imports here: ``schema_pg`` loads this module.
"""
from __future__ import annotations

LATEST_PROJECTOR_MIGRATION = 3

PG = """
CREATE TABLE projector_applied (
    workflow_id TEXT COLLATE "C" NOT NULL,
    run_id      TEXT COLLATE "C" NOT NULL,
    activity_id TEXT COLLATE "C" NOT NULL,
    attempt     BIGINT NOT NULL,
    kind        TEXT COLLATE "C" NOT NULL CHECK (kind IN ('attempt','state')),
    key         TEXT COLLATE "C" NOT NULL,
    n           BIGINT,
    applied_at  TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (workflow_id, run_id, activity_id, attempt, kind)
);

CREATE TABLE projector_watermark (
    workflow_id TEXT COLLATE "C" PRIMARY KEY,
    run_id      TEXT COLLATE "C" NOT NULL DEFAULT '',
    run_ord     BIGINT NOT NULL DEFAULT 0,
    event_id    BIGINT NOT NULL DEFAULT 0,
    status      TEXT COLLATE "C" NOT NULL DEFAULT '',
    plan_key    TEXT COLLATE "C" NOT NULL DEFAULT '',
    updated_at  TEXT COLLATE "C" NOT NULL
);

CREATE TABLE projector_alarms (
    id          BIGINT PRIMARY KEY,
    kind        TEXT COLLATE "C" NOT NULL,
    workflow_id TEXT COLLATE "C" NOT NULL DEFAULT '',
    key         TEXT COLLATE "C" NOT NULL DEFAULT '',
    detail      TEXT COLLATE "C" NOT NULL DEFAULT '',
    raised_at   TEXT COLLATE "C" NOT NULL,
    cleared_at  TEXT COLLATE "C"
);
CREATE UNIQUE INDEX idx_projector_alarms_open
    ON projector_alarms(kind, workflow_id, key) WHERE cleared_at IS NULL;
"""
