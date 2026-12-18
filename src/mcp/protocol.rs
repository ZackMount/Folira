use super::{
    Permissions, VERSION, reference,
    schema::{self, Args, Definition, Tool},
};
use serde_json::{Value, json};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
const MAX_RESULT: usize = 512 * 1024;

fn info() -> Value {
    json!({"name":"folira","title":"Folira","version":VERSION})
}
fn capabilities() -> Value {
    json!({"tools":{},"prompts":{},"resources":{}})
}
fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
pub(super) fn parse_error() -> Value {
    error(
        &Value::Null,
        -32700,
        "Invalid JSON or request larger than 64 KiB.",
    )
}

pub(super) struct Request {
    pub id: Value,
    modern: bool,
    resource: bool,
    cacheable: bool,
    pub progress: Option<Value>,
}

impl Request {
    fn complete(&self, mut result: Value) -> Value {
        if self.modern {
            result["resultType"] = "complete".into();
            result["_meta"][META_SERVER] = info();
            // MCP 2026-07-28 requires both hints. Grants and index readiness can change at any time.
            if self.cacheable {
                result["ttlMs"] = 0.into();
                result["cacheScope"] = "private".into();
            }
        }
        json!({"jsonrpc":"2.0","id":self.id,"result":result})
    }
    pub fn fail(&self, message: &str) -> Value {
        if self.resource {
            error(&self.id, -32603, message)
        } else {
            self.complete(json!({"isError":true,"content":[{"type":"text","text":message}]}))
        }
    }
    pub fn success(&self, result: &Value) -> Value {
        let text = result.to_string();
        if text.len() > MAX_RESULT {
            return self.fail("Result too large. Reduce limit or narrow the request.");
        }
        if self.resource {
            return self.complete(reference::status(result));
        }
        self.complete(json!({"isError":false,"content":[{"type":"text","text":text}],"structuredContent":result}))
    }
}

pub(super) struct Call {
    pub request: Request,
    pub tool: Tool,
    pub args: Args,
}
pub(super) enum Incoming {
    Reply(Value),
    Cancel(Value),
    Run(Call),
    Ignore,
}

#[derive(PartialEq, Eq)]
enum Phase {
    Start,
    Initializing,
    Ready,
}

pub(super) struct Protocol {
    legacy: Phase,
    tools: Vec<Definition>,
    access: Permissions,
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_u64() || id.is_i64()
}

impl Protocol {
    pub fn new(access: Permissions) -> Self {
        Self {
            legacy: Phase::Start,
            tools: schema::definitions(&access),
            access,
        }
    }
    pub fn receive(&mut self, packet: &Value) -> Incoming {
        if packet["jsonrpc"] != "2.0" || !packet["method"].is_string() {
            return Incoming::Reply(error(&Value::Null, -32600, "Invalid request."));
        }
        let method = packet["method"].as_str().expect("method");
        let params = &packet["params"];
        let Some(id) = packet.get("id") else {
            return self.notification(method, params);
        };
        if !valid_id(id) {
            return Incoming::Reply(error(
                &Value::Null,
                -32600,
                "Expected a string or integer request ID.",
            ));
        }
        if packet.get("params").is_some_and(|p| !p.is_object()) {
            return Incoming::Reply(error(id, -32602, "Expected an object in params."));
        }
        let meta = &params["_meta"];
        let version = meta.get(META_VERSION);
        let modern =
            version.is_some() || method == "server/discover" || meta.get(META_CLIENT).is_some();
        if modern {
            let Some(version) = version.and_then(Value::as_str) else {
                return Incoming::Reply(error(id, -32602, "Missing MCP protocol version."));
            };
            if version != MODERN {
                let mut reply = error(id, -32022, "Unsupported protocol version");
                reply["error"]["data"] = json!({"supported":[MODERN],"requested":version});
                return Incoming::Reply(reply);
            }
            if !meta[META_CLIENT].is_object() {
                return Incoming::Reply(error(id, -32602, "Missing MCP client capabilities."));
            }
        }
        let list = matches!(
            method,
            "tools/list" | "prompts/list" | "resources/list" | "resources/templates/list"
        );
        let request = Request {
            id: id.clone(),
            modern,
            resource: method == "resources/read",
            cacheable: list || matches!(method, "server/discover" | "resources/read"),
            progress: meta.get("progressToken").filter(|t| valid_id(t)).cloned(),
        };
        if method == "initialize" && !modern {
            return self.initialize(&request, params);
        }
        if !modern && self.legacy != Phase::Ready && method != "ping" {
            return Incoming::Reply(error(
                id,
                -32602,
                "Provide MCP request metadata or complete initialization.",
            ));
        }
        if list && params.get("cursor").is_some() {
            return Incoming::Reply(error(id, -32602, "No additional pages."));
        }
        self.method(request, method, params)
    }

    fn method(&self, request: Request, method: &str, params: &Value) -> Incoming {
        let id = &request.id;
        let modern = request.modern;
        let result = match method {
            "server/discover" => {
                json!({"supportedVersions":[MODERN],"capabilities":capabilities(),"instructions":reference::INSTRUCTIONS})
            }
            "ping" => json!({}),
            "tools/list" => {
                json!({"tools":self.tools.iter().map(Definition::schema).collect::<Vec<_>>()})
            }
            "tools/call" => {
                let Some(name) = params["name"].as_str() else {
                    return Incoming::Reply(error(id, -32602, "Missing tool name."));
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if !args.is_object() {
                    return Incoming::Reply(error(id, -32602, "Tool arguments must be an object."));
                }
                return self.call(request, name, args);
            }
            "resources/list" => reference::resources(),
            "resources/templates/list" => json!({"resourceTemplates":[]}),
            "resources/read" => {
                let Some(uri) = params["uri"].as_str() else {
                    return Incoming::Reply(error(id, -32602, "Missing resource URI."));
                };
                if uri == reference::STATUS_URI {
                    return self.call(request, "folira_status", json!({}));
                }
                let Some(value) = reference::resource(uri) else {
                    return Incoming::Reply(error(
                        id,
                        if modern { -32602 } else { -32002 },
                        "Unknown resource.",
                    ));
                };
                value
            }
            "prompts/list" => reference::prompts(&self.access),
            "prompts/get" => {
                let Some(value) = reference::prompt(&self.access, params) else {
                    return Incoming::Reply(error(
                        id,
                        -32602,
                        "Unknown prompt or invalid request argument.",
                    ));
                };
                value
            }
            _ => return Incoming::Reply(error(id, -32601, "Method not found.")),
        };
        Incoming::Reply(request.complete(result))
    }

    fn notification(&mut self, method: &str, params: &Value) -> Incoming {
        match method {
            "notifications/initialized" if self.legacy == Phase::Initializing => {
                self.legacy = Phase::Ready;
            }
            "notifications/cancelled" if valid_id(&params["requestId"]) => {
                return Incoming::Cancel(params["requestId"].clone());
            }
            _ => (),
        }
        Incoming::Ignore
    }

    fn initialize(&mut self, request: &Request, params: &Value) -> Incoming {
        if self.legacy != Phase::Start {
            return Incoming::Reply(error(&request.id, -32600, "Already initialized."));
        }
        let Some(version) = params["protocolVersion"].as_str() else {
            return Incoming::Reply(error(&request.id, -32602, "Missing protocolVersion."));
        };
        self.legacy = Phase::Initializing;
        let agreed = if LEGACY.contains(&version) {
            version
        } else {
            LEGACY[0]
        };
        Incoming::Reply(request.complete(json!({
            "protocolVersion":agreed,"capabilities":capabilities(),"serverInfo":info(),
            "instructions":reference::INSTRUCTIONS
        })))
    }

    fn call(&self, request: Request, name: &str, args: Value) -> Incoming {
        let Some(tool) = self.tools.iter().find(|t| t.name == name) else {
            return Incoming::Reply(error(&request.id, -32602, "Unknown or unavailable tool."));
        };
        match tool.validate(args) {
            Ok(args) => Incoming::Run(Call {
                request,
                tool: tool.tool,
                args,
            }),
            Err(e) => Incoming::Reply(request.fail(&e.to_string())),
        }
    }
}
