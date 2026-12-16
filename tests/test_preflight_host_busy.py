"""An affected-test timeout on a loaded host carries a machine-readable host_busy reason."""
import json
import subprocess

from test_preflight import preflight, repo  # noqa: F401

def times_out(monkeypatch):
    def timeout(*args, **kwargs):
        raise subprocess.TimeoutExpired(args[0], kwargs["timeout"], output=b'{"tests": ["a"]}\n')

    monkeypatch.setattr(preflight, "run_test_process", timeout)


def reason_lines(text):
    rows = []
    for line in text.splitlines():
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if isinstance(row, dict) and "reason" in row:
            rows.append(row)
    return rows


def test_timeout_on_a_loaded_host_prints_the_host_busy_reason(monkeypatch, repo):
    times_out(monkeypatch)
    monkeypatch.setattr(preflight, "host_load", lambda: (7.0, 8))
    code, text = preflight.run(["python3", "tools/affected_tests.py"], repo, {})
    assert code == 1
    assert text.startswith("tests: affected-tests step exceeded its ")
    [row] = reason_lines(text)
    assert row["reason"] == "host_busy"
    assert row["cpus"] == 8 and row["load_per_cpu"] == 0.88


def test_timeout_on_an_idle_host_stays_a_plain_failure(monkeypatch, repo):
    times_out(monkeypatch)
    monkeypatch.setattr(preflight, "host_load", lambda: (1.0, 8))
    _, text = preflight.run(["python3", "tools/affected_tests.py"], repo, {})
    assert reason_lines(text) == []


def test_a_loaded_host_with_a_real_test_failure_prints_no_reason(monkeypatch, repo):
    monkeypatch.setattr(preflight, "host_load", lambda: (9.0, 8))
    monkeypatch.setattr(preflight, "run_test_process",
                        lambda *a, **k: subprocess.CompletedProcess(a[0], 1, "FAILED tests/test_x.py::t\n"))
    code, text = preflight.run(["python3", "tools/affected_tests.py"], repo, {})
    assert code == 1 and reason_lines(text) == []
