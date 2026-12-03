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
def test_rust_mode_catalog_search_serializes_capabilities(tmp_path) -> None:
    if importlib.util.find_spec("kogwistar_agent_suite._rust") is None:
        pytest.skip("native extension is not installed")
    pack = developer_profile(str(tmp_path), implementation="rust")
    results = pack.search(
        "workspace",
        allowed_capabilities=frozenset({"workspace.read"}),
        limit=5,
    )
    assert any(
        result.descriptor.capability_id == "tool:workspace.list_files"
        for result in results
    )


@pytest.mark.ci
def test_rust_catalog_payload_converts_sets_and_tuples(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    import json

    from kogwistar_agent_suite import _rust_bridge

    captured: list[list[dict[str, object]]] = []

    class FakeExtension:
        def __init__(self) -> None:
            pass

        def search(
            self,
            descriptors: list[dict[str, object]],
            *,
            query: str,
            allowed_capabilities: list[str],
            mode: str,
            limit: int,
        ) -> list[dict[str, object]]:
            captured.append(descriptors)
            json.dumps(descriptors)
            json.dumps(allowed_capabilities)
            return []

    monkeypatch.setattr(_rust_bridge, "RustAgentSuiteExtension", FakeExtension)
    pack = developer_profile(str(tmp_path), implementation="rust")
    assert pack.search("workspace", allowed_capabilities=frozenset({"workspace.read"})) == ()
    assert captured
    assert isinstance(captured[0][0]["required_capabilities"], list)
    assert isinstance(captured[0][0]["tags"], list)


@pytest.mark.ci
def test_native_capability_search_returns_ranked_results() -> None:
    import json

    if importlib.util.find_spec("kogwistar_agent_suite._rust") is None:
        pytest.skip("native extension is not installed")
    from kogwistar_agent_suite._rust import capability_search_json

    descriptor = {
        "capability_id": "tool:workspace.read_text",
        "name": "Read workspace text",
        "kind": "tool",
        "summary": "Read bounded UTF-8 text below the configured workspace root.",
        "required_capabilities": ["workspace.read"],
        "tags": ["tool", "read"],
        "provider_id": "kogwistar-agent-suite",
        "semantic_ready": False,
        "metadata": {"side_effect": "read"},
    }
    payload = {
        "descriptors": [descriptor],
        "query": "workspace",
        "allowed_capabilities": ["workspace.read"],
        "mode": "lexical",
        "limit": 5,
    }
    results = json.loads(capability_search_json(json.dumps(payload)))
    assert isinstance(results, list)
    assert results[0]["descriptor"]["capability_id"] == "tool:workspace.read_text"
    assert results[0]["match"] == "lexical"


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
