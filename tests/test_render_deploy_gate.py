"""D-6517 findings of the UI auto deploy: the shipped templates must not publish the plan page
anonymously, must render only from a verified revision and must keep gate state out of the output dir."""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UNITS = ROOT / "deploy" / "systemd"
SERVICE = UNITS / "plangraph-render.service"
DROPIN = UNITS / "plangraph-render.service.d" / "live-tree.conf.example"
ENV_EXAMPLE = UNITS / "render.env.example"


def test_live_tree_dropin_sets_a_private_state_path_outside_the_output_dir():
    env = dict(re.findall(r"^Environment=(\w+)=(.*)$", DROPIN.read_text(encoding="utf-8"), re.M))
    state, out = env.get("PLANGRAPH_STATE"), env["PLANGRAPH_OUT"]
    assert state, "the drop-in clears EnvironmentFile, so it must set PLANGRAPH_STATE itself"
    assert not state.startswith(out.rstrip("/") + "/"), "state must not live inside the web-served directory"


def test_env_example_state_path_is_not_under_out():
    env = dict(re.findall(r"^(PLANGRAPH_\w+)=(.*)$", ENV_EXAMPLE.read_text(encoding="utf-8"), re.M))
    assert env["PLANGRAPH_STATE"] and not env["PLANGRAPH_STATE"].startswith(env["PLANGRAPH_OUT"].rstrip("/") + "/")
