from __future__ import annotations

import importlib.util

import pytest

from kogwistar_agent_suite import developer_profile
from kogwistar_agent_suite.implementation_selection import selection_from_env


@pytest.mark.ci
def test_default_selection_is_python() -> None:
    assert selection_from_env().mode == "python"


@pytest.mark.ci
def test_invalid_mode_fails_closed(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("KOGWISTAR_AGENT_IMPL_MODE", "javascript")
    with pytest.raises(ValueError, match="implementation must be"):
        selection_from_env()


@pytest.mark.ci
def test_shadow_mode_fails_closed(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("KOGWISTAR_AGENT_IMPL_MODE", "shadow")
    with pytest.raises(ValueError, match="shadow implementation is not supported"):
        selection_from_env()


@pytest.mark.ci
def test_unsupported_seams_fail_closed(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("KOGWISTAR_AGENT_IMPL_TOOLS", "rust")
    with pytest.raises(RuntimeError, match="only supports catalog seam overrides"):
        selection_from_env()


@pytest.mark.ci
def test_seam_overrides_are_preserved(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("KOGWISTAR_AGENT_IMPL_MODE", "rust")
    monkeypatch.setenv("KOGWISTAR_AGENT_IMPL_TOOLS", "python")
    monkeypatch.setenv("KOGWISTAR_AGENT_IMPL_CATALOG", "rust")
    selection = selection_from_env()
    assert selection.mode == "rust"
    assert selection.selected("tools") == "python"
    assert selection.selected("catalog") == "rust"


@pytest.mark.ci
def test_rust_mode_selection_respects_native_extension_availability(tmp_path) -> None:
    native_available = (
        importlib.util.find_spec("kogwistar_agent_suite._rust") is not None
    )
    if native_available:
        pack = developer_profile(str(tmp_path), implementation="rust")
        assert pack.implementation == "rust"
    else:
        with pytest.raises(RuntimeError, match="_rust extension is required"):
            developer_profile(str(tmp_path), implementation="rust")


@pytest.mark.ci
def test_explicit_unsupported_seams_fail_closed(tmp_path) -> None:
    with pytest.raises(RuntimeError, match="only supports catalog seam overrides"):
        developer_profile(str(tmp_path), seams={"tools": "rust"})


@pytest.mark.ci
def test_explicit_shadow_mode_fails_closed(tmp_path) -> None:
    with pytest.raises(ValueError, match="shadow implementation is not supported"):
        developer_profile(str(tmp_path), implementation="shadow")


@pytest.mark.ci
def test_python_profile_remains_available(tmp_path) -> None:
    pack = developer_profile(str(tmp_path))
    assert pack.implementation == "python"
