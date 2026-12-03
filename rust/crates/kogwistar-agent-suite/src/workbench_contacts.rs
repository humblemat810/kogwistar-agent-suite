use std::{collections::BTreeSet, sync::Arc};

use serde_json::Value;

use crate::{
    errors::{SuiteError, SuiteResult},
    slack_contacts::SlackContactDirectorySource,
};

pub type EffectiveCapabilities = Arc<dyn Fn(&str) -> BTreeSet<String> + Send + Sync>;
pub type WorkbenchAcl = Arc<dyn Fn(&str, &Value) -> bool + Send + Sync>;
pub type ContactStreamAuthorizer<'a> = dyn Fn(&str, &str) -> bool + Send + Sync + 'a;
pub type ResourceAuthorizer = Box<dyn Fn(&str, &str, &str, &str) -> bool + Send + Sync>;
pub type StreamCallback = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

pub trait WorkbenchContactHost<ObservationT> {
    fn register_contact_observation_source(
        &mut self,
        source_id: &str,
        registration: WorkbenchContactRegistration<ObservationT>,
    ) -> SuiteResult<()>;

    fn resource_authorizer(&self) -> ResourceAuthorizer;
}

pub trait ContactProvider<ObservationT>: Send + Sync {
    fn provide(
        &self,
        workspace_id: &str,
        limit: usize,
        stream_authorizer: &ContactStreamAuthorizer<'_>,
    ) -> SuiteResult<Vec<ObservationT>>;

    fn provide_for_scan(
        &self,
        workspace_id: &str,
        payload: &Value,
        stream_authorizer: &ContactStreamAuthorizer<'_>,
    ) -> SuiteResult<Vec<ObservationT>>;
}

pub struct WorkbenchContactRegistration<ObservationT> {
    pub provider: Box<dyn ContactProvider<ObservationT>>,
    pub owns_stream: StreamCallback,
    pub authorize_stream: StreamCallback,
    pub scan_provider: Box<dyn ContactProvider<ObservationT>>,
}

impl<ObservationT> WorkbenchContactRegistration<ObservationT> {
    pub fn provide(
        &self,
        workspace_id: &str,
        limit: usize,
        stream_authorizer: &ContactStreamAuthorizer<'_>,
    ) -> SuiteResult<Vec<ObservationT>> {
        (self.provider).provide(workspace_id, limit, stream_authorizer)
    }

    pub fn provide_for_scan(
        &self,
        workspace_id: &str,
        payload: &Value,
        stream_authorizer: &ContactStreamAuthorizer<'_>,
    ) -> SuiteResult<Vec<ObservationT>> {
        (self.scan_provider).provide_for_scan(workspace_id, payload, stream_authorizer)
    }

    pub fn owns_stream(&self, workspace_id: &str, stream_id: &str) -> bool {
        (self.owns_stream)(workspace_id, stream_id)
    }

    pub fn authorize_stream(&self, workspace_id: &str, stream_id: &str) -> bool {
        (self.authorize_stream)(workspace_id, stream_id)
    }
}

struct SlackWorkbenchProvider<ObservationT> {
    source: Arc<SlackContactDirectorySource<ObservationT>>,
    effective_capabilities: EffectiveCapabilities,
    acl: Option<WorkbenchAcl>,
}

impl<ObservationT> Clone for SlackWorkbenchProvider<ObservationT> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            effective_capabilities: self.effective_capabilities.clone(),
            acl: self.acl.clone(),
        }
    }
}

impl<ObservationT> SlackWorkbenchProvider<ObservationT> {
    fn capabilities(&self, workspace_id: &str) -> SuiteResult<Vec<String>> {
        let capabilities = (self.effective_capabilities)(workspace_id);
        if capabilities
            .iter()
            .any(|capability| capability.trim().is_empty())
        {
            return Err(SuiteError::Invalid(
                "effective capabilities must be an explicit set of non-blank strings".into(),
            ));
        }
        Ok(capabilities.into_iter().collect())
    }
}

impl<ObservationT> ContactProvider<ObservationT> for SlackWorkbenchProvider<ObservationT> {
    fn provide(
        &self,
        workspace_id: &str,
        limit: usize,
        stream_authorizer: &ContactStreamAuthorizer<'_>,
    ) -> SuiteResult<Vec<ObservationT>> {
        let Some(stream_id) = self.source.stream_id_for_workspace(workspace_id)? else {
            return Ok(Vec::new());
        };
        let capabilities = self.capabilities(workspace_id)?;
        let source = &self.source;
        let acl = self.acl.clone();
        let observations = source.list_observations(
            workspace_id,
            &serde_json::json!({
                "workspace_id": workspace_id,
                "source_stream_ids": [stream_id],
                "observation_limit": limit,
            }),
            &capabilities,
            acl.as_deref(),
            &move |workspace_id, requested_stream_id| {
                stream_authorizer(workspace_id, requested_stream_id)
            },
        )?;
        if observations.len() > limit {
            return Err(SuiteError::Invalid(
                "Slack contact source exceeded host observation limit".into(),
            ));
        }
        Ok(observations)
    }

    fn provide_for_scan(
        &self,
        workspace_id: &str,
        payload: &Value,
        stream_authorizer: &ContactStreamAuthorizer<'_>,
    ) -> SuiteResult<Vec<ObservationT>> {
        if payload.get("workspace_id").and_then(Value::as_str) != Some(workspace_id) {
            return Err(SuiteError::Invalid(
                "Slack contact scan payload must match workspace".into(),
            ));
        }
        let limit = match payload.get("observation_limit") {
            None => 250,
            Some(value) => {
                if value.is_boolean() || !value.is_u64() {
                    return Err(SuiteError::Invalid(
                        "Slack contact scan observation_limit must be positive".into(),
                    ));
                }
                let limit = value.as_u64().unwrap_or_default() as usize;
                if limit == 0 {
                    return Err(SuiteError::Invalid(
                        "Slack contact scan observation_limit must be positive".into(),
                    ));
                }
                limit
            }
        };
        self.provide(workspace_id, limit, stream_authorizer)
    }
}

pub fn register_slack_contact_source<ObservationT: Send + Sync + 'static>(
    host: &mut impl WorkbenchContactHost<ObservationT>,
    source: Arc<SlackContactDirectorySource<ObservationT>>,
    effective_capabilities: EffectiveCapabilities,
    acl: Option<WorkbenchAcl>,
    source_id: &str,
) -> SuiteResult<()> {
    let resource_authorizer = host.resource_authorizer();
    let stream_source = source.clone();
    let owns_stream = Box::new(move |workspace_id: &str, stream_id: &str| {
        stream_source
            .stream_id_for_workspace(workspace_id)
            .ok()
            .flatten()
            .is_some_and(|source_stream_id| source_stream_id == stream_id)
    });
    let authorize_source = source.clone();
    let authorize_stream = Box::new(move |workspace_id: &str, stream_id: &str| {
        authorize_source
            .stream_id_for_workspace(workspace_id)
            .ok()
            .flatten()
            .is_some_and(|source_stream_id| source_stream_id == stream_id)
            && resource_authorizer(workspace_id, "slack_contact_directory", stream_id, "read")
    });
    let provider = SlackWorkbenchProvider {
        source,
        effective_capabilities,
        acl,
    };
    let registration = WorkbenchContactRegistration {
        provider: Box::new(provider.clone()),
        owns_stream,
        authorize_stream,
        scan_provider: Box::new(provider),
    };
    host.register_contact_observation_source(source_id, registration)
}
