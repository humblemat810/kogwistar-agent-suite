use crate::authorization::allow_read_only_tool;
use crate::profiles::{DeveloperPack, DeveloperProfileBuilder};
use crate::selection::SuiteSelection;
use crate::tools::ToolCall;
use serde_json::{json, Value};
use std::path::PathBuf;

pub fn main(args: &[String]) -> i32 {
    let Some(command) = args.first() else {
        eprintln!("usage: kogwistar-agent-suite <profile|search|read>");
        return 1;
    };
    match command.as_str() {
        "profile" => finish(run_profile(&args[1..])),
        "search" => finish(run_search(&args[1..])),
        "read" => finish(run_read(&args[1..])),
        _ => {
            eprintln!("usage: kogwistar-agent-suite <profile|search|read>");
            1
        }
    }
}

fn finish(result: Result<String, crate::errors::SuiteError>) -> i32 {
    match result {
        Ok(output) => {
            println!("{output}");
            0
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

fn workspace_from(args: &[String]) -> PathBuf {
    let mut index = 0;
    while index + 1 < args.len() {
        if args[index] == "--workspace" {
            return PathBuf::from(&args[index + 1]);
        }
        index += 1;
    }
    PathBuf::from(".")
}

fn run_profile(args: &[String]) -> Result<String, crate::errors::SuiteError> {
    let _pack = build_pack(&workspace_from(args))?;
    Ok(serde_json::to_string_pretty(&json!({
        "agent_id": "kogwistar.developer",
        "workflow_id": "agent.plan.v1",
        "workflow_mode": "plan",
        "model_profile": "default",
        "requested_tool_capabilities": ["git.read", "shell.test", "workspace.read"],
        "skill_providers": ["kogwistar-agent-suite.developer"],
        "plugin_ids": ["kogwistar-agent-suite.developer"],
        "hook_ids": [],
        "acl_required": true
    }))?)
}

fn run_search(args: &[String]) -> Result<String, crate::errors::SuiteError> {
    let mut workspace = workspace_from(args);
    let Some(query) = args.first() else {
        return Err(crate::errors::SuiteError::Invalid(
            "query is required".into(),
        ));
    };
    let mut capabilities = Vec::new();
    let mut mode = "lexical".to_string();
    let mut ranked = false;
    let mut limit = 20;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--workspace" if index + 1 < args.len() => {
                workspace = PathBuf::from(&args[index + 1]);
                index += 2;
            }
            "--capability" if index + 1 < args.len() => {
                capabilities.push(args[index + 1].clone());
                index += 2;
            }
            "--mode" if index + 1 < args.len() => {
                mode = args[index + 1].clone();
                index += 2;
            }
            "--ranked" => {
                ranked = true;
                index += 1;
            }
            "--limit" if index + 1 < args.len() => {
                limit = args[index + 1].parse().map_err(|_| {
                    crate::errors::SuiteError::Invalid("limit must be an integer".into())
                })?;
                index += 2;
            }
            other => {
                return Err(crate::errors::SuiteError::Invalid(format!(
                    "unknown search argument: {other}"
                )))
            }
        }
    }
    let pack = build_pack(&workspace)?;
    if ranked {
        let results = pack.search_ranked(query, &capabilities, None, &mode, limit)?;
        let values: Vec<Value> = results
            .iter()
            .map(|result| {
                json!({
                    "capability": result.descriptor,
                    "match": result.r#match,
                    "score": result.score,
                })
            })
            .collect();
        Ok(serde_json::to_string_pretty(&values)?)
    } else {
        let results = pack.search(query, &capabilities, None, &mode, limit)?;
        let values: Vec<Value> = results
            .iter()
            .map(|item| serde_json::to_value(item).unwrap_or(Value::Null))
            .collect();
        Ok(serde_json::to_string_pretty(&values)?)
    }
}

fn run_read(args: &[String]) -> Result<String, crate::errors::SuiteError> {
    let mut workspace = workspace_from(args);
    let Some(path) = args.first() else {
        return Err(crate::errors::SuiteError::Invalid(
            "path is required".into(),
        ));
    };
    let mut max_bytes = 65536;
    let mut index = 1;
    while index < args.len() {
        if args[index] == "--workspace" && index + 1 < args.len() {
            workspace = PathBuf::from(&args[index + 1]);
            index += 2;
        } else if args[index] == "--max-bytes" && index + 1 < args.len() {
            max_bytes = args[index + 1].parse().map_err(|_| {
                crate::errors::SuiteError::Invalid("max-bytes must be an integer".into())
            })?;
            index += 2;
        } else {
            return Err(crate::errors::SuiteError::Invalid(format!(
                "unknown read argument: {}",
                args[index]
            )));
        }
    }
    let pack = build_pack(&workspace)?;
    let call = ToolCall {
        tool_id: "workspace.read_text".into(),
        arguments: json!({
            "relative_path": path,
            "max_bytes": max_bytes,
        }),
    };
    let result = pack.tools.call(
        &call,
        &["workspace.read".to_string()],
        Some(&allow_read_only_tool),
        None,
    )?;
    Ok(result.as_str().unwrap_or_default().to_string())
}

fn build_pack(root: &PathBuf) -> Result<DeveloperPack<'static>, crate::errors::SuiteError> {
    DeveloperProfileBuilder::new()
        .workspace_root(root)
        .selection(SuiteSelection::from_env()?)
        .build()
}
