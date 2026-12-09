"""Tests for scripts/release/check-ci.sh (a red T3 or T4 run on main blocks a release tag)."""

import json
import os
import shutil
import stat
import subprocess
from pathlib import Path
from typing import Final

_ROOT: Final[Path] = Path(__file__).resolve().parent.parent
_SCRIPT: Final[Path] = _ROOT / "scripts" / "release" / "check-ci.sh"
_OVERRIDE: Final[str] = "ANCHOR_RELEASE_SKIP_CI_CHECK"


def _run(
    tmp_path: Path,
    runs: list[dict[str, str]] | None,
    *,
    gh_exit: int = 0,
    override: bool = False,
    with_gh: bool = True,
) -> subprocess.CompletedProcess[str]:
    """Run the script with a stub `gh` first on PATH that prints `runs` (or fails with `gh_exit`)."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    if with_gh:
        stub = bin_dir / "gh"
        body = json.dumps(runs if runs is not None else [])
        _ = stub.write_text(
            f"#!/usr/bin/env bash\nif [ {gh_exit} -ne 0 ]; then echo 'gh: not logged in' >&2; exit {gh_exit}; fi\n"
            f"cat <<'JSON'\n{body}\nJSON\n",
            encoding="utf-8",
        )
        stub.chmod(stub.stat().st_mode | stat.S_IXUSR)
    # the tools the script needs, linked in, so "gh missing" is real: no other directory is on PATH
    for tool in ("bash", "jq", "cat", "sed", "dirname"):
        found = shutil.which(tool)
        assert found is not None
        (bin_dir / tool).symlink_to(found)
    env = {"PATH": str(bin_dir), "HOME": str(tmp_path)}
    if override:
        env[_OVERRIDE] = "1"
    return subprocess.run(  # noqa: S603 - the script under test, no shell
        [str(bin_dir / "bash"), str(_SCRIPT)],
        capture_output=True,
        text=True,
        check=False,
        env=env,
        cwd=_ROOT,
    )


def _run_row(workflow: str, conclusion: str, created: str, event: str = "push") -> dict[str, str]:
    return {
        "workflowName": workflow,
        "conclusion": conclusion,
        "event": event,
        "createdAt": created,
        "status": "completed" if conclusion else "in_progress",
    }


def test_green_runs_pass(tmp_path: Path) -> None:
    runs = [
        _run_row("check", "success", "2026-12-08T10:00:00Z"),
        _run_row("nightly", "success", "2026-12-09T02:41:00Z", "schedule"),
    ]
    result = _run(tmp_path, runs)
    assert result.returncode == 0, result.stderr
    assert "main is green" in result.stdout


def test_red_nightly_refuses_even_with_override(tmp_path: Path) -> None:
    runs = [
        _run_row("check", "success", "2026-12-08T10:00:00Z"),
        _run_row("nightly", "failure", "2026-12-09T02:41:00Z", "schedule"),
    ]
    result = _run(tmp_path, runs, override=True)
    assert result.returncode == 1
    assert "RED: nightly" in result.stderr


def test_red_check_on_main_refuses(tmp_path: Path) -> None:
    result = _run(tmp_path, [_run_row("check", "failure", "2026-12-08T10:00:00Z")])
    assert result.returncode == 1
    assert "RED: check" in result.stderr


def test_only_the_latest_run_counts(tmp_path: Path) -> None:
    runs = [
        _run_row("nightly", "failure", "2026-12-07T02:41:00Z", "schedule"),
        _run_row("nightly", "success", "2026-12-08T02:41:00Z", "schedule"),
    ]
    assert _run(tmp_path, runs).returncode == 0
    reversed_dir = tmp_path / "reversed"
    reversed_dir.mkdir()
    assert _run(reversed_dir, list(reversed(runs))).returncode == 0


def test_pull_request_runs_are_ignored(tmp_path: Path) -> None:
    runs = [
        _run_row("check", "success", "2026-12-08T10:00:00Z"),
        _run_row("check", "failure", "2026-12-09T10:00:00Z", "pull_request"),
    ]
    assert _run(tmp_path, runs).returncode == 0


def test_running_run_falls_back_to_the_finished_one(tmp_path: Path) -> None:
    runs = [
        _run_row("check", "failure", "2026-12-08T10:00:00Z"),
        _run_row("check", "", "2026-12-09T10:00:00Z"),
    ]
    result = _run(tmp_path, runs)
    assert result.returncode == 1
    assert "RED: check" in result.stderr


def test_cancelled_run_is_red(tmp_path: Path) -> None:
    result = _run(tmp_path, [_run_row("nightly", "cancelled", "2026-12-09T02:41:00Z", "schedule")])
    assert result.returncode == 1


def test_gh_failure_refuses_and_names_the_override(tmp_path: Path) -> None:
    result = _run(tmp_path, None, gh_exit=4)
    assert result.returncode == 1
    assert "not logged in" in result.stderr
    assert _OVERRIDE in result.stderr


def test_gh_failure_passes_with_the_override_and_warns(tmp_path: Path) -> None:
    result = _run(tmp_path, None, gh_exit=4, override=True)
    assert result.returncode == 0
    assert "NOT checked" in result.stderr


def test_missing_gh_refuses(tmp_path: Path) -> None:
    result = _run(tmp_path, None, with_gh=False)
    assert result.returncode == 1
    assert "gh is not installed" in result.stderr


def test_no_runs_refuses(tmp_path: Path) -> None:
    result = _run(tmp_path, [])
    assert result.returncode == 1
    assert "no finished workflow run" in result.stderr


def test_release_script_calls_the_check() -> None:
    text = (_ROOT / "scripts" / "release" / "release.sh").read_text(encoding="utf-8")
    assert "scripts/release/check-ci.sh" in text
    assert os.access(_SCRIPT, os.X_OK)
