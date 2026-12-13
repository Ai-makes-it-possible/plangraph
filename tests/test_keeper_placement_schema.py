from pathlib import Path

import pytest


def test_migration_gates_under_c2():
    doc = (Path(__file__).resolve().parents[1] / 'docs/placement-rules.md').read_text()
    parent = None
    for line in doc.splitlines():
        if line.startswith('## '):
            parent = line
        if line.startswith('### Migration-gates:'):
            assert parent == '## C2 existing-keeper SQLite storage (D5)'
            break
    else:
        pytest.fail('missing C2 migration gates')
