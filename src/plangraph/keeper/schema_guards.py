RECEIPTS_TABLE = """
CREATE TABLE IF NOT EXISTS op_receipts (
    entry_id     TEXT PRIMARY KEY,
    token_id     BIGINT NOT NULL,
    verb         TEXT NOT NULL,
    key          TEXT,
    request_hash TEXT,
    result       TEXT NOT NULL,
    seen_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_op_receipts_token ON op_receipts(token_id);
"""
RECEIPTS_IMPORT = """
INSERT INTO op_receipts(entry_id,token_id,verb,key,result,seen_at)
SELECT entry_id,token_id,verb,key,result,seen_at FROM outbox_seen WHERE 1=1
ON CONFLICT (entry_id) DO NOTHING;
"""
