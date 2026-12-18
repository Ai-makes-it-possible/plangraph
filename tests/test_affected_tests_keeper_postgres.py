"""Changed keeper test files also run on Postgres in the fast checks (LE-KEEPER-TESTS-NEVER-RUN-ON-POSTGRES-BEFORE-CI)."""
import importlib.util
import os
import subprocess
import sys
from pathlib import Path

import pytest


def selector():
    spec = importlib.util.spec_from_file_location(
        "affected_tests_pg", Path(__file__).resolve().parents[1] / "tools/affected_tests.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def stub_driver(tmp_path, source):
    package = tmp_path / "psycopg"
    package.mkdir()
    (package / "__init__.py").write_text(source)
    (package / "conninfo.py").write_text(
        "def conninfo_to_dict(dsn):\n"
        "    from urllib.parse import parse_qs, urlsplit\n"
        "    url = urlsplit(dsn)\n"
        "    query = {key: val[0] for key, val in parse_qs(url.query).items()}\n"
        "    return dict(host=url.hostname, dbname=url.path.strip('/')) | query\n")
    return {"PYTHONPATH": str(tmp_path), "PATH": os.environ["PATH"]}


DRIVER = """
import os
from pathlib import Path

class Connection:
    def __enter__(self): return self
    def __exit__(self, *args): pass
    def execute(self, query):
        assert query == 'SELECT 1'
        return self
    def fetchone(self): return (1,)

def connect(dsn, **kwargs):
    assert dsn == os.environ['PG_DSN']
    assert 'PGHOSTADDR' not in os.environ
    Path(os.environ.get('REFERENCE_LOG', 'reference-request')).write_text('SELECT 1')
    return Connection()
"""


def test_only_changed_or_added_keeper_test_files_are_chosen(tmp_path):
    (tmp_path / "tests").mkdir()
    for name in ("test_keeper_a.py", "test_keeper_b.py", "test_other.py", "keeper_util.py"):
        (tmp_path / "tests" / name).write_text("")
    chosen = selector().keeper_postgres_files(
        tmp_path, ["tests/test_keeper_a.py", "tests/test_other.py", "tests/test_keeper_gone.py",
                   "tests/keeper_util.py", "src/plangraph/keeper/db.py"])
    assert chosen == ["tests/test_keeper_a.py"]


@pytest.mark.parametrize(("skip", "dirty"), [(True, False), (False, False), (False, True)])
def test_local_cli_reports_pg_coverage_and_checkout_identity(tmp_path, skip, dirty):
    root = tmp_path / "checkout"
    (root / "tests").mkdir(parents=True)
    (root / ".gitignore").write_text("__pycache__/\n.pytest_cache/\n")
    path = "tests/test_keeper_a.py"
    (root / path).write_text("""
import os
import pytest

def test_fixture():
    assert os.environ['PG_KEEPER_BACKEND'] == 'postgres'
    assert os.environ['PG_DSN'] == 'postgresql://tester@fixture.invalid/keeper'
    if os.environ['SKIP_FIXTURE_CASE'] == '1':
        pytest.skip('fixture-specific exclusion')
""")
    env = {**os.environ, **stub_driver(tmp_path, DRIVER)}
    env.update(SKIP_FIXTURE_CASE=str(int(skip)), PLANGRAPH_TEST_PG_DSN="postgresql://tester@fixture.invalid/keeper",
               PG_DSN="postgresql:///other", PG_KEEPER_BACKEND="sqlite",
               REFERENCE_LOG=str(tmp_path / "reference-request"),
               GIT_AUTHOR_NAME="Fixture", GIT_AUTHOR_EMAIL="fixture@example.invalid",
               GIT_COMMITTER_NAME="Fixture", GIT_COMMITTER_EMAIL="fixture@example.invalid")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, env=env, text=True).strip()

    git("init", "-q")
    git("add", ".")
    git("commit", "-qm", "fixture")
    head = git("rev-parse", "HEAD")
    if dirty:
        (root / "untracked").touch()
    result = subprocess.run([sys.executable, str(Path(selector().__file__)), "--root", str(root),
                             "--base", head, "--changed", path, "--local", "--files-only", "--run", "-n", "0"],
                            cwd=root, env=env, capture_output=True, text=True, timeout=60)
    assert result.returncode == 0, result.stdout + result.stderr
    assert ("keeper-postgres: SKIPPED: no selected PostgreSQL tests executed" in result.stdout) == skip
    assert f"KEEPER_POSTGRES head={'workspace' if dirty else head} result={'skipped' if skip else 'passed'}" in result.stdout
    assert result.stdout.splitlines()[-1] == f"AFFECTED rc=0 batches={0 if skip else 1} failed=0"
