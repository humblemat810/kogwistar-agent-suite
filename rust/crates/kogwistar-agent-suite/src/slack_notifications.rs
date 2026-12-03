use std::collections::{BTreeMap, BTreeSet};

use crate::{
    authorization::{require_acl, require_capabilities, AclResolver},
    canonical::sha256,
    catalog::{CapabilityDescriptor, CapabilityKind},
    errors::{SuiteError, SuiteResult},
};
use regex::Regex;
use serde_json::{json, Value};

pub const MAX_CHANNELS: usize = 1_000;
pub const MAX_EVENTS: usize = 10_000;

pub type NotificationAcl<'a> = AclResolver<'a>;

pub trait SlackMessageClient: Send + Sync {
    fn conversations_history(&self, arguments: &Value) -> SuiteResult<Value>;
}

pub struct NotificationEventInput<'a> {
    pub event_id: &'a str,
    pub workspace_id: &'a str,
    pub source_id: &'a str,
    pub source_revision_id: &'a str,
    pub occurred_at_epoch_ms: i64,
    pub title: &'a str,
    pub severity: &'a str,
    pub dedupe_key: &'a str,
    pub action_required: bool,
    pub duplicate_key: &'a str,
}

pub trait NotificationEventFactory<ObservationT>: Send + Sync {
    fn make_event(&self, input: NotificationEventInput<'_>) -> SuiteResult<ObservationT>;
}

pub struct NotificationEventFn<F, ObservationT>(pub F)
where
    F: for<'a> Fn(NotificationEventInput<'a>) -> SuiteResult<ObservationT> + Send + Sync;

impl<F, ObservationT> NotificationEventFactory<ObservationT>
    for NotificationEventFn<F, ObservationT>
where
    F: for<'a> Fn(NotificationEventInput<'a>) -> SuiteResult<ObservationT> + Send + Sync,
{
    fn make_event(&self, input: NotificationEventInput<'_>) -> SuiteResult<ObservationT> {
        (self.0)(input)
    }
}

pub struct NotificationWindow {
    pub start_epoch_seconds: f64,
    pub end_epoch_seconds: f64,
}

pub struct SlackNotificationSource<ObservationT> {
    client: Box<dyn SlackMessageClient>,
    workspaces: BTreeMap<String, Vec<String>>,
    event_factory: Box<dyn NotificationEventFactory<ObservationT>>,
    acl: Box<NotificationAcl<'static>>,
    effective_capabilities: BTreeSet<String>,
    max_channels: usize,
    max_events: usize,
}

impl<ObservationT> SlackNotificationSource<ObservationT> {
    pub fn new(
        client: impl SlackMessageClient + 'static,
        workspaces: impl IntoIterator<Item = (String, Vec<String>)>,
        event_factory: impl NotificationEventFactory<ObservationT> + 'static,
        acl: impl Fn(&str, &Value) -> bool + Send + Sync + 'static,
        effective_capabilities: impl IntoIterator<Item = String>,
        max_channels: usize,
        max_events: usize,
    ) -> SuiteResult<Self> {
        let effective_capabilities: BTreeSet<String> = effective_capabilities.into_iter().collect();
        if max_channels == 0 || max_channels > MAX_CHANNELS {
            return Err(SuiteError::Invalid(format!(
                "max_channels must be between 1 and {MAX_CHANNELS}"
            )));
        }
        if max_events == 0 || max_events > MAX_EVENTS {
            return Err(SuiteError::Invalid(format!(
                "max_events must be between 1 and {MAX_EVENTS}"
            )));
        }
        let mut bindings = BTreeMap::new();
        for (workspace_id, channel_ids) in workspaces {
            if workspace_id.trim().is_empty() {
                return Err(SuiteError::Invalid(
                    "workspace IDs must be non-empty strings".into(),
                ));
            }
            let mut channels = Vec::new();
            for channel in channel_ids {
                let channel = channel.trim();
                if channels.iter().any(|existing| existing == channel) {
                    continue;
                }
                channels.push(channel.to_string());
            }
            if channels.is_empty() || channels.len() > max_channels {
                return Err(SuiteError::Invalid(
                    "workspace channel bindings are empty or exceed the bound".into(),
                ));
            }
            if channels.iter().any(|channel| !slack_id(channel)) {
                return Err(SuiteError::Invalid(
                    "channel IDs must be valid Slack identifiers".into(),
                ));
            }
            if bindings
                .insert(workspace_id.trim().to_string(), channels)
                .is_some()
            {
                return Err(SuiteError::Invalid(
                    "workspace IDs must be unique after normalization".into(),
                ));
            }
        }
        if bindings.is_empty() {
            return Err(SuiteError::Invalid(
                "explicit workspace-to-channel bindings are required".into(),
            ));
        }
        Ok(Self {
            client: Box::new(client),
            workspaces: bindings,
            event_factory: Box::new(event_factory),
            acl: Box::new(acl),
            effective_capabilities,
            max_channels,
            max_events,
        })
    }

    pub fn list_sources(
        &self,
        workspace_id: &str,
        _recipient_id: &str,
    ) -> SuiteResult<Vec<String>> {
        Ok(self
            .channels(workspace_id)?
            .into_iter()
            .map(|channel| source_id(workspace_id, &channel))
            .collect())
    }

    pub fn max_channels(&self) -> usize {
        self.max_channels
    }

    pub fn descriptors(&self) -> SuiteResult<Vec<CapabilityDescriptor>> {
        Ok(vec![CapabilityDescriptor {
            capability_id: "source:slack.notifications".into(),
            name: "Slack notification source".into(),
            kind: CapabilityKind::Tool,
            summary: "Read bounded Slack channel events for host notification composition.".into(),
            required_capabilities: vec!["slack.read".into()],
            tags: vec![
                "adapter".into(),
                "notification-source".into(),
                "slack".into(),
                "read".into(),
            ],
            provider_id: "kogwistar-agent-suite".into(),
            semantic_ready: false,
            metadata: [
                ("side_effect".to_string(), "read".to_string()),
                (
                    "execution".to_string(),
                    "host_notification_contract".to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        }])
    }

    pub fn read_window(
        &self,
        workspace_id: &str,
        recipient_id: &str,
        source_ids: &[String],
        window: NotificationWindow,
        max_events: usize,
    ) -> SuiteResult<Vec<ObservationT>> {
        if window.end_epoch_seconds < window.start_epoch_seconds {
            return Err(SuiteError::Invalid(
                "notification window is reversed".into(),
            ));
        }
        if max_events == 0 || max_events > self.max_events {
            return Err(SuiteError::Invalid(
                "max_events exceeds Slack source bound".into(),
            ));
        }
        let expected = self.list_sources(workspace_id, recipient_id)?;
        let source_set: BTreeSet<&String> = source_ids.iter().collect();
        let expected_set: BTreeSet<&String> = expected.iter().collect();
        if source_set != expected_set || source_ids.len() != expected.len() {
            return Err(SuiteError::Invalid(
                "source IDs do not match configured Slack channels".into(),
            ));
        }
        let mut events = Vec::new();
        for source_id in source_ids {
            if events.len() >= max_events {
                break;
            }
            let channel_id = self.channel_for_source(workspace_id, source_id)?;
            let mut seen_cursors = BTreeSet::new();
            let mut cursor: Option<String> = None;
            loop {
                let mut request = json!({
                    "workspace_id": workspace_id,
                    "recipient_id": recipient_id,
                    "source_id": source_id,
                    "channel_id": channel_id,
                    "oldest": window_timestamp(window.start_epoch_seconds),
                    "latest": window_timestamp(window.end_epoch_seconds),
                    "limit": (max_events - events.len()).min(self.max_events),
                });
                if let Some(cursor) = &cursor {
                    request
                        .as_object_mut()
                        .unwrap()
                        .insert("cursor".into(), Value::String(cursor.clone()));
                }
                require_capabilities(
                    &["slack.read".to_string()],
                    &self
                        .effective_capabilities
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>(),
                    "slack.notifications.read",
                )?;
                require_acl("slack.notifications.read", &request, Some(&self.acl))?;
                let response = self.client.conversations_history(&request)?;
                require_acl("slack.notifications.read", &request, Some(&self.acl))?;
                if response.get("ok").and_then(Value::as_bool) != Some(true) {
                    return Err(SuiteError::Invalid(
                        "Slack history returned an unsuccessful response".into(),
                    ));
                }
                let messages = response
                    .get("messages")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        SuiteError::Invalid("Slack history returned malformed messages".into())
                    })?;
                for message in messages {
                    if !message.is_object() {
                        return Err(SuiteError::Invalid(
                            "Slack history contains malformed message".into(),
                        ));
                    }
                    events.push(self.event(workspace_id, source_id, &channel_id, message)?);
                    if events.len() > max_events {
                        return Err(SuiteError::Invalid(
                            "Slack history exceeds notification event bound".into(),
                        ));
                    }
                }
                if response.get("has_more").and_then(Value::as_bool) != Some(true) {
                    break;
                }
                if events.len() >= max_events {
                    return Err(SuiteError::Invalid(
                        "Slack history exceeds notification event bound".into(),
                    ));
                }
                let next_cursor = response
                    .get("response_metadata")
                    .and_then(|metadata| metadata.get("next_cursor"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|cursor| !cursor.is_empty())
                    .ok_or_else(|| {
                        SuiteError::Invalid("Slack history has_more response lacks a cursor".into())
                    })?;
                if !seen_cursors.insert(next_cursor.to_string())
                    || Some(next_cursor) == cursor.as_deref()
                {
                    return Err(SuiteError::Invalid(
                        "Slack history pagination cursor repeated".into(),
                    ));
                }
                cursor = Some(next_cursor.to_string());
            }
        }
        Ok(events)
    }

    fn channels(&self, workspace_id: &str) -> SuiteResult<Vec<String>> {
        self.workspaces
            .get(workspace_id)
            .cloned()
            .ok_or_else(|| SuiteError::Invalid("Slack workspace is not configured".into()))
    }

    fn channel_for_source(
        &self,
        workspace_id: &str,
        requested_source_id: &str,
    ) -> SuiteResult<String> {
        for channel in self.channels(workspace_id)? {
            if source_id(workspace_id, &channel) == requested_source_id {
                return Ok(channel);
            }
        }
        Err(SuiteError::Invalid(
            "unknown Slack notification source".into(),
        ))
    }

    fn event(
        &self,
        workspace_id: &str,
        source_id: &str,
        channel_id: &str,
        message: &Value,
    ) -> SuiteResult<ObservationT> {
        let ts = message
            .get("ts")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                SuiteError::Invalid("Slack message requires non-empty ts and text".into())
            })?;
        let text = message
            .get("text")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                SuiteError::Invalid("Slack message requires non-empty ts and text".into())
            })?;
        let event_id = format!("{source_id}:{ts}");
        let revision = sha256(message);
        let occurred_at = timestamp(ts)?;
        let thread_ts = message
            .get("thread_ts")
            .and_then(Value::as_str)
            .unwrap_or(ts);
        self.event_factory.make_event(NotificationEventInput {
            event_id: &event_id,
            workspace_id,
            source_id,
            source_revision_id: &format!("slack:{channel_id}:{ts}:{revision}"),
            occurred_at_epoch_ms: occurred_at,
            title: text,
            severity: "normal",
            dedupe_key: &format!("slack:{channel_id}:{thread_ts}"),
            action_required: false,
            duplicate_key: &event_id,
        })
    }
}

fn source_id(workspace_id: &str, channel_id: &str) -> String {
    format!("slack:{workspace_id}:{channel_id}:messages")
}

fn timestamp(value: &str) -> SuiteResult<i64> {
    let seconds_float = value
        .parse::<f64>()
        .map_err(|_| SuiteError::Invalid("Slack message timestamp is invalid".into()))?;
    let milliseconds = (seconds_float * 1_000.0).floor();
    if !milliseconds.is_finite() {
        return Err(SuiteError::Invalid(
            "Slack message timestamp is invalid".into(),
        ));
    }
    Ok(milliseconds as i64)
}

fn window_timestamp(value: f64) -> String {
    format!("{value:?}")
}

fn slack_id(value: &str) -> bool {
    static SLACK_ID: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    SLACK_ID
        .get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{1,128}$").unwrap())
        .is_match(value)
}
