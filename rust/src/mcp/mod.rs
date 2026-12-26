//! MCP 메시지 하나를 받아 응답 하나를 만든다. Python Host의 `McpHost`와 같은 순서로 일한다.
//! 답에 든 PNG를 그림으로 덧붙이는 것(`image`)만 Python Host에 없다.

mod image;

use crate::pycompat::errors::PyError;
use crate::connect::http::Transport;
use crate::pycompat::pyjson::{self, Dict, Val};
use crate::pycompat::pystr::PyStr;
use crate::connect::runtime::Client;
use crate::manifest::schema::{self, Failure};

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Manifest의 Tool 하나.
struct Route {
    name: PyStr,
    description: PyStr,
    command: PyStr,
    input_schema: Val,
    /// 답의 `result`에서 PNG 파일 경로가 든 칸 이름. Manifest의 `resultImagePath`.
    result_image_path: Option<PyStr>,
}

pub struct McpHost {
    client: Client,
    server_name: PyStr,
    server_version: PyStr,
    /// Manifest에 적힌 순서.
    routes: Vec<Route>,
}

fn message(parts: &[&dyn Part]) -> PyStr {
    let mut out = PyStr::new();
    for part in parts {
        part.push_to(&mut out);
    }
    out
}

trait Part {
    fn push_to(&self, out: &mut PyStr);
}

impl Part for &str {
    fn push_to(&self, out: &mut PyStr) {
        out.push_str(self);
    }
}

impl Part for PyStr {
    fn push_to(&self, out: &mut PyStr) {
        out.push_py(self);
    }
}

/// `item[key]`. 없으면 KeyError이고 그 문장은 키의 repr이다.
fn required<'a>(item: &'a Dict, key: &str) -> Result<&'a Val, PyError> {
    item.get(key).ok_or_else(|| PyError::other(format!("'{key}'")))
}

/// `value.get(...)`을 부를 수 없는 값에 Python이 내는 AttributeError.
fn no_get(value: &Val) -> PyError {
    PyError::other(format!("'{}' object has no attribute 'get'", value.type_name()))
}

/// `rpc_response`.
fn response(request_id: &Val, key: &str, body: Val) -> Val {
    let mut out = Dict::new();
    out.set("jsonrpc", Val::str("2.0"));
    out.set("id", request_id.clone());
    out.set(key, body);
    Val::Dict(out)
}

fn failure(request_id: &Val, code: u64, text: PyStr) -> Val {
    let mut error = Dict::new();
    error.set("code", Val::negative_int(code));
    error.set("message", Val::Str(text));
    response(request_id, "error", Val::Dict(error))
}

/// Tool 결과. `text` 하나를 담는다.
fn tool_result(text: PyStr, is_error: bool) -> Val {
    let mut entry = Dict::new();
    entry.set("type", Val::str("text"));
    entry.set("text", Val::Str(text));
    let mut result = Dict::new();
    result.set("content", Val::List(vec![Val::Dict(entry)]));
    result.set("isError", Val::Bool(is_error));
    Val::Dict(result)
}

/// 그림이 든 Tool 결과. 글 하나 뒤에 그림을 붙이고, 붙이지 못했으면 그 이유를 글로 붙인다.
fn image_result(found: &image::Found) -> Val {
    let mut text = Dict::new();
    text.set("type", Val::str("text"));
    text.set("text", Val::Str(pyjson::dumps(&found.shown, pyjson::TEXT)));
    let mut second = Dict::new();
    match &found.image {
        Ok(data) => {
            second.set("type", Val::str("image"));
            second.set("data", Val::str(data));
            second.set("mimeType", Val::str("image/png"));
        }
        Err(reason) => {
            second.set("type", Val::str("text"));
            second.set("text", Val::str(&format!("Image not attached: {reason}.")));
        }
    }
    let mut result = Dict::new();
    result.set("content", Val::List(vec![Val::Dict(text), Val::Dict(second)]));
    result.set("isError", Val::Bool(false));
    Val::Dict(result)
}

/// 호출자에게 돌려줄 수 없는 실패. id가 null인 -32603 응답이 된다.
pub fn internal_error(text: PyStr) -> Val {
    failure(&Val::Null, 32603, text)
}

impl McpHost {
    /// Manifest를 읽어 Host를 만든다. 실패하면 Host는 시작하지 않는다.
    pub fn new(client: Client, manifest: &Val) -> Result<McpHost, PyError> {
        let Some(manifest) = manifest.as_dict() else {
            return Err(PyError::value("Tool manifest must be a JSON object."));
        };
        let named = |key: &str, default: &str| manifest.get(key).map_or_else(|| PyStr::from(default), Val::py_str);
        Ok(McpHost {
            client,
            server_name: named("serverName", "game-runtime-mcp"),
            server_version: named("serverVersion", "0.1.0"),
            routes: parse_routes(manifest)?,
        })
    }

    /// `McpHost.handle`. `Ok(None)`이면 응답하지 않는다.
    pub fn handle(&mut self, request: &Val, transport: &mut dyn Transport) -> Result<Option<Val>, PyError> {
        let Some(request) = request.as_dict() else {
            return Err(no_get(request));
        };
        let null = Val::Null;
        let request_id = request.get("id").unwrap_or(&null);
        let method = request.get("method").unwrap_or(&null);
        let is = |name: &str| matches!(method, Val::Str(text) if text.eq_str(name));

        if is("initialize") {
            let mut tools = Dict::new();
            tools.set("tools", Val::Dict(Dict::new()));
            let mut server = Dict::new();
            server.set("name", Val::Str(self.server_name.clone()));
            server.set("version", Val::Str(self.server_version.clone()));
            let mut result = Dict::new();
            result.set("protocolVersion", Val::str(MCP_PROTOCOL_VERSION));
            result.set("capabilities", Val::Dict(tools));
            result.set("serverInfo", Val::Dict(server));
            return Ok(Some(response(request_id, "result", Val::Dict(result))));
        }
        if is("ping") {
            return Ok(Some(response(request_id, "result", Val::Dict(Dict::new()))));
        }
        if is("tools/list") {
            let tools = self
                .routes
                .iter()
                .map(|route| {
                    let mut tool = Dict::new();
                    tool.set("name", Val::Str(route.name.clone()));
                    tool.set("description", Val::Str(route.description.clone()));
                    tool.set("inputSchema", route.input_schema.clone());
                    Val::Dict(tool)
                })
                .collect();
            let mut result = Dict::new();
            result.set("tools", Val::List(tools));
            return Ok(Some(response(request_id, "result", Val::Dict(result))));
        }
        if is("tools/call") {
            return self.call_tool(request, request_id, transport).map(Some);
        }
        if request_id.is_null() {
            return Ok(None);
        }
        Ok(Some(failure(request_id, 32601, message(&[&"Method not found: ", &method.py_str()]))))
    }

    fn call_tool(&mut self, request: &Dict, request_id: &Val, transport: &mut dyn Transport) -> Result<Val, PyError> {
        let empty = Val::Dict(Dict::new());
        let Some(params) = request.get("params").unwrap_or(&empty).as_dict() else {
            return Ok(failure(request_id, 32602, PyStr::from("Tool call params must be an object.")));
        };
        let null = Val::Null;
        let name = params.get("name").unwrap_or(&null);
        let route = match name {
            Val::Str(name) => self.routes.iter().find(|route| route.name == *name),
            // 목록과 객체는 `dict`의 키가 될 수 없어서 찾는 것부터 실패한다.
            Val::List(_) | Val::Dict(_) => {
                return Err(PyError::other(format!("unhashable type: '{}'", name.type_name())));
            }
            _ => None,
        };
        let Some(route) = route else {
            return Ok(failure(request_id, 32602, message(&[&"Unknown tool: ", &name.py_str()])));
        };

        let arguments = match params.get("arguments") {
            None | Some(Val::Null) => &empty,
            Some(arguments) => arguments,
        };
        if arguments.as_dict().is_none() {
            let text = message(&[&"Arguments for tool '", &route.name, &"' must be an object."]);
            return Ok(failure(request_id, 32602, text));
        }
        match schema::validate_value(arguments, &route.input_schema, &PyStr::from("arguments")) {
            Ok(()) => {}
            Err(Failure::Invalid(reason)) => {
                let text = message(&[&"Invalid arguments for tool '", &route.name, &"': ", &reason]);
                return Ok(failure(request_id, 32602, text));
            }
            Err(Failure::Raised(error)) => return Err(error),
        }

        let command = route.command.clone();
        let image_path = route.result_image_path.clone();
        match self.client.call(&command, arguments, transport) {
            Ok(runtime_result) => {
                let text = pyjson::dumps(&runtime_result, pyjson::TEXT);
                let Some(fields) = runtime_result.as_dict() else {
                    return Err(no_get(&runtime_result));
                };
                let ok = fields.get("ok").is_some_and(Val::truthy);
                if ok {
                    if let Some(found) = image::find(fields, image_path.as_ref(), image::FILE_WAIT) {
                        return Ok(response(request_id, "result", image_result(&found)));
                    }
                }
                Ok(response(request_id, "result", tool_result(text, !ok)))
            }
            Err(error) if error.is_bridge_error() => {
                let text = message(&[&"Runtime bridge error: ", &error.message]);
                Ok(response(request_id, "result", tool_result(text, true)))
            }
            Err(error) => Err(error),
        }
    }
}

/// `McpHost._parse_routes`. Python이 예외를 내는 모든 경우에 실패한다.
fn parse_routes(manifest: &Dict) -> Result<Vec<Route>, PyError> {
    let tools = match manifest.get("tools") {
        None => &[][..],
        Some(Val::List(tools)) => &tools[..],
        // 빈 객체와 빈 글자는 돌 것이 없어 아래의 "하나도 없다"로 간다.
        Some(Val::Dict(tools)) if tools.is_empty() => &[][..],
        Some(Val::Str(tools)) if tools.is_empty() => &[][..],
        Some(Val::Dict(_) | Val::Str(_)) => return Err(PyError::other("string indices must be integers, not 'str'")),
        Some(other) => return Err(PyError::other(format!("'{}' object is not iterable", other.type_name()))),
    };
    let mut routes: Vec<Route> = Vec::new();
    for item in tools {
        let Some(item) = item.as_dict() else {
            return Err(PyError::other(format!("'{}' object is not subscriptable", item.type_name())));
        };
        let input_schema = required(item, "inputSchema")?;
        if input_schema.as_dict().is_none() {
            let name = required(item, "name")?.py_str();
            return Err(PyError::value(message(&[&"Tool inputSchema must be an object: ", &name])));
        }
        let name = required(item, "name")?;
        schema::validate_definition(input_schema, &message(&[&"tools[", &name.py_str(), &"].inputSchema"]))?;
        let description = required(item, "description")?.py_str();
        let command = required(item, "command")?.py_str();
        let result_image_path = match item.get("resultImagePath") {
            None | Some(Val::Null) => None,
            Some(Val::Str(field)) if !field.is_empty() => Some(field.clone()),
            Some(_) => {
                let text = message(&[&"Tool resultImagePath must be a non-empty string: ", &name.py_str()]);
                return Err(PyError::value(text));
            }
        };
        let route = Route { name: name.py_str(), description, command, input_schema: input_schema.clone(), result_image_path };
        if routes.iter().any(|existing| existing.name == route.name) {
            return Err(PyError::value(message(&[&"Duplicate tool name: ", &route.name])));
        }
        routes.push(route);
    }
    if routes.is_empty() {
        return Err(PyError::value("Tool manifest must define at least one tool."));
    }
    Ok(routes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::http::testing::FakeTransport;
    use crate::pycompat::pypath::PyPath;
    use crate::connect::runtime::RuntimeClient;

    const MANIFEST: &str = r#"{"serverName":"demo","tools":[
        {"name":"status","description":"Reads status.","command":"runtime.status","inputSchema":{"type":"object","properties":{"n":{"type":"integer"}},"additionalProperties":false}},
        {"name":"second","description":"Other.","command":"runtime.other","inputSchema":{"type":"object"}},
        {"name":"shot","description":"Shot.","command":"runtime.shot","inputSchema":{"type":"object"},"resultImagePath":"path"}]}"#;

    /// 임시 폴더에 Descriptor 하나를 두고 그것으로 Host를 만든다.
    fn host(label: &str) -> (McpHost, std::path::PathBuf) {
        let file = std::env::temp_dir().join(format!("game-runtime-mcp-host-test-{}-{label}.json", std::process::id()));
        std::fs::write(&file, r#"{"endpoint":"http://127.0.0.1:8123","token":"secret"}"#).unwrap();
        let path = PyPath::new(&PyStr::from(file.to_str().unwrap()));
        let client = Client::Fixed(RuntimeClient::new(path).unwrap());
        (McpHost::new(client, &pyjson::loads(&PyStr::from(MANIFEST)).unwrap()).unwrap(), file)
    }

    fn reply(body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    fn ask(host: &mut McpHost, request: &str, reply: &[u8]) -> (String, FakeTransport) {
        let mut transport = FakeTransport { reply: reply.to_vec(), ..Default::default() };
        let request = pyjson::loads(&PyStr::from(request)).unwrap();
        let line = match host.handle(&request, &mut transport) {
            Ok(Some(output)) => pyjson::dumps(&output, pyjson::LINE).to_string_lossy(),
            Ok(None) => String::new(),
            Err(error) => format!("raised {}", error.message.to_string_lossy()),
        };
        (line, transport)
    }

    #[test]
    fn answers_protocol_messages() {
        let (mut host, file) = host("protocol");
        let answer = |host: &mut McpHost, request: &str| ask(host, request, b"").0;
        assert_eq!(
            answer(&mut host, r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"demo","version":"0.1.0"}}}"#
        );
        assert_eq!(answer(&mut host, r#"{"id":"a","method":"ping"}"#), r#"{"jsonrpc":"2.0","id":"a","result":{}}"#);
        assert!(answer(&mut host, r#"{"id":2,"method":"tools/list"}"#).starts_with(
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"status","description":"Reads status.","inputSchema":{"type":"object","#
        ));
        assert_eq!(answer(&mut host, r#"{"method":"notifications/initialized"}"#), "");
        assert_eq!(
            answer(&mut host, r#"{"id":3,"method":7}"#),
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"Method not found: 7"}}"#
        );
        assert_eq!(answer(&mut host, "[1]"), "raised 'list' object has no attribute 'get'");
        assert_eq!(
            answer(&mut host, r#"{"id":4,"method":"tools/call","params":[]}"#),
            r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Tool call params must be an object."}}"#
        );
        assert_eq!(
            answer(&mut host, r#"{"id":4,"method":"tools/call","params":{"name":null}}"#),
            r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Unknown tool: None"}}"#
        );
        assert_eq!(
            answer(&mut host, r#"{"id":4,"method":"tools/call","params":{"name":["status"]}}"#),
            "raised unhashable type: 'list'"
        );
        assert_eq!(
            answer(&mut host, r#"{"id":4,"method":"tools/call","params":{"name":"status","arguments":[]}}"#),
            r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Arguments for tool 'status' must be an object."}}"#
        );
        assert_eq!(
            answer(&mut host, r#"{"id":4,"method":"tools/call","params":{"name":"status","arguments":{"n":"x"}}}"#),
            r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Invalid arguments for tool 'status': arguments.n must be integer; got str."}}"#
        );
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn forwards_tool_calls() {
        let (mut host, file) = host("calls");
        let request = r#"{"id":5,"method":"tools/call","params":{"name":"status","arguments":{"n":3}}}"#;
        let (line, transport) = ask(&mut host, request, &reply(r#"{"ok":true,"value":"가"}"#));
        assert_eq!(
            line,
            r#"{"jsonrpc":"2.0","id":5,"result":{"content":[{"type":"text","text":"{\"ok\": true, \"value\": \"가\"}"}],"isError":false}}"#
        );
        assert_eq!(transport.sent[1], br#"{"protocol":1,"command":"runtime.status","payload":{"n":3}}"#);

        let request = r#"{"id":6,"method":"tools/call","params":{"name":"second","arguments":null}}"#;
        let (line, transport) = ask(&mut host, request, &reply(r#"{"ok":0}"#));
        assert!(line.ends_with(r#""text":"{\"ok\": 0}"}],"isError":true}}"#), "{line}");
        assert_eq!(transport.sent[1], br#"{"protocol":1,"command":"runtime.other","payload":{}}"#);

        let (line, _) = ask(&mut host, request, b"HTTP/1.1 500 Oops\r\n\r\n");
        assert!(line.ends_with(r#""text":"Runtime bridge error: HTTP Error 500: Oops"}],"isError":true}}"#), "{line}");
        let (line, _) = ask(&mut host, request, &reply("[1]"));
        assert_eq!(line, "raised 'list' object has no attribute 'get'");
        let (line, _) = ask(&mut host, request, b"ICY 200 OK\r\n\r\n");
        assert_eq!(line, "raised ICY 200 OK\r\n");
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn attaches_png_results_as_images() {
        let (mut host, file) = host("images");
        let png = [&image::PNG_SIGNATURE[..], &image::PNG_END[..]].concat();
        let encoded = image::encode(&png);
        let image_tail = [encoded.as_str(), r#"","mimeType":"image/png"}],"isError":false}}"#].concat();
        let second = r#"{"id":7,"method":"tools/call","params":{"name":"second"}}"#;
        let shot = r#"{"id":7,"method":"tools/call","params":{"name":"shot"}}"#;

        // 답 안에 base64로 온 그림: 글에서는 빼고 그림으로 붙인다.
        let body = [r#"{"ok":true,"result":{"mimeType":"image/png","base64":""#, encoded.as_str(), r#"","width":1}}"#].concat();
        let (line, _) = ask(&mut host, second, &reply(&body));
        let head = r#"{"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"{\"ok\": true, \"result\": {\"mimeType\": \"image/png\", \"width\": 1}}"},{"type":"image","data":""#;
        assert_eq!(line, [head, image_tail.as_str()].concat());

        // PNG가 아니면 붙이지 않고 이유를 적는다. 명령은 성공한 그대로다.
        let (line, _) = ask(&mut host, second, &reply(r#"{"ok":true,"result":{"mimeType":"image/png","base64":"AAAA"}}"#));
        assert!(
            line.ends_with(r#"{\"mimeType\": \"image/png\"}}"},{"type":"text","text":"Image not attached: data is not a PNG."}],"isError":false}}"#),
            "{line}"
        );

        // 실패한 답과 표시가 없는 답은 지금까지와 같다.
        let failed = [r#"{"ok":false,"result":{"mimeType":"image/png","base64":""#, encoded.as_str(), r#""}}"#].concat();
        let (line, _) = ask(&mut host, second, &reply(&failed));
        assert!(line.ends_with(r#""}],"isError":true}}"#) && !line.contains(r#""type":"image""#), "{line}");
        let (line, _) = ask(&mut host, second, &reply(r#"{"ok":true,"result":{"mimeType":"image/png"}}"#));
        assert!(line.ends_with(r#"{\"mimeType\": \"image/png\"}}"}],"isError":false}}"#), "{line}");

        // 파일로 저장한 그림: Manifest가 가리킨 칸의 경로를 읽어 붙인다. 글은 그대로 둔다.
        let saved = std::env::temp_dir().join(format!("game-runtime-mcp-host-test-{}-shot.png", std::process::id()));
        std::fs::write(&saved, &png).unwrap();
        let escaped = saved.to_str().unwrap().replace('\\', r"\\");
        let body = [r#"{"ok":true,"result":{"queued":true,"path":""#, escaped.as_str(), r#""}}"#].concat();
        let (line, _) = ask(&mut host, shot, &reply(&body));
        assert!(line.contains(r#"\"queued\": true, \"path\": "#) && line.ends_with(&[r#"{"type":"image","data":""#, image_tail.as_str()].concat()), "{line}");
        // 같은 답이라도 Manifest가 가리키지 않은 Tool에서는 읽지 않는다.
        let (line, _) = ask(&mut host, second, &reply(&body));
        assert!(!line.contains(r#""type":"image""#) && line.ends_with(r#""}],"isError":false}}"#), "{line}");
        // 경로 칸이 비어 있으면 그림이 없는 답이다.
        let (line, _) = ask(&mut host, shot, &reply(r#"{"ok":true,"result":{"path":""}}"#));
        assert!(line.ends_with(r#"{\"path\": \"\"}}"}],"isError":false}}"#), "{line}");
        std::fs::remove_file(saved).unwrap();
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn refuses_manifests_python_refuses() {
        let (host, file) = host("manifest");
        drop(host);
        let client = || Client::Fixed(RuntimeClient::new(PyPath::new(&PyStr::from(file.to_str().unwrap()))).unwrap());
        let tool = r#"{"name":"a","description":"d","command":"c","inputSchema":{"type":"object"}}"#;
        let failed = |manifest: &str| McpHost::new(client(), &pyjson::loads(&PyStr::from(manifest)).unwrap()).is_err();
        assert!(!failed(&format!(r#"{{"tools":[{tool}]}}"#)));
        assert!(failed("{}"));
        assert!(failed(r#"{"tools":[]}"#));
        assert!(failed(r#"{"tools":{}}"#));
        assert!(failed(r#"{"tools":""}"#));
        assert!(failed(r#"{"tools":null}"#));
        assert!(failed(r#"{"tools":{"a":1}}"#));
        assert!(failed(r#"{"tools":[1]}"#));
        assert!(failed(&format!(r#"{{"tools":[{tool},{tool}]}}"#)));
        assert!(failed(r#"{"tools":[{"name":"a","description":"d","inputSchema":{"type":"object"}}]}"#));
        assert!(failed(r#"{"tools":[{"name":"a","description":"d","command":"c","inputSchema":[]}]}"#));
        assert!(failed(r#"{"tools":[{"name":"a","description":"d","command":"c","inputSchema":{"type":"nope"}}]}"#));
        // `resultImagePath`는 이 실행 파일만 읽는다. Python Host는 이 칸을 보지 않는다.
        let pictured = |value: &str| format!(r#"{{"tools":[{{"name":"a","description":"d","command":"c","inputSchema":{{"type":"object"}},"resultImagePath":{value}}}]}}"#);
        assert!(!failed(&pictured(r#""path""#)));
        assert!(!failed(&pictured("null")));
        assert!(failed(&pictured(r#""""#)));
        assert!(failed(&pictured("1")));
        std::fs::remove_file(file).unwrap();
    }
}
