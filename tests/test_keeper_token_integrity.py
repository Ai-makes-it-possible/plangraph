"""M2B-TOKEN-INTEGRITY: run_tokens rows are replayed from events and checked by verify_integrity.

"""
from __future__ import annotations

from plangraph.keeper import store_tokens, token_fold
from plangraph.keeper.events import verify_integrity

import test_keeper_run_tokens as rt
from test_keeper_run_tokens import claimed_with_token, mint, rp, to_review, w  # noqa: F401

rt.RUNS.setdefault("rvb", "demo:B")       # a reviewer run naming item B
rt.FAMILY.setdefault("rvb", "teamC")


def problems(w):
    return [(p["code"], p["field"]) for p in verify_integrity(w.conn)
            if p["code"].startswith("token_")]


def test_revocation_rules_match_the_store():
    assert token_fold.REVOKE_ALL == store_tokens._REVOKE_ALL
    assert token_fold.MAX_LIFE_S == store_tokens.RUN_TOKEN_MAX_LIFE_S


def test_honest_lifecycle_verifies_clean(w):
    epoch, tok, p = claimed_with_token(w)
    mint(w, "l1main", "demo:A", "writer", "w1")                 # re-mint revokes the first
    w.store.heartbeat(w.p("l1main"), "demo:A", epoch)
    epoch_b, _, pb = claimed_with_token(w, run="other", key="demo:B")
    w.store.add_evidence(pb, "demo:B", epoch_b, "decision", {"id": "D-1"})
    w.store.submit(pb, "demo:B", epoch_b)                      # revokes writer tokens of B
    rv = rp(w, mint(w, "l1main", "demo:B", "reviewer", "rvb")["token"])
    w.store.verdict(rv, "demo:B", False, "no")                  # changes_requested: all of B
    assert problems(w) == []


def test_duplicate_token_id_in_events_is_flagged():
    ev = [{"key": "p:A", "type": "token_minted", "ts": "t1",
           "payload": {"token_id": 1, "role": "writer", "run_id": "r", "epoch": 1}},
          {"key": "p:A", "type": "token_minted", "ts": "t2",
           "payload": {"token_id": 1, "role": "writer", "run_id": "s", "epoch": 1}}]
    assert token_fold.fold_tokens(ev)["__dupes__"] == [1]
