use std::io::{self, BufRead, Read, Write};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::broker::{CHECK_TOOL, CLIENT_READY, DATA_TOOL, SCHEMA_TOOL, SUBMIT_TOOL, short_text};
use crate::{CatalogKind, ClientRequest, ToolError, ToolResult};

pub(crate) const MAX_MESSAGE: usize = 2 * 1024 * 1024;
const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Default)]
struct Session {
    client: Option<String>,
    protocol: Option<&'static str>,
    ready: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Initialize {
    protocol_version: String,
    client_info: ClientInfo,
}

#[derive(Deserialize)]
struct ClientInfo {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallParams {
    name: String,
    #[serde(default = "empty_object")]
    arguments: Value,
    #[serde(rename = "_meta", default)]
    _meta: Option<Value>,
}

pub fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    mut call: impl FnMut(ClientRequest) -> ToolResult,
) -> io::Result<()> {
    let mut session = Session::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input)
            .take((MAX_MESSAGE + 1) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        if line.len() > MAX_MESSAGE {
            send(
                &mut output,
                error(Value::Null, -32600, "MCP input exceeds 2 MiB."),
            )?;
            return Ok(());
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let response = match serde_json::from_slice(&line) {
            Ok(request) => session.receive(request, &mut call),
            Err(_) => Some(error(
                Value::Null,
                -32700,
                "Expected a single newline-delimited JSON-RPC message.",
            )),
        };
        if let Some(response) = response {
            send(&mut output, response)?;
        }
    }
}

impl Session {
    fn receive(
        &mut self,
        request: Value,
        call: &mut impl FnMut(ClientRequest) -> ToolResult,
    ) -> Option<Value> {
        if request.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            && request.get("method").is_none()
            && request.get("id").is_some()
            && (request.get("result").is_some() ^ request.get("error").is_some())
        {
            return None;
        }
        let method = match request.get("method").and_then(Value::as_str) {
            Some(method) if request.get("jsonrpc").and_then(Value::as_str) == Some("2.0") => method,
            _ => return Some(error(Value::Null, -32600, "Invalid JSON-RPC 2.0 request.")),
        };
        let Some(id) = request.get("id") else {
            if method == "notifications/initialized"
                && !self.ready
                && let Some(client) = &self.client
            {
                self.ready = true;
                let _ = call(ClientRequest::new(client, CLIENT_READY, empty_object()));
            }
            return None;
        };
        let id = match id {
            Value::String(_) => id.clone(),
            Value::Number(number) if number.is_i64() || number.is_u64() => id.clone(),
            _ => {
                return Some(error(
                    Value::Null,
                    -32600,
                    "Request IDs must be strings or integers.",
                ));
            }
        };
        let params = request.get("params").cloned().unwrap_or_else(empty_object);
        Some(match method {
            "initialize" if self.client.is_none() => self.initialize(id, params),
            "ping" => result(id, empty_object()),
            _ if !self.ready => error(
                id,
                -32002,
                "Initialize the MCP session before requesting Auler tools.",
            ),
            "tools/list" if params.is_object() && params.get("cursor").is_none() => {
                result(id, json!({"tools": tools()}))
            }
            "tools/list" => error(id, -32602, "Auler provides a single page of tools."),
            "tools/call" => self.tool_call(id, params, call),
            _ => error(id, -32601, "This MCP method is not supported by Auler."),
        })
    }

    fn initialize(&mut self, id: Value, params: Value) -> Value {
        let Ok(params) = serde_json::from_value::<Initialize>(params) else {
            return error(id, -32602, "Provide protocolVersion and clientInfo.name.");
        };
        if !short_text(&params.client_info.name, 96) {
            return error(
                id,
                -32602,
                "Use a printable client name up to 96 characters.",
            );
        }
        let protocol = PROTOCOLS
            .iter()
            .copied()
            .find(|p| *p == params.protocol_version)
            .unwrap_or(PROTOCOLS[0]);
        self.protocol = Some(protocol);
        self.client = Some(params.client_info.name);
        result(
            id,
            json!({
                "protocolVersion": protocol, "capabilities": { "tools": {} },
                "serverInfo": { "name": "auler", "title": "Auler", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Open the desktop app and enable MCP for one term. Read auler_get_input_schema for the active scope and reference revision. Validate if permitted before submitting. Review drafts require a person's approval in Auler."
            }),
        )
    }

    fn tool_call(
        &self,
        id: Value,
        params: Value,
        call: &mut impl FnMut(ClientRequest) -> ToolResult,
    ) -> Value {
        let Ok(params) = serde_json::from_value::<CallParams>(params) else {
            return error(id, -32602, "Provide the tool name and its arguments.");
        };
        if ![SCHEMA_TOOL, DATA_TOOL, CHECK_TOOL, SUBMIT_TOOL].contains(&params.name.as_str()) {
            return error(
                id,
                -32602,
                "Unknown Auler tool. Use tools/list for the supported operations.",
            );
        }
        let Some(client) = self.client.clone() else {
            return error(id, -32002, "Initialize the MCP session first.");
        };
        let outcome = if params.arguments.is_object() {
            let mut request = ClientRequest::new(client, params.name, params.arguments);
            request.request_id = Some(id.as_str().map_or_else(|| id.to_string(), str::to_owned));
            call(request)
        } else {
            Err(ToolError::new(
                "invalid_arguments",
                "Tool arguments must be an object.",
            ))
        };
        let (value, failed) = match outcome {
            Ok(value) => (value, false),
            Err(problem) => (
                serde_json::to_value(problem).expect("serializable MCP error"),
                true,
            ),
        };
        let mut response =
            json!({"content": [{"type": "text", "text": value.to_string()}], "isError": failed});
        if matches!(self.protocol, Some("2025-11-25" | "2025-06-18")) {
            response["structuredContent"] = value;
        }
        result(id, response)
    }
}

fn tools() -> [Value; 4] {
    let term = json!({
        "type": "object", "required": ["year", "season"], "additionalProperties": false,
        "properties": { "year": {"type":"integer", "minimum":1900, "maximum":9999}, "season":{"enum":["1", "summer", "2", "winter"]} }
    });
    let document = json!({"type":"object", "required":["schema","term"], "description":"An auler.input.v1 document. Read auler_get_input_schema for all fields and exact code handling."});
    [
        tool(
            SCHEMA_TOOL,
            "Get the versioned input format, code rules and field descriptions.",
            empty_object(),
            &[],
            true,
        ),
        tool(
            DATA_TOOL,
            "Read allowed reference data for the selected term. Rooms and equipment are shared workspace catalogs.",
            json!({"term": term, "types": {"type":"array", "minItems":1, "uniqueItems":true, "items": {"enum": CatalogKind::ALL}}}),
            &["term", "types"],
            true,
        ),
        tool(
            CHECK_TOOL,
            "Validate converted values against the selected term and get the current reference revision.",
            json!({"document": document}),
            &["document"],
            true,
        ),
        tool(
            SUBMIT_TOOL,
            "Create a draft in Auler's review inbox. Reuse the request ID only to retry the same submission.",
            json!({
                "document": document, "request_id": {"type":"string", "minLength":1, "maxLength":128},
                "reference_revision": {"type":"integer", "minimum":0}, "summary": {"type":"string", "minLength":1, "maxLength":240}
            }),
            &["document", "request_id", "reference_revision", "summary"],
            false,
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({"name":name, "description":description, "inputSchema": {
        "type":"object", "properties":properties, "required":required, "additionalProperties":false
    }, "annotations": {"readOnlyHint":read_only, "destructiveHint":false, "idempotentHint":true, "openWorldHint":false}})
}

fn empty_object() -> Value {
    json!({})
}

fn result(id: Value, body: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "result":body})
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code, "message":message}})
}

fn send(output: &mut impl Write, response: Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, &response)?;
    output.write_all(b"\n")?;
    output.flush()
}
