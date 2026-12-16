"""Keep Rust's out-of-tree repository inputs in the CI selector (D-5294)."""
from __future__ import annotations

import importlib.util
from fnmatch import fnmatchcase
from pathlib import Path
import re

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("ci_select", ROOT / "tools/ci_select.py")
assert spec is not None and spec.loader is not None
ci_select = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ci_select)

@pytest.mark.parametrize("path", [
    "docs/schemas/examples/hosts.example.json", "docs/schemas/hosts.schema.json",
    "docs/schemas/new/nested/input.json", "./docs/schemas/workspace.schema.json",
    r"docs\schemas\examples\hosts.example.json",
])
def test_schema_changes_select_only_rust_and_rust_windows(path):
    selection = ci_select.select([path])
    assert selection == {suite: suite == "rust" for suite in ci_select.SUITES} | {"full": False}
    workflow = yaml.safe_load((ROOT / ".github/workflows/tests.yml").read_text())
    for job in ("rust", "rust-windows"):
        assert workflow["jobs"][job]["needs"] == "select"
        assert workflow["jobs"][job]["if"] == "needs.select.outputs.rust == 'true'"


@pytest.mark.parametrize("name", [
    "disk-hygiene.env.example",
    "keeper-backup.env.example",
    "pg-disk-hygiene.service",
    "pg-keeper-backup.service",
    "pg-keeper-backup.timer",
    "pg-throughput.service",
    "pg-worktree-sweep.service",
    "plangraph-state-shadow@.service",
])
def test_deployment_inputs_read_by_rust_are_explicitly_selected(name):
    # Cover split directory and file literals, including the backup unit tests.
    path = f"deploy/systemd/{name}"
    assert (ROOT / path).is_file()
    assert path in ci_select.RUST_INPUTS
    assert ci_select.select([path])["rust"]


def rust_unit_extensions():
    text = (ROOT / "rust/plangraph-cli/src/deploy_manifest/scan.rs").read_text(encoding="utf-8")
    block = re.search(r"UNIT_EXTENSIONS: \[&str; \d+\] = \[(.*?)\];", text, re.DOTALL)
    assert block, "UNIT_EXTENSIONS not found in scan.rs"
    return re.findall(r'"(\.[a-z]+)"', block.group(1))


def test_deploy_coverage_inputs_are_registered():
    # The manifest is read through the MANIFEST_PATH constant, a join the literal scan above does not
    # see; the unit files are scanned by suffix. Both are registered explicitly, not left to the
    # unknown-path fallback (which a documentation-looking name such as CHANGELOG.service escapes).
    assert (ROOT / "deploy/manifest.toml").is_file()
    assert "deploy/manifest.toml" in ci_select.RUST_INPUTS
    extensions = rust_unit_extensions()
    assert extensions and set(extensions) == set(ci_select.DEPLOY_UNIT_SUFFIXES)
    for suffix in extensions:
        for tail in ("", ".in"):
            for path in (f"deploy/x{suffix}{tail}", f"deploy/systemd/x{suffix}{tail}",
                         f"deploy/a/b/x{suffix}{tail}", f"deploy/systemd/CHANGELOG{suffix}{tail}"):
                assert any(fnmatchcase(path, pattern) for pattern in ci_select.RUST_INPUTS), path
                assert ci_select.select([path])["rust"], path
    assert ci_select.select(["deploy/manifest.toml"])["rust"]


@pytest.mark.parametrize("path", [
    "deploy/systemd/CHANGELOG.service", "deploy/watchdog/CHANGELOG.timer.in", "deploy/CHANGELOG.socket",
])
def test_deploy_unit_files_named_like_documentation_still_select_rust(path):
    # _is_docs_class makes these known paths, so only the RUST_INPUTS registration selects Rust CI.
    assert ci_select._is_docs_class(path)
    assert ci_select.select([path])["rust"]


def test_secret_policy_selects_rust_and_native_windows(tmp_path, monkeypatch, capsys):
    """The deny-list JSON is a policy-only change: both Rust jobs run, with the usual pytest jobs."""
    output = tmp_path / "github-output"
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    assert ci_select.main(["select", "--files", "src/plangraph/config/secret_paths.json"]) == 0
    selected = dict(line.split("=") for line in output.read_text().splitlines())
    assert {job for job, value in selected.items() if value == "true"} == {
        "rust", "rust-worker", "pytest", "pytest-postgres"}
    assert selected["full"] == "false"
    assert capsys.readouterr().out == output.read_text()


def test_schema_change_cli_outputs(tmp_path, monkeypatch, capsys):
    output = tmp_path / "github-output"
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    assert ci_select.main(["select", "--files", "docs/schemas/examples/hosts.example.json"]) == 0
    expected = {suite: "true" if suite == "rust" else "false" for suite in ci_select.SUITES}
    expected["full"] = "false"
    assert dict(line.split("=") for line in output.read_text().splitlines()) == expected
    assert capsys.readouterr().out == output.read_text()


@pytest.mark.parametrize("path, expected", [
    ("docs/guide.md", set()), ("docs/schemas-other/input.json", set()),
    ("docs/placement-rules.md", {"rust"}),
    ("tests/fixtures/redact_parity.json", {"pytest", "pytest-postgres", "rust"}),
    ("src/plangraph/web/agents_schema.json", {"pytest", "pytest-postgres", "rust", "browser"}),
    ("tools/check_changelog_docs.py", {"pytest", "pytest-postgres", "rust"}),
    ("tools/probe_admission_policy_guard.py", {"pytest", "pytest-postgres", "rust", "rust-worker"}),
    ("tests/fixtures/unrelated.json", {"pytest", "pytest-postgres"}),
    ("setup/placement-rules.schema.toml", set(ci_select.SUITES) | {"full"}),
    ("deploy/systemd/plangraph-agents-view.service", set(ci_select.SUITES) | {"full"}),
])
def test_non_rust_inputs_preserve_other_job_selection(path, expected):
    assert {job for job, selected in ci_select.select([path]).items() if selected} == expected


@pytest.mark.parametrize("path", ["tools/merge_batch_build.py", "tools/pgtest.py"])
def test_indirect_rust_tool_inputs_select_rust_on_their_own(path):
    assert ci_select.select([path])["rust"], path


@pytest.mark.parametrize("path, expected", [
    (".docs-map", {"rust"}),
    ("rust-toolchain.toml", set(ci_select.SUITES) | {"full"}),
    ("docs/rust-hooks.md", {"rust"}),
    ("tests/hooks/parity_payloads.json", {"pytest", "pytest-postgres", "rust"}),
    ("tools/new_code_allowlist.txt", {"pytest", "pytest-postgres", "rust"}),
])
def test_pg_hook_repository_inputs_are_explicitly_selected(path, expected):
    # policy.rs reads through repo_file(), beyond the literal-path scanner.
    assert (ROOT / path).is_file()
    assert path in ci_select.RUST_INPUTS
    assert {job for job, selected in ci_select.select([path]).items() if selected} == expected


def test_pg_hook_runs_in_windows_job():
    # D-5579 still controls the CI job and the original hook suite.
    workflow = yaml.safe_load((ROOT / ".github/workflows/tests.yml").read_text())
    steps = workflow["jobs"]["rust-windows"]["steps"]
    assert all("pg-hook" not in step.get("run", "") for step in steps)
    assert "slice 1 is Unix-only" in (ROOT / "docs/rust-hooks.md").read_text()
    # One list for this test and for rust/pg-hook/tests/unix_header.rs (the cargo-side check).
    portable = set((ROOT / "rust/pg-hook/tests/portable.txt").read_text().split())
    sources = {source.name: source for source in (ROOT / "rust/pg-hook/tests").glob("*.rs")}
    assert portable <= sources.keys()
    for name, source in sources.items():
        unix_only = source.read_text(encoding="utf-8").startswith("#![cfg(unix)]\n")
        if name in portable:
            assert not unix_only, f"{source}: listed in tests/portable.txt, so it must not start with #![cfg(unix)]"
        else:
            assert unix_only, (f"{source} is missing `#![cfg(unix)]` as its first line: add it "
                               "(the Windows job does not build pg-hook tests), or list the file in "
                               "rust/pg-hook/tests/portable.txt only if it is portable")
    lesson_gate = sources["lesson_gate.rs"].read_text(encoding="utf-8")
    assert '#[cfg(unix)]\n#[test]\nfn session_installer_builds_copies_and_checksums_the_hook' in lesson_gate
    for name in ("lib.rs", "main.rs"):
        source = (ROOT / "rust/pg-hook/src" / name).read_text()
        assert "#[cfg(all(test, unix))]\nmod tests" in source


@pytest.mark.parametrize("path", [
    "tests/fixtures/operator_turns/valid/router/operator-turns.tsv",
    "tests/fixtures/operator_turns/valid/router/operator-turns/"
    "a7529611e6c74d1d4e1356b338de9c50ca6708c68daac64715c584bc3b08c384.txt",
    "tests/fixtures/operator_turns/relay-scope-mismatch/router/operator-turns.tsv",
])
def test_operator_turn_fixtures_select_rust(path):
    # The fixtures sit outside rust/ but the reader's tests parse every byte of them.
    assert (ROOT / path).is_file()
    assert ci_select.select([path])["rust"]
