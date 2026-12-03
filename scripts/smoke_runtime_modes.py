#!/usr/bin/env python3
"""Run recoverable, end-to-end smoke checks for the suite's runtime modes."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
RUST_MANIFEST = ROOT / "rust" / "Cargo.toml"


def _run(command: list[str], *, env: dict[str, str] | None = None) -> str:
    completed = subprocess.run(
        command,
        cwd=ROOT,
        env=env,
        check=False,
        text=True,
        capture_output=True,
    )
    if completed.returncode != 0:
        raise RuntimeError(
            f"command failed ({completed.returncode}): {' '.join(command)}\n"
            f"stdout:\n{completed.stdout}\nstderr:\n{completed.stderr}"
        )
    return completed.stdout


def _expect_json(output: str) -> Any:
    return json.loads(output)


def full_rust(workspace: Path) -> dict[str, Any]:
    """Prove profile/search/read work through the pure-Rust suite CLI."""
    cargo = os.environ.get("CARGO", "cargo")
    base = [
        cargo,
        "run",
        "--quiet",
        "--manifest-path",
        str(RUST_MANIFEST),
        "--bin",
        "kogwistar-agent-suite",
    ]
    profile = _expect_json(
        _run([*base, "profile", "--workspace", str(workspace)])
    )
    search = _expect_json(
        _run(
            [
                *base,
                "search",
                "workspace",
                "--workspace",
                str(workspace),
                "--capability",
                "workspace.read",
                "--ranked",
                "--limit",
                "3",
            ]
        )
    )
    read = _run(
        [
            *base,
            "read",
            "README.md",
            "--workspace",
            str(workspace),
            "--max-bytes",
            "160",
        ]
    )
    if profile["agent_id"] != "kogwistar.developer":
        raise AssertionError("unexpected full-Rust profile")
    if not search:
        raise AssertionError("full-Rust search returned no capabilities")
    if not read.startswith("# Kogwistar Agent Suite"):
        raise AssertionError("full-Rust read returned unexpected content")
    return {
        "mode": "full-rust",
        "profile_agent_id": profile["agent_id"],
        "search_ids": [item["capability"]["capability_id"] for item in search],
        "read_prefix": read[:48],
    }


def full_python(workspace: Path) -> dict[str, Any]:
    """Prove the same operations through the Python-only CLI."""
    base = [
        sys.executable,
        "-m",
        "kogwistar_agent_suite.cli",
        "--workspace",
        str(workspace),
    ]
    profile = _expect_json(_run([*base, "profile"]))
    search = _expect_json(_run([*base, "search", "workspace", "--capability", "workspace.read", "--ranked"]))
    read = _run([*base, "read", "README.md", "--max-bytes", "160"])
    if profile["agent_id"] != "kogwistar.developer":
        raise AssertionError("unexpected full-Python profile")
    if not search:
        raise AssertionError("full-Python search returned no capabilities")
    if not read.startswith("# Kogwistar Agent Suite"):
        raise AssertionError("full-Python read returned unexpected content")
    return {
        "mode": "full-python",
        "profile_agent_id": profile["agent_id"],
        "search_ids": [item["capability"]["capability_id"] for item in search],
        "read_prefix": read[:48],
    }


def interop(workspace: Path) -> dict[str, Any]:
    """Run Python orchestration against the native Rust catalog."""
    from kogwistar_agent_suite import ToolCall, developer_profile
    from kogwistar_agent_suite.authorization import allow_read_only_tool

    pack = developer_profile(str(workspace), implementation="rust")
    results = pack.search(
        "workspace",
        allowed_capabilities=frozenset({"workspace.read"}),
        mode="lexical",
        limit=3,
    )
    text = pack.tools.call(
        ToolCall("workspace.read_text", {"relative_path": "README.md", "max_bytes": 160}),
        allowed_capabilities=frozenset({"workspace.read"}),
        acl=allow_read_only_tool,
    )
    if pack.implementation != "rust" or pack.selection.selected("catalog") != "rust":
        raise AssertionError("interop profile did not select the Rust catalog")
    if not results:
        raise AssertionError("interop search returned no capabilities")
    if not text.startswith("# Kogwistar Agent Suite"):
        raise AssertionError("interop tool returned unexpected content")
    return {
        "mode": "python-rust-interop",
        "implementation": pack.implementation,
        "catalog": pack.selection.selected("catalog"),
        "search_ids": [result.descriptor.capability_id for result in results],
        "read_prefix": text[:48],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--workspace",
        type=Path,
        default=ROOT,
        help="workspace exposed by the developer profile",
    )
    parser.add_argument(
        "--mode",
        choices=("all", "full-rust", "full-python", "interop"),
        default="all",
    )
    arguments = parser.parse_args()
    workspace = arguments.workspace.resolve()
    runners = {
        "full-rust": full_rust,
        "full-python": full_python,
        "interop": interop,
    }
    selected = runners if arguments.mode == "all" else {arguments.mode: runners[arguments.mode]}
    for name, runner in selected.items():
        print(json.dumps(runner(workspace), sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
