//! `localwi --mcp`: JSON-RPC 2.0, one message per line.

pub mod tools;

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::settings::McpAccess;

/// Newest first; the client's version is used when it is one of these.
pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

pub fn run() -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let ctx = tools::Ctx::load();
        if let Some(reply) = handle_line(&ctx, &line) {
            if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
                break;
            }
        }
    }
    0
}

fn error(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

/// The reply to one message; None for notifications.
pub fn handle_line(ctx: &tools::Ctx, line: &str) -> Option<String> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(error(Value::Null, -32700, "Parse error")),
    };
    if !msg.is_object() {
        return Some(error(Value::Null, -32600, "Invalid Request: one JSON-RPC object per line"));
    }
    let id = msg.get("id").cloned()?;
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return Some(error(id, -32600, "Invalid Request: no method"));
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => initialize(ctx, &params),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools::list(ctx.settings.mcp_level())}),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match tools::find(name) {
                Some(tool) => call_result(tools::call(ctx, tool, &args)),
                None => return Some(error(id, -32602, &format!("Unknown tool: {name}"))),
            }
        }
        _ => return Some(error(id, -32601, &format!("Method not found: {method}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
}

fn initialize(ctx: &tools::Ctx, params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
    let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[0]);
    let access = ctx.settings.mcp_level();
    let instructions = if access == McpAccess::Off {
        "Localwi's AI tools are turned off. The person can turn them on in Localwi > Preferences > AI (MCP).".to_string()
    } else {
        format!(
            "Localwi is a local web development environment (Nginx, PHP, MySQL/MariaDB, PostgreSQL, Redis, Mailpit...). \
             Each project has a local address like myapp.test. Use list_projects to find the project of the folder you work in, \
             read_log and recent_requests to see errors, and localwi_status for the services. Access level: {}.",
            access.key()
        )
    };
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": "localwi", "title": "Localwi", "version": crate::updater::CURRENT},
        "instructions": instructions,
    })
}

/// Tool errors are results with isError, so the model sees why.
fn call_result(r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => {
            let text = serde_json::to_string_pretty(&v).unwrap_or_default();
            json!({"content": [{"type": "text", "text": text}], "structuredContent": v, "isError": false})
        }
        Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(access: McpAccess) -> tools::Ctx {
        let mut settings = crate::settings::Settings::from_ini(std::env::temp_dir().join("localwi-mcp-none"), &Default::default());
        settings.mcp_access = access;
        tools::Ctx { settings, sites: Vec::new() }
    }

    fn reply(c: &tools::Ctx, msg: Value) -> Value {
        serde_json::from_str(&handle_line(c, &msg.to_string()).unwrap()).unwrap()
    }

    #[test]
    fn the_master_switch_overrides_every_level() {
        use crate::settings::{parse_ini, Settings};
        let root = std::env::temp_dir().join("localwi-mcp-none");
        let load = |text: &str| Settings::from_ini(root.clone(), &parse_ini(text));
        let mut s = load("[preferences]\r\nMcpEnabled=0\r\nMcpAccess=projects\r\n");
        assert_eq!((s.mcp_enabled, s.mcp_access, s.mcp_level()), (false, McpAccess::Projects, McpAccess::Off));
        let c = tools::Ctx { settings: s.clone(), sites: Vec::new() };
        assert!(reply(&c, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))["result"]["tools"].as_array().unwrap().is_empty());
        for name in ["localwi_status", "start_service", "create_project"] {
            let r = reply(&c, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {"service": "redis"}}}));
            assert_eq!(r["result"]["isError"], true, "{name}");
            assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("turned off"));
        }
        assert!(reply(&c, json!({"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {}}))["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("turned off"));
        let again = load(&s.to_ini_text());
        assert_eq!((again.mcp_enabled, again.mcp_access), (false, McpAccess::Projects));
        s.mcp_enabled = true;
        assert_eq!(load(&s.to_ini_text()).mcp_level(), McpAccess::Projects);
        let old = load("[preferences]\r\nMcpAccess=off\r\n");
        assert_eq!((old.mcp_enabled, old.mcp_access), (false, McpAccess::Read));
        assert_eq!(load("").mcp_level(), McpAccess::Read, "default: on, read only");
    }

    #[test]
    fn initialize_negotiates_the_version() {
        let c = ctx(McpAccess::Read);
        let r = reply(&c, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "localwi");
        let r = reply(&c, json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {"protocolVersion": "1999-01-01"}}));
        assert_eq!(r["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn notifications_get_no_reply_and_errors_are_jsonrpc() {
        let c = ctx(McpAccess::Read);
        assert!(handle_line(&c, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        let r: Value = serde_json::from_str(&handle_line(&c, "{not json").unwrap()).unwrap();
        assert_eq!(r["error"]["code"], -32700);
        assert_eq!(reply(&c, json!({"jsonrpc": "2.0", "id": 3, "method": "nope"}))["error"]["code"], -32601);
        assert_eq!(reply(&c, json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "nope"}}))["error"]["code"], -32602);
        assert_eq!(reply(&c, json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}))["result"], json!({}));
    }

    #[test]
    fn tools_follow_the_access_level() {
        let names = |a: McpAccess| -> Vec<String> {
            let r = reply(&ctx(a), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
            r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        };
        assert!(names(McpAccess::Off).is_empty());
        let read = names(McpAccess::Read);
        assert!(read.contains(&"list_projects".to_string()) && !read.iter().any(|n| n == "restart_service"));
        let projects = names(McpAccess::Projects);
        assert!(projects.len() > read.len() && projects.contains(&"list_projects".to_string()));
        let control = names(McpAccess::Control);
        assert!(control.contains(&"restart_service".to_string()) && control.contains(&"get_connection_info".to_string()));
        assert!(!read.iter().any(|n| n == "get_connection_info"), "passwords need control");
        // Above the level: a result with isError, saying why.
        let r = reply(&ctx(McpAccess::Off), json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "list_projects", "arguments": {}}}));
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("Preferences"));
        let r = reply(&ctx(McpAccess::Read), json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "list_projects", "arguments": {}}}));
        assert_eq!(r["result"]["isError"], false);
        assert!(r["result"]["structuredContent"]["projects"].is_array());
    }
}
