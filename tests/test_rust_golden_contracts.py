from __future__ import annotations

import json
from datetime import UTC, datetime
from pathlib import Path

import pytest

from kogwistar_agent_suite import (
    SlackContactDirectorySource,
    SlackNotificationSource,
)

pytestmark = pytest.mark.ci


def _descriptor_json(descriptor: object) -> dict[str, object]:
    return {
        "capability_id": descriptor.capability_id,
        "name": descriptor.name,
        "kind": descriptor.kind.value,
        "summary": descriptor.summary,
        "required_capabilities": sorted(descriptor.required_capabilities),
        "tags": list(descriptor.tags),
        "provider_id": descriptor.provider_id,
        "semantic_ready": descriptor.semantic_ready,
        "metadata": descriptor.metadata,
    }


def _json_value(value: object) -> object:
    if isinstance(value, dict):
        return {key: _json_value(item) for key, item in value.items()}
    if isinstance(value, tuple):
        return [_json_value(item) for item in value]
    if isinstance(value, list):
        return [_json_value(item) for item in value]
    return value


def _directory_page(members: list[dict[str, object]], cursor: str = "") -> dict[str, object]:
    return {
        "ok": True,
        "members": members,
        "response_metadata": {"next_cursor": cursor},
    }


def test_slack_directory_matches_golden_contract() -> None:
    fixture = json.loads(Path("tests/golden/rust-parity.json").read_text("utf-8"))
    pages = [
        _directory_page(
            [
                {
                    "id": "U001",
                    "team_id": "T123",
                    "name": "morgan",
                    "real_name": "Morgan Lee",
                    "deleted": False,
                    "is_bot": False,
                    "profile": {
                        "display_name": "Morgan",
                        "email": "Morgan@Example.test",
                        "phone": "+1 (415) 555-0100",
                    },
                }
            ]
        )
    ]

    class Client:
        def __init__(self) -> None:
            self.pages = list(pages)

        def users_list(self, **kwargs: object) -> dict[str, object]:
            assert self.pages
            return self.pages.pop(0)

    source = SlackContactDirectorySource(
        client=Client(),
        workspaces={"workspace-a": "T123"},
        contact_point_factory=lambda **kwargs: kwargs,
        observation_factory=lambda **kwargs: kwargs,
        clock_ms=lambda: 123456,
    )
    assert _descriptor_json(source.descriptors()[0]) == fixture["slack_contact_directory"][
        "descriptor"
    ]
    observation = source.list_observations(
        "workspace-a",
        {
            "workspace_id": "workspace-a",
            "source_stream_ids": ("slack:T123:directory",),
        },
        effective_capabilities=frozenset({"slack.read"}),
        acl=lambda _action, _request: True,
        authorize_stream=lambda _workspace, _stream: True,
    )[0]
    assert _json_value({
        key: observation[key]
        for key in (
            "entity_id",
            "stream_id",
            "source_document_ids",
            "evidence_revision_ids",
            "observed_at_ms",
            "display_names",
        )
    }) == {
        key: fixture["slack_contact_directory"]["observation"][key]
        for key in (
            "entity_id",
            "stream_id",
            "source_document_ids",
            "evidence_revision_ids",
            "observed_at_ms",
            "display_names",
        )
    }
    assert [
        {"channel": point["channel"], "value": point["value"]}
        for point in observation["contact_points"]
    ] == fixture["slack_contact_directory"]["observation"]["contact_point_fingerprints"]


def test_slack_notification_matches_golden_contract() -> None:
    fixture = json.loads(Path("tests/golden/rust-parity.json").read_text("utf-8"))

    class Client:
        def conversations_history(self, **_kwargs: object) -> dict[str, object]:
            return {
                "ok": True,
                "messages": [
                    {
                        "ts": "1700000000.000001",
                        "text": "deploy completed",
                        "thread_ts": "1700000000.0",
                    }
                ],
            }

    source = SlackNotificationSource(
        client=Client(),
        workspaces={"workspace-a": ("C123",)},
        event_factory=lambda **kwargs: kwargs,
        acl=lambda _action, _request: True,
    )
    assert _descriptor_json(source.descriptors()[0]) == fixture["slack_notifications"][
        "descriptor"
    ]
    event = source.read_window(
        "workspace-a",
        "recipient-a",
        ("slack:workspace-a:C123:messages",),
        datetime.fromtimestamp(1699999999, UTC),
        datetime.fromtimestamp(1700000001, UTC),
        10,
    )[0]
    expected = dict(fixture["slack_notifications"]["event"])
    actual = {
        key: event[key]
        for key in expected
        if key != "occurred_at_epoch_ms"
    }
    actual["occurred_at_epoch_ms"] = int(event["occurred_at"].timestamp() * 1000)
    assert actual == expected
