use serde::Serialize;
use serde_json::Value;

use crate::authorization::{
    require_acl, require_approval, require_capabilities, AclResolver, ApprovalResolver,
};
use crate::catalog::{CapabilityDescriptor, CapabilityKind};
use crate::errors::{SuiteError, SuiteResult};
use crate::plugins::PluginManifest;

pub type JsonTransport<'a> =
    dyn Fn(&str, &str, Option<&Value>, Option<&Value>) -> SuiteResult<Value> + Send + Sync + 'a;
pub type TextFetcher<'a> = dyn Fn(&str) -> SuiteResult<String> + Send + Sync + 'a;
pub type LlmWikiParser<'a> = dyn Fn(&Value) -> SuiteResult<Value> + Send + Sync + 'a;
pub type SlackClient<'a> = dyn SlackTransport + Send + Sync + 'a;

pub trait SlackTransport {
    fn search_messages(&self, query: &str, limit: usize) -> SuiteResult<Value>;
    fn send_message(&self, channel: &str, text: &str) -> SuiteResult<Value>;
}

fn authorize(
    action: &str,
    request: &Value,
    required: &[&str],
    effective: &[String],
    acl: Option<&AclResolver<'_>>,
) -> SuiteResult<()> {
    require_acl(action, request, acl)?;
    require_capabilities(
        &required
            .iter()
            .map(|item| item.to_string())
            .collect::<Vec<_>>(),
        effective,
        action,
    )
}

fn limit(value: usize, maximum: usize) -> SuiteResult<usize> {
    if value == 0 || value > maximum {
        return Err(SuiteError::Invalid(format!(
            "limit must be between 1 and {maximum}"
        )));
    }
    Ok(value)
}

fn descriptor(
    capability_id: &str,
    name: &str,
    summary: &str,
    required: &[&str],
    provider_id: &str,
    side_effect: &str,
) -> CapabilityDescriptor {
    CapabilityDescriptor {
        capability_id: capability_id.into(),
        name: name.into(),
        kind: CapabilityKind::Tool,
        summary: summary.into(),
        required_capabilities: required.iter().map(|item| item.to_string()).collect(),
        tags: vec!["adapter".into(), side_effect.into()],
        provider_id: provider_id.into(),
        semantic_ready: false,
        metadata: [("side_effect".to_string(), side_effect.to_string())]
            .into_iter()
            .collect(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AdapterManifest {
    pub manifest: PluginManifest,
}

pub struct GitHubAdapter<'a> {
    transport: Box<JsonTransport<'a>>,
    pub repository: Option<String>,
}

impl<'a> GitHubAdapter<'a> {
    pub fn new(
        transport: impl Fn(&str, &str, Option<&Value>, Option<&Value>) -> SuiteResult<Value>
            + Send
            + Sync
            + 'a,
        repository: Option<String>,
    ) -> Self {
        Self {
            transport: Box::new(transport),
            repository,
        }
    }

    pub fn manifest(&self) -> SuiteResult<PluginManifest> {
        PluginManifest::new(
            "kogwistar-agent-suite.github",
            "0.1.0",
            ["github.read", "github.write"],
        )
    }

    pub fn descriptors(&self) -> SuiteResult<Vec<CapabilityDescriptor>> {
        let manifest = self.manifest()?;
        Ok(vec![
            descriptor(
                "tool:github.search_issues",
                "Search GitHub issues",
                "Search issues and pull requests with bounded results.",
                &["github.read"],
                &manifest.plugin_id,
                "read",
            ),
            descriptor(
                "tool:github.create_issue",
                "Create GitHub issue",
                "Create an issue only after explicit host approval.",
                &["github.write"],
                &manifest.plugin_id,
                "write",
            ),
        ])
    }

    pub fn search_issues(
        &self,
        query: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
        count: usize,
    ) -> SuiteResult<Value> {
        let request =
            serde_json::json!({"query": query, "repository": self.repository, "limit": count});
        authorize(
            "github.search_issues",
            &request,
            &["github.read"],
            effective,
            acl,
        )?;
        let count = limit(count, 100)?;
        let payload = (self.transport)(
            "GET",
            "/search/issues",
            Some(&serde_json::json!({"q": query, "per_page": count})),
            None,
        )?;
        let items = payload
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SuiteError::Invalid("GitHub search response items must be a sequence".into())
            })?;
        Ok(Value::Array(
            items
                .iter()
                .take(count)
                .filter(|item| item.is_object())
                .cloned()
                .collect(),
        ))
    }

    pub fn create_issue(
        &self,
        title: &str,
        body: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
        approve: Option<&ApprovalResolver<'_>>,
    ) -> SuiteResult<Value> {
        let request =
            serde_json::json!({"repository": self.repository, "title": title, "body": body});
        authorize(
            "github.create_issue",
            &request,
            &["github.write"],
            effective,
            acl,
        )?;
        let Some(repository) = &self.repository else {
            return Err(SuiteError::Invalid(
                "repository is required for issue creation".into(),
            ));
        };
        require_approval("github.create_issue", &request, approve)?;
        (self.transport)(
            "POST",
            &format!("/repos/{repository}/issues"),
            None,
            Some(&serde_json::json!({"title": title, "body": body})),
        )
    }
}

pub struct BrowserAdapter<'a> {
    fetch_text: Box<TextFetcher<'a>>,
    pub max_chars: usize,
}

impl<'a> BrowserAdapter<'a> {
    pub fn new(fetch_text: impl Fn(&str) -> SuiteResult<String> + Send + Sync + 'a) -> Self {
        Self {
            fetch_text: Box::new(fetch_text),
            max_chars: 200_000,
        }
    }

    pub fn with_max_chars(
        fetch_text: impl Fn(&str) -> SuiteResult<String> + Send + Sync + 'a,
        max_chars: usize,
    ) -> Self {
        Self {
            fetch_text: Box::new(fetch_text),
            max_chars: max_chars.max(1),
        }
    }

    pub fn descriptors(&self) -> Vec<CapabilityDescriptor> {
        vec![descriptor(
            "tool:browser.fetch_text",
            "Fetch browser text",
            "Fetch a bounded page through the host's browser transport.",
            &["browser.read"],
            "kogwistar-agent-suite.browser",
            "read",
        )]
    }

    pub fn fetch(
        &self,
        url: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
    ) -> SuiteResult<String> {
        let request = serde_json::json!({"url": url, "max_chars": self.max_chars});
        authorize(
            "browser.fetch_text",
            &request,
            &["browser.read"],
            effective,
            acl,
        )?;
        let text = (self.fetch_text)(url)?;
        Ok(text.chars().take(self.max_chars).collect())
    }
}

pub struct SlackAdapter<'a> {
    client: Box<SlackClient<'a>>,
}

impl<'a> SlackAdapter<'a> {
    pub fn new(client: impl SlackTransport + Send + Sync + 'a) -> Self {
        Self {
            client: Box::new(client),
        }
    }

    pub fn descriptors(&self) -> Vec<CapabilityDescriptor> {
        vec![
            descriptor(
                "tool:slack.search",
                "Search Slack",
                "Search messages with bounded results.",
                &["slack.read"],
                "kogwistar-agent-suite.slack",
                "read",
            ),
            descriptor(
                "tool:slack.send",
                "Send Slack message",
                "Send a message only after explicit approval.",
                &["slack.write"],
                "kogwistar-agent-suite.slack",
                "write",
            ),
        ]
    }

    pub fn search(
        &self,
        query: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
        count: usize,
    ) -> SuiteResult<Value> {
        let request = serde_json::json!({"query": query, "limit": count});
        authorize("slack.search", &request, &["slack.read"], effective, acl)?;
        let count = limit(count, 100)?;
        self.client.search_messages(query, count)
    }

    pub fn send(
        &self,
        channel: &str,
        text: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
        approve: Option<&ApprovalResolver<'_>>,
    ) -> SuiteResult<Value> {
        let request = serde_json::json!({"channel": channel, "text": text});
        authorize("slack.send", &request, &["slack.write"], effective, acl)?;
        require_approval("slack.send", &request, approve)?;
        self.client.send_message(channel, text)
    }
}

pub struct AtlassianAdapter<'a> {
    transport: Box<JsonTransport<'a>>,
    pub site: String,
}

impl<'a> AtlassianAdapter<'a> {
    pub fn new(
        transport: impl Fn(&str, &str, Option<&Value>, Option<&Value>) -> SuiteResult<Value>
            + Send
            + Sync
            + 'a,
        site: impl Into<String>,
    ) -> Self {
        Self {
            transport: Box::new(transport),
            site: site.into(),
        }
    }

    pub fn descriptors(&self) -> Vec<CapabilityDescriptor> {
        vec![
            descriptor(
                "tool:atlassian.search_jira",
                "Search Jira",
                "Search Jira issues with bounded results.",
                &["atlassian.read"],
                "kogwistar-agent-suite.atlassian",
                "read",
            ),
            descriptor(
                "tool:atlassian.search_confluence",
                "Search Confluence",
                "Search Confluence pages with bounded results.",
                &["atlassian.read"],
                "kogwistar-agent-suite.atlassian",
                "read",
            ),
        ]
    }

    pub fn search_jira(
        &self,
        query: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
        count: usize,
    ) -> SuiteResult<Value> {
        let request = serde_json::json!({"site": self.site, "query": query, "limit": count});
        authorize(
            "atlassian.search_jira",
            &request,
            &["atlassian.read"],
            effective,
            acl,
        )?;
        let count = limit(count, 100)?;
        (self.transport)(
            "GET",
            "/rest/api/3/search",
            Some(&serde_json::json!({"jql": query, "maxResults": count})),
            None,
        )
    }

    pub fn search_confluence(
        &self,
        query: &str,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
        count: usize,
    ) -> SuiteResult<Value> {
        let request = serde_json::json!({"site": self.site, "query": query, "limit": count});
        authorize(
            "atlassian.search_confluence",
            &request,
            &["atlassian.read"],
            effective,
            acl,
        )?;
        let count = limit(count, 100)?;
        (self.transport)(
            "GET",
            "/wiki/rest/api/content/search",
            Some(&serde_json::json!({"cql": query, "limit": count})),
            None,
        )
    }
}

pub struct LlmWikiAdapter<'a> {
    parser: Box<LlmWikiParser<'a>>,
    authorize: Box<dyn Fn(&Value) -> bool + Send + Sync + 'a>,
}

impl<'a> LlmWikiAdapter<'a> {
    pub fn new(
        parser: impl Fn(&Value) -> SuiteResult<Value> + Send + Sync + 'a,
        authorize: impl Fn(&Value) -> bool + Send + Sync + 'a,
    ) -> Self {
        Self {
            parser: Box::new(parser),
            authorize: Box::new(authorize),
        }
    }

    pub fn descriptors(&self) -> Vec<CapabilityDescriptor> {
        vec![descriptor(
            "tool:llm_wiki.ingest_skill",
            "Ingest LLM-Wiki skill",
            "Parse an authorized skill source into a validated graph artifact.",
            &["llm_wiki.ingest"],
            "kogwistar-agent-suite.llm-wiki",
            "read",
        )]
    }

    pub fn ingest(
        &self,
        source: &Value,
        effective: &[String],
        acl: Option<&AclResolver<'_>>,
    ) -> SuiteResult<Value> {
        authorize(
            "llm_wiki.ingest_skill",
            source,
            &["llm_wiki.ingest"],
            effective,
            acl,
        )?;
        if !(self.authorize)(source) {
            return Err(SuiteError::Invalid(
                "LLM-Wiki source is not authorized".into(),
            ));
        }
        (self.parser)(source)
    }

    pub fn close(&self) {}
}

pub fn adapter_descriptors(
    adapters: &[&dyn Fn() -> SuiteResult<Vec<CapabilityDescriptor>>],
) -> SuiteResult<Vec<CapabilityDescriptor>> {
    let mut descriptors = Vec::new();
    for adapter in adapters {
        descriptors.extend(adapter()?);
    }
    Ok(descriptors)
}
