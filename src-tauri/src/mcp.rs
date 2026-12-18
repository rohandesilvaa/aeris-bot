//! Plugins (MCP tool servers) for models that do not run in Claude Code,
//! which otherwise connects to them itself.

use crate::{claude_code::search_path, llm::EventReader, plugins::PluginSet};
use futures_util::{future::join_all, StreamExt};
use reqwest::{header::CONTENT_TYPE, Client, RequestBuilder};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};

const PROTOCOL: &str = "2025-06-18";
const CONNECT_TIME: Duration = Duration::from_secs(30);
const CALL_TIME: Duration = Duration::from_secs(120);
const MAX_RESULT_CHARS: usize = 30_000;
/// The longest tool name every provider accepts.
const MAX_NAME: usize = 64;

enum Transport {
    Program {
        /// Kept so the program stops when the connection is dropped.
        _child: Box<Child>,
        input: ChildStdin,
        output: Lines<BufReader<ChildStdout>>,
    },
    Web {
        client: Client,
        url: String,
        headers: Vec<(String, String)>,
        session: Option<String>,
    },
}

struct Connection {
    transport: Transport,
    next_id: u64,
}

pub struct Tool {
    /// The name the model uses, unique and short enough for every provider.
    pub name: String,
    /// `mcp__<plugin>__<tool>`, as Claude Code would call it.
    pub full_name: String,
    pub description: String,
    pub schema: Value,
    pub asks: bool,
    server: usize,
    own_name: String,
}

/// The plugins of one reply, connected.
#[derive(Default)]
pub struct Toolbox {
    servers: Vec<Mutex<Connection>>,
    pub tools: Vec<Tool>,
    /// What to tell the user about plugins that did not connect.
    pub problems: Vec<String>,
}

fn pairs(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// The answer to request `id`, if that is what this message is.
fn answer_to(id: u64, message: &Value) -> Option<Result<Value, String>> {
    if message.get("id").and_then(Value::as_u64) != Some(id) || message.get("method").is_some() {
        return None;
    }
    if let Some(error) = message.get("error") {
        let text = error.get("message").and_then(Value::as_str).unwrap_or("The plugin reported an error.");
        return Some(Err(text.to_string()));
    }
    Some(Ok(message.get("result").cloned().unwrap_or(Value::Null)))
}

/// What to say to a question the plugin asks the app. Only "are you there"
/// gets a real answer.
fn reply_to(message: &Value) -> Option<Value> {
    let (id, method) = (message.get("id")?, message.get("method")?.as_str()?);
    Some(if method == "ping" {
        json!({ "jsonrpc": "2.0", "id": id, "result": {} })
    } else {
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Not supported." } })
    })
}

impl Transport {
    async fn send(&mut self, message: &Value) -> Result<(), String> {
        match self {
            Transport::Program { input, .. } => input
                .write_all(format!("{message}\n").as_bytes())
                .await
                .map_err(|_| "The plugin stopped running.".to_string()),
            Transport::Web { .. } => {
                let response = self.post(message)?.send().await.map_err(|error| error.without_url().to_string())?;
                if response.status().is_success() {
                    Ok(())
                } else {
                    Err(format!("The plugin answered {}.", response.status()))
                }
            }
        }
    }

    fn post(&self, message: &Value) -> Result<RequestBuilder, String> {
        let Transport::Web { client, url, headers, session } = self else {
            return Err("This plugin is a program.".into());
        };
        let mut request = client
            .post(url)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL)
            .json(message);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }
        Ok(request)
    }

    async fn ask(&mut self, id: u64, message: &Value) -> Result<Value, String> {
        if let Transport::Program { .. } = self {
            self.send(message).await?;
            loop {
                let Transport::Program { output, .. } = self else {
                    return Err("This plugin is a program.".into());
                };
                let line = output
                    .next_line()
                    .await
                    .map_err(|error| error.to_string())?
                    .ok_or("The plugin stopped running.")?;
                // Some programs also print plain text here; skip it.
                let Ok(incoming) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(answer) = answer_to(id, &incoming) {
                    return answer;
                }
                if let Some(reply) = reply_to(&incoming) {
                    self.send(&reply).await?;
                }
            }
        }
        let response = self.post(message)?.send().await.map_err(|error| error.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                401 | 403 => "The plugin did not accept its sign-in.".to_string(),
                status => format!("The plugin answered {status}."),
            });
        }
        if let (Transport::Web { session, .. }, Some(given)) =
            (&mut *self, response.headers().get("mcp-session-id").and_then(|value| value.to_str().ok()))
        {
            *session = Some(given.to_string());
        }
        let streams = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        if !streams {
            let body: Value = response.json().await.map_err(|_| "The plugin's answer could not be read.".to_string())?;
            return answer_to(id, &body).unwrap_or_else(|| Err("The plugin did not answer the request.".into()));
        }
        let mut events = EventReader::default();
        let mut body = response.bytes_stream();
        while let Some(part) = body.next().await {
            for data in events.feed(&part.map_err(|error| error.without_url().to_string())?) {
                let Ok(incoming) = serde_json::from_str::<Value>(&data) else {
                    continue;
                };
                if let Some(answer) = answer_to(id, &incoming) {
                    return answer;
                }
                if let Some(reply) = reply_to(&incoming) {
                    self.send(&reply).await?;
                }
            }
        }
        Err("The plugin closed the connection before answering.".into())
    }
}

impl Connection {
    /// Starts or reaches the server and introduces the app.
    async fn open(definition: &Value, cwd: &Path) -> Result<Self, String> {
        let transport = if let Some(url) = definition.get("url").and_then(Value::as_str) {
            Transport::Web {
                client: Client::builder()
                    .connect_timeout(Duration::from_secs(15))
                    .build()
                    .map_err(|error| error.to_string())?,
                url: url.to_string(),
                headers: pairs(definition.get("headers")),
                session: None,
            }
        } else {
            let command = definition.get("command").and_then(Value::as_str).ok_or("The plugin has no command to run.")?;
            let arguments: Vec<&str> = definition
                .get("args")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let mut program = Command::new(command);
            // Set first, so the program itself is looked up there too.
            program.env("PATH", search_path());
            let mut child = program
                .args(arguments)
                .envs(pairs(definition.get("env")))
                .current_dir(cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| format!("It could not be started: {error}"))?;
            Transport::Program {
                input: child.stdin.take().ok_or("The plugin has no input.")?,
                output: BufReader::new(child.stdout.take().ok_or("The plugin has no output.")?).lines(),
                _child: Box::new(child),
            }
        };
        let mut connection = Self { transport, next_id: 0 };
        connection
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL,
                    "capabilities": {},
                    "clientInfo": { "name": "Aeris Bot", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await?;
        connection
            .transport
            .send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await?;
        Ok(connection)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.transport
            .ask(id, &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await
    }

    async fn tools(&mut self) -> Result<Vec<Value>, String> {
        let mut tools = Vec::new();
        let mut params = json!({});
        // A server can hand out its list in pages; nobody needs fifty.
        for _ in 0..50 {
            let page = self.request("tools/list", params).await?;
            tools.extend(page.get("tools").and_then(Value::as_array).cloned().unwrap_or_default());
            match page.get("nextCursor").and_then(Value::as_str).filter(|cursor| !cursor.is_empty()) {
                Some(cursor) => params = json!({ "cursor": cursor }),
                None => break,
            }
        }
        Ok(tools)
    }
}

/// A name with only the characters every provider accepts, not used before.
fn usable_name(full: &str, taken: &mut HashSet<String>) -> String {
    let clean: String = full
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || "_-".contains(character) { character } else { '_' })
        .collect();
    let mut name: String = clean.chars().take(MAX_NAME).collect();
    let mut number = 2;
    while !taken.insert(name.clone()) {
        let ending = format!("_{number}");
        name = clean.chars().take(MAX_NAME - ending.len()).collect::<String>() + &ending;
        number += 1;
    }
    name
}

/// The text of a tool's result. Pictures and other files are only mentioned.
fn result_text(result: &Value) -> Result<String, String> {
    let mut parts: Vec<String> = Vec::new();
    for block in result.get("content").and_then(Value::as_array).into_iter().flatten() {
        match block.get("type").and_then(Value::as_str).unwrap_or_default() {
            "text" => parts.push(block.get("text").and_then(Value::as_str).unwrap_or_default().to_string()),
            "resource" => match block.pointer("/resource/text").and_then(Value::as_str) {
                Some(text) => parts.push(text.to_string()),
                None => parts.push("[A file that can't be shown as text.]".into()),
            },
            "resource_link" => parts.push(block.get("uri").and_then(Value::as_str).unwrap_or_default().to_string()),
            kind => parts.push(format!("[{kind} content that can't be shown as text.]")),
        }
    }
    if parts.is_empty() {
        if let Some(structured) = result.get("structuredContent") {
            parts.push(structured.to_string());
        }
    }
    let mut text = parts.join("\n");
    if let Some((end, _)) = text.char_indices().nth(MAX_RESULT_CHARS) {
        text.truncate(end);
        text.push_str("\n[Cut here: the rest is not shown.]");
    }
    if text.is_empty() {
        text = "[The tool returned nothing.]".into();
    }
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        Err(text)
    } else {
        Ok(text)
    }
}

impl Toolbox {
    /// Connects to every plugin at once. One that fails is left out.
    pub async fn connect(plugins: &PluginSet, cwd: &Path) -> Self {
        let opened = join_all(plugins.servers.iter().map(|(name, definition)| async move {
            let outcome = tokio::time::timeout(CONNECT_TIME, async {
                let mut connection = Connection::open(definition, cwd).await?;
                let tools = connection.tools().await?;
                Ok::<_, String>((connection, tools))
            })
            .await
            .unwrap_or_else(|_| Err("It did not answer within 30 seconds.".into()));
            (name.clone(), outcome)
        }))
        .await;
        let mut toolbox = Self::default();
        let mut taken = HashSet::new();
        for (plugin, outcome) in opened {
            let (connection, tools) = match outcome {
                Ok(ready) => ready,
                Err(message) => {
                    toolbox.problems.push(format!("Could not connect to the plugin {plugin}: {message}"));
                    continue;
                }
            };
            for tool in tools {
                let Some(own_name) = tool.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let full_name = format!("mcp__{plugin}__{own_name}");
                toolbox.tools.push(Tool {
                    name: usable_name(&full_name, &mut taken),
                    asks: plugins.needs_approval(&full_name),
                    full_name,
                    description: tool.get("description").and_then(Value::as_str).unwrap_or_default().to_string(),
                    schema: tool
                        .get("inputSchema")
                        .filter(|schema| schema.is_object())
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                    server: toolbox.servers.len(),
                    own_name: own_name.to_string(),
                });
            }
            toolbox.servers.push(Mutex::new(connection));
        }
        toolbox
    }

    pub async fn call(&self, tool: &Tool, input: &Value) -> Result<String, String> {
        let mut connection = self.servers.get(tool.server).ok_or("The plugin is gone.")?.lock().await;
        let result = tokio::time::timeout(
            CALL_TIME,
            connection.request("tools/call", json!({ "name": tool.own_name, "arguments": input })),
        )
        .await
        .map_err(|_| "The plugin did not answer within two minutes.".to_string())??;
        result_text(&result)
    }
}

/// Connects to one plugin and lists its tools, to test it.
pub async fn probe(name: &str, definition: &Value, cwd: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(cwd).map_err(|error| error.to_string())?;
    let tools = tokio::time::timeout(CONNECT_TIME, async { Connection::open(definition, cwd).await?.tools().await })
        .await
        .map_err(|_| format!("{name} did not answer within 30 seconds."))??;
    Ok(tools.iter().filter_map(|tool| tool.get("name").and_then(Value::as_str)).map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    /// A tool server in a few lines of shell: it answers by request number.
    const SERVER: &str = r#"
        read line
        echo 'starting up'
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
        read line
        read line
        echo '{"jsonrpc":"2.0","id":"q","method":"ping"}'
        read pong
        echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"add note","description":"Adds","inputSchema":{"type":"object"}}]}}'
        read line
        case "$line" in *'"text":"hi"'*) echo '{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"saved"}]}}';; esac
        read line
        echo '{"jsonrpc":"2.0","id":4,"result":{"isError":true,"content":[{"type":"text","text":"full"}]}}'
    "#;

    #[tokio::test]
    async fn uses_a_plugin_that_is_a_program_and_reports_one_that_is_missing() {
        let mut servers = Map::new();
        servers.insert("notes".into(), json!({ "type": "stdio", "command": "/bin/sh", "args": ["-c", SERVER] }));
        servers.insert("gone".into(), json!({ "type": "stdio", "command": "/no/such/program" }));
        let plugins = PluginSet { servers, ask: vec!["mcp__notes__".into()], ..PluginSet::default() };
        let toolbox = Toolbox::connect(&plugins, Path::new("/")).await;
        assert!(toolbox.problems.len() == 1 && toolbox.problems[0].contains("gone"));
        let tool = &toolbox.tools[0];
        assert_eq!((tool.name.as_str(), tool.full_name.as_str(), tool.asks), ("mcp__notes__add_note", "mcp__notes__add note", true));
        assert_eq!(toolbox.call(tool, &json!({ "text": "hi" })).await.unwrap(), "saved");
        assert_eq!(toolbox.call(tool, &json!({})).await.unwrap_err(), "full");
        assert!(toolbox.call(tool, &json!({})).await.is_err());
    }

    #[test]
    fn tool_names_stay_short_and_different() {
        let mut taken = HashSet::new();
        let long = format!("mcp__notes__{}", "x".repeat(80));
        let (first, second) = (usable_name(&long, &mut taken), usable_name(&long, &mut taken));
        assert!(first != second && first.len() == 64 && second.len() == 64);
    }
}
