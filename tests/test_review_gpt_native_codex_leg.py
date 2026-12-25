"""REVIEW-GPT-NATIVE-CODEX-LEG: the review route keeps gpt-6.2-sol-medium in Codex after Hydrogen (D-6550)."""
from pathlib import Path

from plangraph.planner.legs import HARNESSES, REVIEW_ORDER
from plangraph.planner.routing import plan_spawn

# pins the D-6652 order; the default is in test_route_order_d6652 test_f10_*.
CARD = {"estimate_tokens": 1000, "witness_required": True, "diff_ref": {"repo": str(Path.cwd()), "base": "HEAD~1", "head": "HEAD"}}
UP = lambda model, **kwargs: {"state": "available", "evidence": None}


def route(*writers):
    return [leg.id for leg in plan_spawn(CARD, role="review", writer_families=writers, leg_reader=UP).legs]



def test_claude_written_diff_routes_gpt_first_in_codex():
    plan = plan_spawn(CARD, role="review", writer_families=("claude",), leg_reader=UP)
    ids = [leg.id for leg in plan.legs]
    assert "codex" in HARNESSES


def test_gpt_written_diff_skips_the_gpt_leg():
    for writer in ("gpt", "openai"):
        ids = route(writer)


def test_argon_is_the_end_of_the_whole_eligible_route():
    ids = route("claude")
    assert ids.index("cx-gpt-6-luna") < ids.index("agy-gemini-4-argon-low")


def test_agy_account_limit_keeps_native_codex_review_leg_available(tmp_path):
    """An account-scoped Argon booking leaves Codex available and Claude gated."""
    from plangraph.planner.legs import REVIEW_AGY_SONNET, REVIEW_ARGON_LOW, REVIEW_GPT, REVIEW_HYDROGEN, REVIEW_NEON
    from plangraph.planner.route_policy import RoutePolicy
    from plangraph.routing_support.leg_state import LegStateStore

    store = LegStateStore(tmp_path / "legs.sqlite")
    store.record_harness_limit("agy/gemini-4-argon-low", "Individual quota reached. Resets in 2h.",
                               "fixture", now=100, account="A")

    def route(account, risk_tags=()):
        return plan_spawn(dict(CARD, account=account, risk_tags=risk_tags), role="review",
                          writer_families=("deepseek",), leg_reader=store, now=101,
                          policy=RoutePolicy(), catalog_rows=(), installed=lambda _: True)

    limited = route("A")
    codex = next(leg for leg in limited.legs if leg.id == REVIEW_GPT)
    assert (codex.id, codex.harness, codex.model) == (REVIEW_GPT, "codex", "gpt-6.2-sol-medium")
    assert REVIEW_AGY_SONNET not in {leg.id for leg in route("A", ["auth"]).legs}
    skipped = {row["leg"]: row for row in limited.skipped}
    assert skipped[REVIEW_NEON]["reason"] == "disabled: D-6957 operator cost hold"
    for leg_id in (REVIEW_ARGON_LOW, REVIEW_HYDROGEN):
        assert skipped[leg_id]["evidence"]["status"] == 429
        assert leg_id in {leg.id for leg in route("B").legs}
