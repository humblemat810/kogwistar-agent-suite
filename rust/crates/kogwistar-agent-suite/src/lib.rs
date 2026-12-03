pub mod adapters;
pub mod agent_use_cases;
pub mod authorization;
pub mod canonical;
pub mod catalog;
pub mod cli;
pub mod errors;
pub mod hooks;
pub mod mcp;
pub mod plugins;
pub mod ports;
pub mod profiles;
pub mod selection;
pub mod skills;
pub mod slack_contacts;
pub mod slack_notifications;
pub mod tools;
pub mod workbench_contacts;

pub use adapters::{AtlassianAdapter, BrowserAdapter, GitHubAdapter, LlmWikiAdapter, SlackAdapter};
pub use agent_use_cases::PatchTool;
pub use authorization::{
    allow_read_only_tool, require_acl, require_approval, require_capabilities, AclDecision,
    AclResolver, ApprovalResolver, CatalogAcl,
};
pub use catalog::{
    CapabilityCatalog, CapabilityDescriptor, CapabilityKind, CapabilitySearchResult, SemanticRanker,
};
pub use errors::{SuiteError, SuiteResult};
pub use hooks::{run_hooks, HookBundle, HookFn};
pub use mcp::{McpCapability, McpCatalog};
pub use plugins::{PluginManifest, PluginRegistry};
pub use ports::{CoreRuntimePort, RuntimePort, SuitePort};
pub use profiles::{DeveloperPack, DeveloperProfileBuilder};
pub use selection::{selected_implementation, Implementation, SuiteSeam, SuiteSelection};
pub use skills::{developer_skills, SkillDescriptor};
pub use slack_contacts::{
    ContactObservationFactory, ContactObservationFn, ContactObservationInput, ContactPointFactory,
    ContactPointFn, ContactPointInput, SlackContactDirectorySource, SlackDirectoryClient,
};
pub use slack_notifications::{
    NotificationEventFactory, NotificationEventFn, NotificationEventInput, NotificationWindow,
    SlackMessageClient, SlackNotificationSource,
};
pub use tools::{
    CommandResult, GitReadTool, LocalWorkspaceTool, ToolCall, ToolDescriptor, ToolRegistry,
};
pub use workbench_contacts::{
    register_slack_contact_source, ContactProvider, EffectiveCapabilities, WorkbenchAcl,
    WorkbenchContactHost, WorkbenchContactRegistration,
};
