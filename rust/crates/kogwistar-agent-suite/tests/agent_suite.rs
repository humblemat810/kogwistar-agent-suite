use kogwistar_agent_suite::*;
use serde_json::json;

fn descriptor(
    id: &str,
    summary: &str,
    capabilities: &[&str],
    semantic_ready: bool,
) -> CapabilityDescriptor {
    CapabilityDescriptor {
        capability_id: id.into(),
        name: id.into(),
        kind: CapabilityKind::Tool,
        summary: summary.into(),
        required_capabilities: capabilities.iter().map(|item| item.to_string()).collect(),
        tags: vec![],
        provider_id: "test".into(),
        semantic_ready,
        metadata: Default::default(),
    }
}

#[test]
fn catalog_filters_acl_before_ranking() {
    let mut catalog = CapabilityCatalog::new();
    catalog
        .add(descriptor(
            "tool:allowed",
            "allowed",
            &["workspace.read"],
            false,
        ))
        .unwrap();
    catalog
        .add(descriptor("tool:hidden", "hidden", &["admin"], false))
        .unwrap();
    let visible = catalog
        .search("tool", &["workspace.read".to_string()], None, "lexical", 10)
        .unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].capability_id, "tool:allowed");
}

#[test]
fn selection_is_explicit_and_per_seam() {
    let selection = SuiteSelection {
        mode: Implementation::Rust,
        seams: [(SuiteSeam::Tools, Implementation::Python)]
            .into_iter()
            .collect(),
    };
    assert_eq!(selection.selected(SuiteSeam::Catalog), Implementation::Rust);
    assert_eq!(selection.selected(SuiteSeam::Tools), Implementation::Python);
}

#[test]
fn workspace_rejects_escape() {
    let workspace = LocalWorkspaceTool::new(".");
    assert!(workspace.read_text("../Cargo.toml", 1024).is_err());
}

#[test]
fn tool_call_requires_acl_before_implementation() {
    let mut registry: ToolRegistry = ToolRegistry::default();
    registry
        .register(
            ToolDescriptor {
                tool_id: "workspace.read_text".into(),
                name: "Read workspace text".into(),
                summary: "Read text".into(),
                required_capabilities: vec!["workspace.read".into()],
                side_effect: Some("read".into()),
            },
            |_arguments| Ok(json!({"ok": true})),
        )
        .unwrap();
    let call = ToolCall {
        tool_id: "workspace.read_text".into(),
        arguments: json!({}),
    };
    let error = registry
        .call(&call, &["workspace.read".to_string()], None, None)
        .unwrap_err();
    assert!(error.to_string().contains("explicit ACL resolver required"));
}

#[test]
fn tool_call_with_acl_invokes_implementation() {
    let mut registry: ToolRegistry = ToolRegistry::default();
    registry
        .register(
            ToolDescriptor {
                tool_id: "workspace.read_text".into(),
                name: "Read workspace text".into(),
                summary: "Read text".into(),
                required_capabilities: vec!["workspace.read".into()],
                side_effect: Some("read".into()),
            },
            |_arguments| Ok(json!({"ok": true})),
        )
        .unwrap();
    let call = ToolCall {
        tool_id: "workspace.read_text".into(),
        arguments: json!({}),
    };
    let result = registry
        .call(
            &call,
            &["workspace.read".to_string()],
            Some(&|_action, _request| true),
            None,
        )
        .unwrap();
    assert_eq!(result, json!({"ok": true}));
}

#[test]
fn github_adapter_requires_acl_before_transport() {
    let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = called.clone();
    let adapter = kogwistar_agent_suite::adapters::GitHubAdapter::new(
        move |_method, _path, _params, _json| {
            observed.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({"items": []}))
        },
        Some("owner/repo".into()),
    );
    let error = adapter
        .search_issues("rust", &["github.read".to_string()], None, 10)
        .unwrap_err();
    assert!(error.to_string().contains("explicit ACL resolver required"));
    assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn core_runtime_port_reports_rust_implementation() {
    let port = kogwistar_agent_suite::CoreRuntimePort;
    assert_eq!(port.implementation(), Implementation::Rust);
}

#[test]
fn core_runtime_port_validates_core_contract() {
    let error = kogwistar_agent_suite::CoreRuntimePort
        .run(&json!({}))
        .unwrap_err();
    assert!(error.to_string().contains("missing field"));
}

#[test]
fn catalog_duplicate_does_not_mutate_and_reports_id() {
    let mut catalog = CapabilityCatalog::new();
    let first = descriptor("tool:first", "first", &["workspace.read"], false);
    catalog.add(first).unwrap();
    let duplicate = descriptor("tool:first", "first", &["workspace.read"], false);
    let error = catalog.add(duplicate).unwrap_err();
    assert_eq!(error.to_string(), "duplicate capability: tool:first");
    assert_eq!(catalog.len(), 1);
}

#[test]
fn catalog_semantic_without_ranker_falls_back_to_bm25() {
    let mut catalog = CapabilityCatalog::new();
    catalog
        .add(descriptor(
            "skill:workflow",
            "workflow planning",
            &["workspace.read"],
            false,
        ))
        .unwrap();
    let result = catalog
        .search_ranked(
            "workflow planning",
            &["workspace.read".to_string()],
            None,
            "semantic",
            10,
        )
        .unwrap();
    assert_eq!(result[0].r#match, "bm25");
}

#[test]
fn catalog_exact_and_prefix_match_names() {
    let mut catalog = CapabilityCatalog::new();
    catalog
        .add(descriptor(
            "tool:exact",
            "exact",
            &["workspace.read"],
            false,
        ))
        .unwrap();
    catalog
        .add(descriptor(
            "tool:prefix",
            "prefix",
            &["workspace.read"],
            false,
        ))
        .unwrap();
    let exact = catalog
        .search(
            "exact",
            &["workspace.read".to_string()],
            None,
            "lexical",
            10,
        )
        .unwrap();
    assert_eq!(exact.len(), 1);
    let prefix = catalog
        .search("pre", &["workspace.read".to_string()], None, "lexical", 10)
        .unwrap();
    assert_eq!(prefix.len(), 1);
}

#[test]
fn plugin_rejects_duplicate_without_mutation() {
    let mut registry: PluginRegistry = PluginRegistry::default();
    registry
        .register(
            PluginManifest::new("example", "1", ["read"]).unwrap(),
            None::<fn() -> SuiteResult<()>>,
        )
        .unwrap();
    let error = registry
        .register(
            PluginManifest::new("example", "1", ["read"]).unwrap(),
            None::<fn() -> SuiteResult<()>>,
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "duplicate plugin: example");
    assert_eq!(registry.len(), 1);
}

#[test]
fn plugin_rejects_duplicate_capabilities() {
    let manifest = PluginManifest::new("example", "1", ["read", "read"]).unwrap();
    let mut registry: PluginRegistry = PluginRegistry::default();
    let error = registry
        .register(manifest, None::<fn() -> SuiteResult<()>>)
        .unwrap_err();
    assert_eq!(error.to_string(), "plugin capabilities must be unique");
}

#[test]
fn workspace_search_supports_relative_path_glob_and_casefold() {
    let root = std::env::temp_dir().join("agent-suite-workspace-glob");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::write(root.join("nested/Example.txt"), "Find Me\\n").unwrap();
    let tool = LocalWorkspaceTool::new(&root);
    let results = tool
        .search_text("find", "nested", "*.txt", 10, 4_194_304)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["path"], "nested/Example.txt");
}

#[test]
fn cli_profile_prints_stable_shape() {
    let code = kogwistar_agent_suite::cli::main(&["profile".to_string()]);
    assert_eq!(code, 0);
}

#[test]
fn github_search_filters_mapping_items() {
    let adapter = GitHubAdapter::new(
        |_method, _path, _params, _json| {
            Ok(json!({"items": [{"number": 1}, {"other": true}, "ignored"]}))
        },
        Some("owner/repo".into()),
    );
    let result = adapter
        .search_issues(
            "rust",
            &["github.read".to_string()],
            Some(&|_action, _request| true),
            10,
        )
        .unwrap();
    assert_eq!(result.as_array().unwrap().len(), 2);
}

#[derive(Clone)]
struct DirectoryClient {
    pages: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl DirectoryClient {
    fn new(pages: Vec<serde_json::Value>) -> Self {
        Self {
            pages: std::sync::Arc::new(std::sync::Mutex::new(pages)),
            calls: Default::default(),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl SlackDirectoryClient for DirectoryClient {
    fn users_list(&self, arguments: &serde_json::Value) -> SuiteResult<serde_json::Value> {
        self.calls.lock().unwrap().push(arguments.clone());
        if self.pages.lock().unwrap().is_empty() {
            Err(SuiteError::Invalid("unexpected users.list call".into()))
        } else {
            Ok(self.pages.lock().unwrap().remove(0))
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct DirectoryObservation {
    entity_id: String,
    stream_id: String,
    display_names: Vec<String>,
    contact_points: Vec<serde_json::Value>,
}

fn directory_source(
    client: DirectoryClient,
    page_size: usize,
    max_users: usize,
) -> SlackContactDirectorySource<DirectoryObservation> {
    SlackContactDirectorySource::new(
        client,
        vec![("workspace-a".into(), "T123".into())],
        ContactPointFn(|input| {
            Ok(json!({
                "channel": input.channel,
                "provider": input.provider,
                "value": input.value,
                "verification": input.verification,
            }))
        }),
        ContactObservationFn(|input| {
            Ok(DirectoryObservation {
                entity_id: input.entity_id.into(),
                stream_id: input.stream_id.into(),
                display_names: input.display_names,
                contact_points: input.contact_points,
            })
        }),
        page_size,
        100,
        max_users,
        Some(std::sync::Arc::new(|| 123_456)),
    )
    .unwrap()
}

fn directory_page(members: Vec<serde_json::Value>, cursor: &str) -> serde_json::Value {
    json!({
        "ok": true,
        "members": members,
        "response_metadata": {"next_cursor": cursor},
    })
}

#[test]
fn directory_reads_bounded_cursor_pages_as_unverified_claims() {
    let client = DirectoryClient::new(vec![
        directory_page(
            vec![
                json!({"id": "U002", "deleted": false, "is_bot": true}),
                json!({
                    "id": "U001",
                    "team_id": "T123",
                    "name": "morgan",
                    "real_name": "Morgan Lee",
                    "deleted": false,
                    "is_bot": false,
                    "profile": {
                        "display_name": "Morgan",
                        "email": "Morgan@Example.test",
                        "phone": "+1 (415) 555-0100"
                    }
                }),
            ],
            "cursor-1",
        ),
        directory_page(vec![json!({"id": "U003", "deleted": true})], ""),
    ]);
    let acl_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let stream_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let acl = {
        let calls = acl_calls.clone();
        move |_action: &str, _request: &serde_json::Value| {
            calls.lock().unwrap().push("acl".into());
            true
        }
    };
    let stream = {
        let calls = stream_calls.clone();
        move |_workspace: &str, _stream: &str| {
            calls.lock().unwrap().push("stream".into());
            true
        }
    };
    let source = directory_source(client.clone(), 2, 10);
    let result = source
        .list_observations(
            "workspace-a",
            &json!({
                "workspace_id": "workspace-a",
                "source_stream_ids": ["slack:T123:directory"]
            }),
            &["slack.read".to_string()],
            Some(&acl),
            &stream,
        )
        .unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].entity_id, "slack-user:T123:U001");
    assert_eq!(result[0].stream_id, "slack:T123:directory");
    assert_eq!(
        result[0].display_names,
        vec!["Morgan Lee", "Morgan", "morgan"]
    );
    let points = result[0]
        .contact_points
        .iter()
        .map(|point| {
            (
                point["channel"].as_str().unwrap(),
                point["value"].as_str().unwrap(),
                point["verification"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        points,
        vec![
            ("im", "U001", "claimed"),
            ("email", "Morgan@Example.test", "claimed"),
            ("phone", "+14155550100", "claimed"),
        ]
    );
    let calls = client.calls.lock().unwrap().clone();
    assert_eq!(calls[0].get("cursor"), None);
    assert_eq!(
        calls[1].get("cursor").and_then(serde_json::Value::as_str),
        Some("cursor-1")
    );
    assert_eq!(acl_calls.lock().unwrap().len(), 4);
    assert_eq!(stream_calls.lock().unwrap().len(), 4);
}

#[test]
fn directory_requires_acl_and_authorizes_rechecks() {
    let client = DirectoryClient::new(vec![directory_page(vec![json!({"id": "U001"})], "")]);
    let source = directory_source(client.clone(), 200, 10);
    let payload = json!({
        "workspace_id": "workspace-a",
        "source_stream_ids": ["slack:T123:directory"]
    });
    let error = source
        .list_observations(
            "workspace-a",
            &payload,
            &["slack.read".to_string()],
            None,
            &|_, _| true,
        )
        .unwrap_err();
    assert!(error.to_string().contains("explicit ACL resolver required"));
    assert_eq!(client.call_count(), 0);
    let error = source
        .list_observations("workspace-a", &payload, &[], Some(&|_, _| true), &|_, _| {
            true
        })
        .unwrap_err();
    assert!(error.to_string().contains("capabilities denied"));
    assert_eq!(client.call_count(), 0);
    let error = source
        .list_observations(
            "workspace-a",
            &payload,
            &["slack.read".to_string()],
            Some(&|_, _| true),
            &|_, _| false,
        )
        .unwrap_err();
    assert!(error.to_string().contains("not authorized"));
    assert_eq!(client.call_count(), 0);
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let revoked = {
        let calls = calls.clone();
        move |_: &str, _: &str| calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
    };
    let error = source
        .list_observations(
            "workspace-a",
            &payload,
            &["slack.read".to_string()],
            Some(&|_, _| true),
            &revoked,
        )
        .unwrap_err();
    assert!(error.to_string().contains("authorization was revoked"));
    assert_eq!(client.call_count(), 1);
}

#[test]
fn directory_rejects_repeated_cursor_and_oversized_snapshot() {
    let client = DirectoryClient::new(vec![
        directory_page(vec![json!({"id": "U002"})], "same"),
        directory_page(vec![json!({"id": "U001"})], "same"),
    ]);
    let source = directory_source(client.clone(), 1, 10);
    let error = source
        .list_observations(
            "workspace-a",
            &json!({"workspace_id": "workspace-a", "source_stream_ids": ["slack:T123:directory"]}),
            &["slack.read".to_string()],
            Some(&|_, _| true),
            &|_, _| true,
        )
        .unwrap_err();
    assert!(error.to_string().contains("cursor repeated"));
    assert_eq!(client.call_count(), 2);

    let client = DirectoryClient::new(vec![directory_page(
        vec![
            json!({"id": "U001"}),
            json!({"id": "U002"}),
            json!({"id": "U003"}),
        ],
        "",
    )]);
    let source = directory_source(client, 3, 2);
    let error = source
        .list_observations(
            "workspace-a",
            &json!({"workspace_id": "workspace-a", "source_stream_ids": ["slack:T123:directory"]}),
            &["slack.read".to_string()],
            Some(&|_, _| true),
            &|_, _| true,
        )
        .unwrap_err();
    assert!(error.to_string().contains("exceeds max_users"));
}

#[derive(Clone)]
struct NotificationClient {
    responses: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl NotificationClient {
    fn new(responses: Vec<serde_json::Value>) -> Self {
        Self {
            responses: std::sync::Arc::new(std::sync::Mutex::new(responses)),
            calls: Default::default(),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl SlackMessageClient for NotificationClient {
    fn conversations_history(
        &self,
        arguments: &serde_json::Value,
    ) -> SuiteResult<serde_json::Value> {
        self.calls.lock().unwrap().push(arguments.clone());
        if self.responses.lock().unwrap().is_empty() {
            Err(SuiteError::Invalid("unexpected history call".into()))
        } else {
            Ok(self.responses.lock().unwrap().remove(0))
        }
    }
}

fn notification_source(client: NotificationClient) -> SlackNotificationSource<serde_json::Value> {
    SlackNotificationSource::new(
        client,
        vec![(
            "workspace-a".into(),
            vec!["C123".to_string(), "C456".to_string()],
        )],
        NotificationEventFn(|input| {
            Ok(json!({
                "event_id": input.event_id,
                "workspace_id": input.workspace_id,
                "source_id": input.source_id,
                "source_revision_id": input.source_revision_id,
                "occurred_at_epoch_ms": input.occurred_at_epoch_ms,
                "title": input.title,
                "severity": input.severity,
                "dedupe_key": input.dedupe_key,
                "action_required": input.action_required,
                "duplicate_key": input.duplicate_key,
            }))
        }),
        |_, _| true,
        vec!["slack.read".to_string()],
        1_000,
        10_000,
    )
    .unwrap()
}

fn window(start_seconds: i64, end_seconds: i64) -> NotificationWindow {
    NotificationWindow {
        start_epoch_seconds: start_seconds as f64,
        end_epoch_seconds: end_seconds as f64,
    }
}

#[test]
fn notifications_map_history_with_bounded_cursors() {
    let client = NotificationClient::new(vec![
        json!({
            "ok": true,
            "messages": [
                {"ts": "1700000000.000001", "text": "deploy completed", "thread_ts": "1700000000.0"}
            ]
        }),
        json!({"ok": true, "messages": []}),
    ]);
    let source = notification_source(client.clone());
    let sources = source.list_sources("workspace-a", "recipient-a").unwrap();
    let events = source
        .read_window(
            "workspace-a",
            "recipient-a",
            &sources,
            window(1_699_999_999, 1_700_000_001),
            10,
        )
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["source_id"], "slack:workspace-a:C123:messages");
    assert_eq!(events[0]["dedupe_key"], "slack:C123:1700000000.0");
    let calls = client.calls.lock().unwrap().clone();
    assert_eq!(calls[0]["oldest"], "1699999999.0");
    assert_eq!(calls[0]["latest"], "1700000001.0");
}

#[test]
fn notifications_recheck_acl_and_stop_when_event_limit_is_reached() {
    let client = NotificationClient::new(vec![json!({"ok": true, "messages": []})]);
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let acl_calls = calls.clone();
    let acl = move |action: &str, _request: &serde_json::Value| {
        assert_eq!(action, "slack.notifications.read");
        acl_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
    };
    let source = SlackNotificationSource::new(
        client.clone(),
        vec![("workspace-a".into(), vec!["C123".into(), "C456".into()])],
        NotificationEventFn(|input| Ok(json!({"title": input.title}))),
        acl,
        vec!["slack.read".to_string()],
        1_000,
        10_000,
    )
    .unwrap();
    let error = source
        .read_window(
            "workspace-a",
            "recipient-a",
            &[
                "slack:workspace-a:C123:messages".to_string(),
                "slack:workspace-a:C456:messages".to_string(),
            ],
            window(0, 1),
            10,
        )
        .unwrap_err();
    assert!(error.to_string().contains("ACL denied"));
    assert_eq!(client.call_count(), 1);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

    let client = NotificationClient::new(vec![json!({
        "ok": true,
        "messages": [{"ts": "1.0", "text": "one"}]
    })]);
    let source = SlackNotificationSource::new(
        client,
        vec![("workspace-a".into(), vec!["C123".into()])],
        NotificationEventFn(|input| Ok(json!({"title": input.title}))),
        |_, _| true,
        vec!["slack.read".to_string()],
        1_000,
        10_000,
    )
    .unwrap();
    let events = source
        .read_window(
            "workspace-a",
            "recipient-a",
            &["slack:workspace-a:C123:messages".to_string()],
            window(0, 2),
            1,
        )
        .unwrap();
    assert_eq!(events.len(), 1);
}

#[test]
fn notifications_follow_cursor_and_reject_event_bound_overflow() {
    let client = NotificationClient::new(vec![
        json!({
            "ok": true,
            "has_more": true,
            "response_metadata": {"next_cursor": "next"},
            "messages": [{"ts": "1.0", "text": "one"}]
        }),
        json!({"ok": true, "messages": [{"ts": "1.1", "text": "two"}]}),
    ]);
    let source = SlackNotificationSource::new(
        client,
        vec![("workspace-a".into(), vec!["C123".into()])],
        NotificationEventFn(|input| Ok(json!({"title": input.title}))),
        |_, _| true,
        vec!["slack.read".to_string()],
        1_000,
        10_000,
    )
    .unwrap();
    let events = source
        .read_window(
            "workspace-a",
            "recipient-a",
            &["slack:workspace-a:C123:messages".to_string()],
            window(0, 2),
            2,
        )
        .unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["one", "two"]
    );
}

#[test]
fn slack_notification_descriptors_are_capability_filtered() {
    let source = notification_source(NotificationClient::new(Vec::new()));
    let mut catalog = CapabilityCatalog::new();
    for descriptor in source.descriptors().unwrap() {
        catalog.add(descriptor).unwrap();
    }
    let result = catalog
        .search(
            "Slack notification events",
            &["slack.read".to_string()],
            None,
            "lexical",
            10,
        )
        .unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].capability_id, "source:slack.notifications");
}

struct WorkbenchHost<ObservationT> {
    registrations: Vec<String>,
    authorizations: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    last_registration: Option<WorkbenchContactRegistration<ObservationT>>,
}

impl<ObservationT> WorkbenchContactHost<ObservationT> for WorkbenchHost<ObservationT> {
    fn register_contact_observation_source(
        &mut self,
        source_id: &str,
        registration: WorkbenchContactRegistration<ObservationT>,
    ) -> SuiteResult<()> {
        self.registrations.push(source_id.into());
        self.last_registration = Some(registration);
        Ok(())
    }

    fn resource_authorizer(&self) -> Box<dyn Fn(&str, &str, &str, &str) -> bool + Send + Sync> {
        let calls = self.authorizations.clone();
        Box::new(move |workspace_id, kind, resource, action| {
            calls.lock().unwrap().push(
                [workspace_id, kind, resource, action]
                    .map(str::to_string)
                    .join(":"),
            );
            (workspace_id, kind, resource, action)
                == (
                    "workspace-a",
                    "slack_contact_directory",
                    "slack:T123:directory",
                    "read",
                )
        })
    }
}

#[test]
fn workbench_registers_acl_filtered_slack_contact_provider() {
    let page = directory_page(
        vec![json!({
            "id": "U009", "team_id": "T123", "deleted": false, "is_bot": false,
            "profile": {"real_name": "Taylor Example", "email": "taylor@example.test"}
        })],
        "",
    );
    let client = DirectoryClient::new(vec![page.clone(), page]);
    let source = std::sync::Arc::new(directory_source(client, 200, 10));
    let mut host = WorkbenchHost::<DirectoryObservation> {
        registrations: Vec::new(),
        authorizations: Default::default(),
        last_registration: None,
    };
    register_slack_contact_source(
        &mut host,
        source,
        std::sync::Arc::new(|_workspace_id| ["slack.read".to_string()].into_iter().collect()),
        Some(std::sync::Arc::new(|_action, _request| true)),
        "slack",
    )
    .unwrap();
    assert_eq!(host.registrations, vec!["slack"]);
    let registration = host.last_registration.unwrap();
    assert!(registration.owns_stream("workspace-a", "slack:T123:directory"));
    assert!(registration.authorize_stream("workspace-a", "slack:T123:directory"));
    let scan = registration
        .provide_for_scan(
            "workspace-a",
            &json!({
                "workspace_id": "workspace-a",
                "source_stream_ids": ["other"],
                "observation_limit": 10
            }),
            &registration.authorize_stream,
        )
        .unwrap();
    assert_eq!(scan.len(), 1);
    let observations = registration
        .provide("workspace-a", 10, &registration.authorize_stream)
        .unwrap();
    assert_eq!(observations.len(), 1);
}

#[test]
fn patch_tool_rejects_escape_and_applies_exact_replacement() {
    let root = std::env::temp_dir().join("agent-suite-patch-tool");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("file.txt"), "old").unwrap();
    let tool = PatchTool::new(&root).unwrap();
    assert!(tool.apply_patch("../Cargo.toml", "old", "new").is_err());
    assert!(tool.apply_patch("missing.txt", "old", "new").is_err());
    assert!(tool.apply_patch("file.txt", "not-found", "new").is_err());
    let result = tool.apply_patch("file.txt", "old", "new").unwrap();
    assert_eq!(result["path"], "file.txt");
    assert_eq!(
        std::fs::read_to_string(root.join("file.txt")).unwrap(),
        "new"
    );
}

#[test]
fn slack_contracts_match_cross_language_golden_fixture() {
    let fixture: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/golden/rust-parity.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let client = DirectoryClient::new(vec![directory_page(
        vec![json!({
            "id": "U001",
            "team_id": "T123",
            "name": "morgan",
            "real_name": "Morgan Lee",
            "deleted": false,
            "is_bot": false,
            "profile": {
                "display_name": "Morgan",
                "email": "Morgan@Example.test",
                "phone": "+1 (415) 555-0100"
            }
        })],
        "",
    )]);
    let source = SlackContactDirectorySource::new(
        client,
        vec![("workspace-a".into(), "T123".into())],
        ContactPointFn(|input| {
            Ok(json!({
                "channel": input.channel,
                "provider": input.provider,
                "value": input.value,
                "verification": input.verification,
            }))
        }),
        ContactObservationFn(|input| {
            Ok(json!({
                "entity_id": input.entity_id,
                "stream_id": input.stream_id,
                "source_document_ids": input.source_document_ids,
                "evidence_revision_ids": input.evidence_revision_ids,
                "observed_at_ms": input.observed_at_ms,
                "display_names": input.display_names,
                "contact_points": input.contact_points,
            }))
        }),
        200,
        100,
        10,
        Some(std::sync::Arc::new(|| 123_456)),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(source.descriptors().unwrap().remove(0)).unwrap(),
        fixture["slack_contact_directory"]["descriptor"]
    );
    let observation = source
        .list_observations(
            "workspace-a",
            &json!({"workspace_id": "workspace-a", "source_stream_ids": ["slack:T123:directory"]}),
            &["slack.read".to_string()],
            Some(&|_, _| true),
            &|_, _| true,
        )
        .unwrap()
        .remove(0);
    let expected_observation = json!({
        "entity_id": observation["entity_id"],
        "stream_id": observation["stream_id"],
        "source_document_ids": observation["source_document_ids"],
        "evidence_revision_ids": observation["evidence_revision_ids"],
        "observed_at_ms": observation["observed_at_ms"],
        "display_names": observation["display_names"],
        "contact_point_fingerprints": observation["contact_points"].as_array().unwrap().iter().map(|point| json!({"channel": point["channel"], "value": point["value"]})).collect::<Vec<_>>(),
    });
    assert_eq!(
        expected_observation,
        fixture["slack_contact_directory"]["observation"]
    );

    let client = NotificationClient::new(vec![json!({
        "ok": true,
        "messages": [{
            "ts": "1700000000.000001",
            "text": "deploy completed",
            "thread_ts": "1700000000.0"
        }]
    })]);
    let source = SlackNotificationSource::new(
        client,
        vec![("workspace-a".into(), vec!["C123".into()])],
        NotificationEventFn(|input| {
            Ok(json!({
                "event_id": input.event_id,
                "workspace_id": input.workspace_id,
                "source_id": input.source_id,
                "source_revision_id": input.source_revision_id,
                "occurred_at_epoch_ms": input.occurred_at_epoch_ms,
                "title": input.title,
                "severity": input.severity,
                "dedupe_key": input.dedupe_key,
                "action_required": input.action_required,
                "duplicate_key": input.duplicate_key,
            }))
        }),
        |_, _| true,
        vec!["slack.read".to_string()],
        1_000,
        10_000,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(source.descriptors().unwrap().remove(0)).unwrap(),
        fixture["slack_notifications"]["descriptor"]
    );
    let event = source
        .read_window(
            "workspace-a",
            "recipient-a",
            &["slack:workspace-a:C123:messages".to_string()],
            window(1_699_999_999, 1_700_000_001),
            10,
        )
        .unwrap()
        .remove(0);
    assert_eq!(event, fixture["slack_notifications"]["event"]);
}
