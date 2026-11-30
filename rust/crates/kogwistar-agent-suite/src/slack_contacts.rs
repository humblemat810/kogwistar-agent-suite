use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::{
    authorization::{require_acl, require_capabilities, AclResolver},
    canonical::sha256,
    catalog::{CapabilityDescriptor, CapabilityKind},
    errors::{SuiteError, SuiteResult},
    plugins::PluginManifest,
};
use regex::Regex;
use serde_json::{json, Value};

pub const SLACK_CONTACT_DIRECTORY_PLUGIN_ID: &str = "kogwistar-agent-suite.slack-contact-directory";
const MAX_PAGE_SIZE: usize = 200;
const MAX_PAGES: usize = 100;
const MAX_USERS: usize = 10_000;

pub fn default_max_users() -> usize {
    MAX_USERS
}

pub type AuthorizeContactStream<'a> = dyn Fn(&str, &str) -> bool + Send + Sync + 'a;
pub type DirectoryAcl<'a> = AclResolver<'a>;
pub type ClockFn = Arc<dyn Fn() -> u64 + Send + Sync>;

pub trait SlackDirectoryClient: Send + Sync {
    fn users_list(&self, arguments: &Value) -> SuiteResult<Value>;

    fn close(&self) -> SuiteResult<()> {
        Ok(())
    }
}

pub struct ContactPointInput<'a> {
    pub channel: &'a str,
    pub provider: &'a str,
    pub value: &'a str,
    pub verification: &'a str,
}

pub trait ContactPointFactory: Send + Sync {
    fn make_contact_point(&self, input: ContactPointInput<'_>) -> SuiteResult<serde_json::Value>;
}

pub struct ContactPointFn<F>(pub F)
where
    F: for<'a> Fn(ContactPointInput<'a>) -> SuiteResult<serde_json::Value> + Send + Sync;

impl<F> ContactPointFactory for ContactPointFn<F>
where
    F: for<'a> Fn(ContactPointInput<'a>) -> SuiteResult<serde_json::Value> + Send + Sync,
{
    fn make_contact_point(&self, input: ContactPointInput<'_>) -> SuiteResult<serde_json::Value> {
        (self.0)(input)
    }
}

pub struct ContactObservationInput<'a> {
    pub workspace_id: &'a str,
    pub stream_id: &'a str,
    pub entity_id: &'a str,
    pub source_document_ids: Vec<String>,
    pub evidence_revision_ids: Vec<String>,
    pub observed_at_ms: u64,
    pub display_names: Vec<String>,
    pub contact_points: Vec<Value>,
}

pub trait ContactObservationFactory<ObservationT>: Send + Sync {
    fn make_observation(&self, input: ContactObservationInput<'_>) -> SuiteResult<ObservationT>;
}

pub struct ContactObservationFn<F, ObservationT>(pub F)
where
    F: for<'a> Fn(ContactObservationInput<'a>) -> SuiteResult<ObservationT> + Send + Sync;

impl<F, ObservationT> ContactObservationFactory<ObservationT>
    for ContactObservationFn<F, ObservationT>
where
    F: for<'a> Fn(ContactObservationInput<'a>) -> SuiteResult<ObservationT> + Send + Sync,
{
    fn make_observation(&self, input: ContactObservationInput<'_>) -> SuiteResult<ObservationT> {
        (self.0)(input)
    }
}

pub struct SlackContactDirectorySource<ObservationT> {
    client: Box<dyn SlackDirectoryClient>,
    workspaces: BTreeMap<String, String>,
    contact_point_factory: Box<dyn ContactPointFactory>,
    observation_factory: Box<dyn ContactObservationFactory<ObservationT>>,
    clock_ms: ClockFn,
    page_size: usize,
    max_pages: usize,
    max_users: usize,
}

impl<ObservationT> SlackContactDirectorySource<ObservationT> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: impl SlackDirectoryClient + 'static,
        workspaces: impl IntoIterator<Item = (String, String)>,
        contact_point_factory: impl ContactPointFactory + 'static,
        observation_factory: impl ContactObservationFactory<ObservationT> + 'static,
        page_size: usize,
        max_pages: usize,
        max_users: usize,
        clock_ms: Option<ClockFn>,
    ) -> SuiteResult<Self> {
        let mut bindings = BTreeMap::new();
        for (workspace_id, team_id) in workspaces {
            if workspace_id.trim().is_empty() {
                return Err(SuiteError::Invalid(
                    "workspace IDs must be non-empty strings".into(),
                ));
            }
            if !slack_id(&team_id) {
                return Err(SuiteError::Invalid(
                    "team IDs must be valid Slack identifiers".into(),
                ));
            }
            if bindings
                .insert(workspace_id.trim().to_string(), team_id)
                .is_some()
            {
                return Err(SuiteError::Invalid(
                    "workspace IDs must be unique after normalization".into(),
                ));
            }
        }
        if bindings.is_empty() {
            return Err(SuiteError::Invalid(
                "explicit workspace-to-team bindings are required".into(),
            ));
        }
        if page_size == 0 || page_size > MAX_PAGE_SIZE {
            return Err(SuiteError::Invalid(format!(
                "page_size must be between 1 and {MAX_PAGE_SIZE}"
            )));
        }
        if max_pages == 0 || max_pages > MAX_PAGES {
            return Err(SuiteError::Invalid(format!(
                "max_pages must be between 1 and {MAX_PAGES}"
            )));
        }
        if max_users == 0 || max_users > page_size.saturating_mul(max_pages) {
            return Err(SuiteError::Invalid(
                "max_users must fit within the configured page bound".into(),
            ));
        }
        Ok(Self {
            client: Box::new(client),
            workspaces: bindings,
            contact_point_factory: Box::new(contact_point_factory),
            observation_factory: Box::new(observation_factory),
            clock_ms: clock_ms.unwrap_or_else(|| {
                Arc::new(move || {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|elapsed| elapsed.as_millis() as u64)
                        .unwrap_or_default()
                })
            }),
            page_size,
            max_pages,
            max_users,
        })
    }

    pub fn manifest(&self) -> SuiteResult<PluginManifest> {
        PluginManifest::new(SLACK_CONTACT_DIRECTORY_PLUGIN_ID, "0.1.0", ["slack.read"])
    }

    pub fn descriptors(&self) -> SuiteResult<Vec<CapabilityDescriptor>> {
        let manifest = self.manifest()?;
        Ok(vec![CapabilityDescriptor {
            capability_id: "tool:slack.list_contact_directory".into(),
            name: "Read Slack contact directory".into(),
            kind: CapabilityKind::Tool,
            summary:
                "Read a bounded, explicitly authorized Slack directory as unverified contact claims."
                    .into(),
            required_capabilities: vec!["slack.read".into()],
            tags: vec!["adapter".into(), "read".into(), "contact-source".into()],
            provider_id: manifest.plugin_id,
            semantic_ready: false,
            metadata: [("side_effect".to_string(), "read".to_string())]
                .into_iter()
                .collect(),
        }])
    }

    pub fn stream_id_for_workspace(&self, workspace_id: &str) -> SuiteResult<Option<String>> {
        if workspace_id.trim().is_empty() {
            return Err(SuiteError::Invalid("workspace_id must be non-empty".into()));
        }
        Ok(self
            .workspaces
            .get(workspace_id)
            .map(|team_id| format!("slack:{team_id}:directory")))
    }

    pub fn list_observations(
        &self,
        workspace_id: &str,
        payload: &Value,
        effective_capabilities: &[String],
        acl: Option<&DirectoryAcl<'_>>,
        authorize_stream: &(impl Fn(&str, &str) -> bool + ?Sized),
    ) -> SuiteResult<Vec<ObservationT>> {
        if workspace_id.trim().is_empty() {
            return Err(SuiteError::Invalid("workspace_id must be non-empty".into()));
        }
        if payload.get("workspace_id").and_then(Value::as_str) != Some(workspace_id) {
            return Err(SuiteError::Invalid(
                "contact scan payload must match workspace".into(),
            ));
        }
        let Some(team_id) = self.workspaces.get(workspace_id) else {
            return Err(SuiteError::Invalid(
                "Slack workspace is not configured".into(),
            ));
        };
        let stream_id = format!("slack:{team_id}:directory");
        if !requested_streams(payload.get("source_stream_ids"))?.contains(&stream_id) {
            return Ok(Vec::new());
        }
        let request = json!({
            "workspace_id": workspace_id,
            "team_id": team_id,
            "source_id": stream_id,
            "side_effect": "read",
        });
        let mut has_read_page = false;
        let users = self.read_users(
            team_id,
            &request,
            effective_capabilities,
            acl,
            authorize_stream,
            &mut has_read_page,
        )?;
        let observed_at_ms = (self.clock_ms)();
        let mut observations = Vec::new();
        for user in users {
            if is_non_person_account(&user) {
                continue;
            }
            observations.push(self.observation(
                workspace_id,
                team_id,
                &user,
                stream_id.as_str(),
                observed_at_ms,
            )?);
        }
        Ok(observations)
    }

    #[allow(clippy::too_many_arguments)]
    fn read_users(
        &self,
        team_id: &str,
        request: &Value,
        effective_capabilities: &[String],
        acl: Option<&DirectoryAcl<'_>>,
        authorize_stream: &(impl Fn(&str, &str) -> bool + ?Sized),
        has_read_page: &mut bool,
    ) -> SuiteResult<Vec<Value>> {
        let mut users: BTreeMap<String, Value> = BTreeMap::new();
        let mut seen_cursors = BTreeSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..self.max_pages {
            self.authorize_page(
                request,
                request["source_id"].as_str().unwrap_or_default(),
                effective_capabilities,
                acl,
                authorize_stream,
                *has_read_page,
            )?;
            let mut arguments = json!({"team_id": team_id, "limit": self.page_size});
            if let Some(cursor) = &cursor {
                arguments["cursor"] = Value::String(cursor.clone());
            }
            let response = self.client.users_list(&arguments)?;
            let payload = response_payload(response)?;
            self.authorize_page(
                request,
                request["source_id"].as_str().unwrap_or_default(),
                effective_capabilities,
                acl,
                authorize_stream,
                true,
            )?;
            *has_read_page = true;
            if payload.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(SuiteError::Invalid(
                    "Slack users.list returned an unsuccessful response".into(),
                ));
            }
            let members = payload
                .get("members")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    SuiteError::Invalid("Slack users.list returned a malformed page".into())
                })?;
            let metadata = payload.get("response_metadata").ok_or_else(|| {
                SuiteError::Invalid("Slack users.list returned a malformed page".into())
            })?;
            if !metadata.is_object() {
                return Err(SuiteError::Invalid(
                    "Slack users.list returned a malformed page".into(),
                ));
            }
            for member in members {
                if !member.is_object() {
                    return Err(SuiteError::Invalid(
                        "Slack users.list contains a malformed member".into(),
                    ));
                }
                validate_user_flags(member)?;
                let user_id = member
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| slack_id(id))
                    .ok_or_else(|| {
                        SuiteError::Invalid("Slack member has an invalid user ID".into())
                    })?;
                let previous = users.get(user_id);
                if previous.is_some_and(|previous| previous != member) {
                    return Err(SuiteError::Invalid(
                        "Slack users.list returned conflicting duplicate users".into(),
                    ));
                }
                users.insert(user_id.to_string(), member.clone());
                if users.len() > self.max_users {
                    return Err(SuiteError::Invalid(
                        "Slack directory exceeds max_users".into(),
                    ));
                }
            }
            let next_cursor = metadata
                .get("next_cursor")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if next_cursor.is_empty() {
                return Ok(users.into_values().collect());
            }
            if !seen_cursors.insert(next_cursor.to_string())
                || Some(next_cursor) == cursor.as_deref()
            {
                return Err(SuiteError::Invalid(
                    "Slack users.list pagination cursor repeated".into(),
                ));
            }
            cursor = Some(next_cursor.to_string());
        }
        Err(SuiteError::Invalid(
            "Slack directory exceeds max_pages".into(),
        ))
    }

    fn authorize_page(
        &self,
        request: &Value,
        stream_id: &str,
        effective_capabilities: &[String],
        acl: Option<&DirectoryAcl<'_>>,
        authorize_stream: &(impl Fn(&str, &str) -> bool + ?Sized),
        after_read: bool,
    ) -> SuiteResult<()> {
        require_acl("slack.contact_directory.read", request, acl)?;
        require_capabilities(
            &["slack.read".to_string()],
            effective_capabilities,
            "slack.contact_directory.read",
        )?;
        if !authorize_stream(
            request["workspace_id"].as_str().unwrap_or_default(),
            stream_id,
        ) {
            return Err(SuiteError::AclDenied {
                action: if after_read {
                    "Slack directory source authorization was revoked".into()
                } else {
                    "Slack directory source is not authorized".into()
                },
            });
        }
        Ok(())
    }

    fn observation(
        &self,
        workspace_id: &str,
        team_id: &str,
        user: &Value,
        stream_id: &str,
        observed_at_ms: u64,
    ) -> SuiteResult<ObservationT> {
        let user_id = user["id"].as_str().unwrap_or_default();
        if let Some(returned_team) = user.get("team_id").and_then(Value::as_str) {
            if returned_team != team_id {
                return Err(SuiteError::Invalid(
                    "Slack users.list returned a member from another team".into(),
                ));
            }
        }
        let profile = user.get("profile").cloned().unwrap_or_else(|| json!({}));
        if !profile.is_object() {
            return Err(SuiteError::Invalid(
                "Slack member profile is malformed".into(),
            ));
        }
        let names = display_names(user, &profile)?;
        let mut points = Vec::new();
        let mut point_fingerprint = Vec::new();
        points.push(
            self.contact_point_factory
                .make_contact_point(ContactPointInput {
                    channel: "im",
                    provider: "slack",
                    value: user_id,
                    verification: "claimed",
                })?,
        );
        point_fingerprint.push(json!({"channel": "im", "value": user_id}));
        if let Some(email) = profile
            .get("email")
            .and_then(Value::as_str)
            .filter(|email| !email.trim().is_empty())
        {
            let email = email.trim();
            let point = self
                .contact_point_factory
                .make_contact_point(ContactPointInput {
                    channel: "email",
                    provider: "slack",
                    value: email,
                    verification: "claimed",
                });
            if let Ok(point) = point {
                points.push(point);
                point_fingerprint.push(json!({"channel": "email", "value": email}));
            }
        }
        if let Some(phone) = profile
            .get("phone")
            .and_then(Value::as_str)
            .filter(|phone| !phone.trim().is_empty())
        {
            if let Some(phone) = normalize_explicit_e164(phone) {
                points.push(
                    self.contact_point_factory
                        .make_contact_point(ContactPointInput {
                            channel: "phone",
                            provider: "slack",
                            value: &phone,
                            verification: "claimed",
                        })?,
                );
                point_fingerprint.push(json!({"channel": "phone", "value": phone}));
            }
        }
        let revision_payload = json!({
            "team_id": team_id,
            "user_id": user_id,
            "names": names,
            "contact_points": point_fingerprint,
            "deleted": user.get("deleted").and_then(Value::as_bool).unwrap_or(false),
            "is_bot": user.get("is_bot").and_then(Value::as_bool).unwrap_or(false),
            "is_app_user": user.get("is_app_user").and_then(Value::as_bool).unwrap_or(false),
        });
        let revision = sha256(&revision_payload);
        self.observation_factory
            .make_observation(ContactObservationInput {
                workspace_id,
                stream_id,
                entity_id: &format!("slack-user:{team_id}:{user_id}"),
                source_document_ids: vec![format!("slack-user-record:{team_id}:{user_id}")],
                evidence_revision_ids: vec![format!("sha256:{revision}")],
                observed_at_ms,
                display_names: names,
                contact_points: points,
            })
    }

    pub fn close(&self) -> SuiteResult<()> {
        self.client.close()
    }
}

fn requested_streams(value: Option<&Value>) -> SuiteResult<Vec<String>> {
    let Some(Value::Array(values)) = value else {
        return Err(SuiteError::Invalid(
            "contact scan requires source_stream_ids".into(),
        ));
    };
    let mut streams = Vec::new();
    for value in values {
        let Some(stream_id) = value.as_str().map(str::trim).filter(|id| !id.is_empty()) else {
            return Err(SuiteError::Invalid(
                "source_stream_ids must contain non-empty strings".into(),
            ));
        };
        streams.push(stream_id.to_string());
    }
    if streams.len() != streams.iter().collect::<BTreeSet<_>>().len() {
        return Err(SuiteError::Invalid(
            "source_stream_ids must be unique".into(),
        ));
    }
    Ok(streams)
}

fn response_payload(response: Value) -> SuiteResult<Value> {
    if response.is_object() {
        Ok(response)
    } else {
        Err(SuiteError::Invalid(
            "Slack users.list returned a malformed response".into(),
        ))
    }
}

fn display_names(user: &Value, profile: &Value) -> SuiteResult<Vec<String>> {
    let candidates = [
        profile.get("real_name").and_then(Value::as_str),
        user.get("real_name").and_then(Value::as_str),
        profile.get("display_name").and_then(Value::as_str),
        user.get("name").and_then(Value::as_str),
    ];
    let mut names = Vec::new();
    for value in candidates.into_iter().flatten() {
        let name = value.trim();
        if name.is_empty() {
            continue;
        }
        if name.len() > 256
            || name
                .chars()
                .any(|char| (char as u32) < 0x20 || char == '\u{7f}')
        {
            return Err(SuiteError::Invalid(
                "Slack profile contains an invalid display name".into(),
            ));
        }
        if !names.iter().any(|existing| existing == name) {
            names.push(name.to_string());
        }
    }
    Ok(names)
}

fn normalize_explicit_e164(value: &str) -> Option<String> {
    let candidate = value.trim();
    if !candidate.starts_with('+')
        || candidate.matches('+').count() != 1
        || !candidate
            .chars()
            .all(|char| matches!(char, '+' | '0'..='9' | ' ' | '(' | ')' | '-' | '.'))
    {
        return None;
    }
    let normalized = format!(
        "+{}",
        candidate
            .chars()
            .filter(|char| char.is_ascii_digit())
            .collect::<String>()
    );
    normalized_matches(&normalized).then_some(normalized)
}

fn normalized_matches(value: &str) -> bool {
    static E164: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    E164.get_or_init(|| Regex::new(r"^\+[1-9][0-9]{1,14}$").unwrap())
        .is_match(value)
}

fn slack_id(value: &str) -> bool {
    static SLACK_ID: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    SLACK_ID
        .get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{1,128}$").unwrap())
        .is_match(value)
}

fn is_non_person_account(user: &Value) -> bool {
    ["deleted", "is_bot", "is_app_user"]
        .into_iter()
        .any(|flag| user.get(flag).and_then(Value::as_bool) == Some(true))
}

fn validate_user_flags(user: &Value) -> SuiteResult<()> {
    for flag in ["deleted", "is_bot", "is_app_user"] {
        if let Some(value) = user.get(flag) {
            if !value.is_null() && !value.is_boolean() {
                return Err(SuiteError::Invalid(format!(
                    "Slack member field {flag} must be boolean"
                )));
            }
        }
    }
    Ok(())
}
