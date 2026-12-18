//! Replies from a model other than the one in Claude Code: the Claude API,
//! OpenAI, or any service that speaks OpenAI's chat format, on the internet
//! or on this Mac. The app runs the loop here itself: it offers the tools,
//! asks for approval, does the work and hands back the results.

use crate::{
    claude_code::{
        build_prompt, describe_request, describe_use, until_cancelled, ClaudeOutcome, HostTool, ToolRequest, ToolUse,
        WorkspaceHooks, DECLINED, HOST_SERVER,
    },
    files,
    mcp::Toolbox,
    models::Message,
    plugins::PluginSet,
    web,
};
use anthropic::types::messages as claude;
use futures_util::StreamExt;
use reqwest::{Client, Response, Url};
use serde_json::{json, Map, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// How many times the model may go back and forth with its tools in a reply.
const MAX_STEPS: usize = 50;
const MAX_TOKENS: i64 = 64_000;
const MAX_PAGE_CHARS: usize = 40_000;
/// A model on this Mac may take a while to load before it says anything.
const SILENCE: Duration = Duration::from_secs(300);
const RETRIES: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Anthropic's Messages API.
    Anthropic,
    /// OpenAI's Responses API.
    OpenAi,
    /// OpenAI's older chat format, which most other services offer.
    Compatible,
}

impl Kind {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "anthropic" => Kind::Anthropic,
            "openai" => Kind::OpenAi,
            "compatible" => Kind::Compatible,
            _ => return None,
        })
    }
}

/// A model at a provider.
#[derive(Clone)]
pub struct Endpoint {
    pub kind: Kind,
    /// The provider's name, as the user wrote it.
    pub provider: String,
    pub base_url: String,
    /// Empty for a server that needs none.
    pub key: String,
    pub model: String,
}

impl Endpoint {
    /// Whether the provider searches the web for the model.
    pub fn can_search(&self) -> bool {
        let host = Url::parse(&self.base_url).ok().and_then(|url| url.host_str().map(str::to_string)).unwrap_or_default();
        match self.kind {
            // The current search tool needs Claude 4.6 or later.
            Kind::Anthropic => {
                host == "api.anthropic.com"
                    && !["claude-3", "-4-5", "-4-1", "-4-0", "-4-2025"].iter().any(|old| self.model.contains(old))
            }
            Kind::OpenAi => host == "api.openai.com",
            Kind::Compatible => false,
        }
    }

    fn address(&self, path: &str) -> String {
        format!("{}/{path}", self.base_url.trim_end_matches('/'))
    }

    fn client(&self) -> Result<Client, String> {
        Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(SILENCE)
            .build()
            .map_err(|error| error.to_string())
    }

    fn claude(&self) -> Result<anthropic::Client, String> {
        // The SDK adds the version to the path itself.
        let base = self.base_url.trim_end_matches('/').trim_end_matches("/v1");
        anthropic::Client::builder()
            .api_key(&self.key)
            .base_url(base)
            .read_timeout(SILENCE)
            .build()
            .map_err(|error| error.to_string())
    }

    /// An error answer in words the user can act on.
    fn explain(&self, status: u16, detail: &str) -> String {
        let name = &self.provider;
        let detail: String = detail.trim().chars().take(400).collect();
        let said = if detail.is_empty() { String::new() } else { format!(" It said: {detail}") };
        match status {
            401 => format!("{name} did not accept the API key. Check it in Settings, under Models."),
            403 => format!("{name} does not allow this key to use {}.{said}", self.model),
            404 => format!("{name} has no model named {}, or the address is wrong.{said}", self.model),
            429 => format!("{name} says the limit or the credit of this key is used up.{said}"),
            500..=599 => format!("{name} has a problem right now. Try again in a moment.{said}"),
            _ => format!("{name} could not answer.{said}"),
        }
    }

    fn unreachable(&self, problem: &str) -> String {
        format!("Could not reach {} at {}: {problem}", self.provider, self.base_url)
    }
}

/// Puts a server-sent event stream back together from the pieces it arrives
/// in, and returns the data of each complete event.
#[derive(Default)]
pub struct EventReader {
    buffer: Vec<u8>,
    data: Vec<String>,
}

impl EventReader {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    events.push(std::mem::take(&mut self.data).join("\n"));
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                self.data.push(data.strip_prefix(' ').unwrap_or(data).to_string());
            }
        }
        events
    }
}

/// A reply to make.
pub struct Job<'a, 't> {
    pub system: &'a str,
    pub turns: &'a [Message],
    /// May read the web.
    pub web: bool,
    pub cwd: &'a Path,
    pub workspace: Option<&'a WorkspaceHooks<'a>>,
    pub in_workspace: bool,
    pub plugins: Option<&'a PluginSet>,
    pub host_tools: &'a [HostTool<'t>],
}

#[derive(Clone, Copy)]
enum Source {
    Host(usize),
    File(usize),
    Web,
    Plugin(usize),
}

struct Offered {
    name: String,
    description: String,
    schema: Value,
    source: Source,
}

struct Call {
    id: String,
    name: String,
    /// `Err` when the model wrote something that is not a usable input.
    input: Result<Value, String>,
}

struct Answer {
    id: String,
    text: String,
    failed: bool,
}

/// How one turn of the model ended.
#[derive(Default)]
struct Turn {
    calls: Vec<Call>,
    /// The provider paused its own work; asking again continues it.
    paused: bool,
    /// Why the reply is not complete, if it is not.
    cut_short: Option<String>,
    prompt_tokens: u32,
    completion_tokens: u32,
}

/// Text as it arrives, with a blank line between separate passages.
struct Writer<'a> {
    content: String,
    /// The next text starts a new passage.
    fresh: bool,
    on_chunk: &'a (dyn Fn(String) + Sync),
    /// Searches the provider does itself are shown here.
    hooks: Option<&'a WorkspaceHooks<'a>>,
}

impl Writer<'_> {
    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let gap = if self.fresh && !self.content.is_empty() && !self.content.ends_with('\n') { "\n\n" } else { "" };
        self.fresh = false;
        self.content.push_str(gap);
        self.content.push_str(text);
        (self.on_chunk)(format!("{gap}{text}"));
    }

    fn searched(&self, query: &str) {
        if let (Some(hooks), false) = (self.hooks, query.is_empty()) {
            let input = json!({ "query": query });
            (hooks.on_tool)(ToolUse { summary: describe_use("WebSearch", &input, Path::new("/")), tool: "WebSearch".into() });
        }
    }
}

/// The turns as the provider should see them: the plain back and forth, or
/// one labelled transcript when a thread has more than two speakers.
fn conversation(turns: &[Message]) -> Vec<(&'static str, String)> {
    if turns.iter().any(|turn| !["user", "assistant"].contains(&turn.role.as_str())) {
        return vec![("user", build_prompt(turns))];
    }
    turns
        .iter()
        .filter(|turn| !turn.content.trim().is_empty())
        .map(|turn| (if turn.role == "user" { "user" } else { "assistant" }, turn.content.clone()))
        .collect()
}

fn parse_input(written: &str) -> Result<Value, String> {
    if written.trim().is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(written) {
        Ok(input) if input.is_object() => Ok(input),
        _ => Err("The input was not valid JSON. Call the tool again with a JSON object.".into()),
    }
}

/// What a service does not support, learned from its refusals.
#[derive(Default, Clone, Copy)]
struct Without {
    tools: bool,
    search: bool,
    encrypted_reasoning: bool,
    usage: bool,
}

impl Without {
    /// Gives up the feature a refusal is about. `false` when it is about
    /// something else.
    fn learn(&mut self, status: u16, detail: &str) -> bool {
        if status != 400 && status != 404 && status != 422 && status != 501 {
            return false;
        }
        let detail = detail.to_lowercase();
        let unsupported = ["support", "not allowed", "unknown", "unrecognized", "not permitted", "extra inputs", "invalid"]
            .iter()
            .any(|word| detail.contains(word));
        let feature = if detail.contains("encrypted") {
            &mut self.encrypted_reasoning
        } else if detail.contains("stream_options") {
            &mut self.usage
        } else if detail.contains("web_search") || detail.contains("hosted tool") {
            &mut self.search
        } else if ["tools", "tool use", "tool calling", "function calling"].iter().any(|word| detail.contains(word)) && detail.contains("support") {
            &mut self.tools
        } else {
            return false;
        };
        unsupported && !std::mem::replace(feature, true)
    }
}

const NO_TOOLS: &str = "\n\nThis model can't use tools. Whatever is said above about files, commands, the web, teammates, skills or accounts, you can do none of it in this reply: say so if it is needed, and answer with what you know.";

/// The conversation in the provider's own format, added to as it goes on.
/// What the model sent is kept exactly, including reasoning it needs back.
enum Thread {
    Claude(Box<claude::MessageCreateParams>),
    Responses(Vec<Value>),
    Chat(Vec<Value>),
}

impl Thread {
    fn start(endpoint: &Endpoint, job: &Job<'_, '_>, offered: &[Offered], search: bool) -> Result<Self, String> {
        let turns = conversation(job.turns);
        Ok(match endpoint.kind {
            Kind::Anthropic => {
                let messages: Vec<claude::MessageParam> = turns
                    .into_iter()
                    .map(|(role, text)| if role == "user" { claude::MessageParam::user(text) } else { claude::MessageParam::assistant(text) })
                    .collect();
                let mut params = claude::MessageCreateParams::new(endpoint.model.as_str(), messages, MAX_TOKENS)
                    .system(job.system)
                    .cache_control(claude::CacheControl::ephemeral());
                for tool in offered {
                    let schema = claude::ToolInputSchema::try_from(tool.schema.clone())
                        .map_err(|error| format!("The tool {} can't be offered: {error}", tool.name))?;
                    params = params.add_tool(claude::Tool::new(tool.name.as_str(), schema).description(tool.description.as_str()));
                }
                if search {
                    params = params.add_tool(claude::WebSearchTool20260318::new());
                }
                Thread::Claude(Box::new(params))
            }
            Kind::OpenAi => {
                Thread::Responses(turns.into_iter().map(|(role, text)| json!({ "role": role, "content": text })).collect())
            }
            Kind::Compatible => Thread::Chat(
                std::iter::once(("system", job.system.to_string()))
                    .chain(turns)
                    .map(|(role, text)| json!({ "role": role, "content": text }))
                    .collect(),
            ),
        })
    }

    fn add(&mut self, answers: Vec<Answer>) {
        match self {
            Thread::Claude(params) => {
                let results: Vec<claude::ToolResultBlockParam> = answers
                    .into_iter()
                    .map(|answer| claude::ToolResultBlockParam::new(answer.id).content(answer.text).is_error(answer.failed))
                    .collect();
                **params = params.as_ref().clone().add_message(claude::MessageParam::user(results));
            }
            Thread::Responses(input) => input.extend(
                answers
                    .into_iter()
                    .map(|answer| json!({ "type": "function_call_output", "call_id": answer.id, "output": answer.text })),
            ),
            Thread::Chat(messages) => messages.extend(
                answers
                    .into_iter()
                    .map(|answer| json!({ "role": "tool", "tool_call_id": answer.id, "content": answer.text })),
            ),
        }
    }
}

/// Sends a request, again after a short wait if the service is busy, and
/// returns the open stream.
async fn open_stream(endpoint: &Endpoint, path: &str, body: &Value) -> Result<Response, (u16, String)> {
    let client = endpoint.client().map_err(|error| (0, error))?;
    let mut attempt = 0;
    loop {
        let mut request = client.post(endpoint.address(path)).json(body);
        if !endpoint.key.is_empty() {
            request = request.bearer_auth(&endpoint.key);
        }
        let response = request.send().await.map_err(|error| (0, error.without_url().to_string()))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(1 << attempt);
        let body = response.text().await.unwrap_or_default();
        if attempt < RETRIES && wait <= 20 && (status.as_u16() == 429 || status.is_server_error()) && status.as_u16() != 501 {
            attempt += 1;
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }
        return Err((status.as_u16(), error_text(&body)));
    }
}

/// The message inside an error answer, whatever shape the service gives it.
fn error_text(body: &str) -> String {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return body.trim().to_string();
    };
    // Gemini wraps its answer in a list.
    let parsed = parsed.get(0).cloned().unwrap_or(parsed);
    ["/error/message", "/message", "/error", "/detail"]
        .iter()
        .find_map(|place| parsed.pointer(place).and_then(Value::as_str))
        .unwrap_or(body)
        .to_string()
}

async fn claude_turn(
    endpoint: &Endpoint,
    params: &mut Box<claude::MessageCreateParams>,
    writer: &mut Writer<'_>,
) -> Result<Turn, String> {
    use claude::{ContentBlock, StopReason};
    let client = endpoint.claude()?;
    let call_failed = |error: anthropic::CallError| match &error {
        anthropic::CallError::Api(refused) => endpoint.explain(refused.status().as_u16(), refused.message().unwrap_or_default()),
        _ => endpoint.unreachable(&error.to_string()),
    };
    let stream_failed = |error: anthropic::StreamError| match &error {
        anthropic::StreamError::Event(event) => endpoint.explain(0, event.message().unwrap_or_default()),
        _ => format!("The connection to {} broke off: {error}", endpoint.provider),
    };
    let mut stream = client.messages().create_stream(params.as_ref()).accumulate().await.map_err(call_failed)?;
    // Text with sources comes as several blocks in a row that belong to one
    // passage; only text after something else starts a new one.
    let mut after_text = false;
    while let Some(event) = stream.try_next().await.map_err(stream_failed)? {
        if let claude::MessageStreamEvent::ContentBlockStart(start) = &event {
            let is_text = matches!(start.content_block, claude::ContentBlockStartEventContentBlock::Text(_));
            writer.fresh |= is_text && !after_text;
            after_text = is_text;
        }
        if let Some(text) = event.text_delta() {
            writer.text(text);
        }
    }
    let mut reply = stream.final_message().await.map_err(stream_failed)?;

    let mut turn = Turn {
        prompt_tokens: (reply.usage.input_tokens
            + reply.usage.cache_creation_input_tokens.unwrap_or_default()
            + reply.usage.cache_read_input_tokens.unwrap_or_default()) as u32,
        completion_tokens: reply.usage.output_tokens as u32,
        ..Turn::default()
    };
    for block in &reply.content {
        match block {
            ContentBlock::ToolUse(call) => turn.calls.push(Call {
                id: call.id.clone(),
                name: call.name.clone(),
                input: if call.input.is_object() && call.input.get("INVALID_JSON").is_none() {
                    Ok(call.input.clone())
                } else {
                    Err("The input was not valid JSON. Call the tool again.".into())
                },
            }),
            ContentBlock::ServerToolUse(call) => {
                writer.searched(call.input.get("query").and_then(Value::as_str).unwrap_or_default());
            }
            _ => {}
        }
    }
    match &reply.stop_reason {
        Some(StopReason::ToolUse) => {}
        Some(StopReason::PauseTurn) => turn.paused = true,
        other => {
            // A call in a reply that was cut off may be incomplete.
            turn.calls.clear();
            turn.cut_short = match other {
                Some(StopReason::MaxTokens) => Some("The reply reached its length limit.".into()),
                Some(StopReason::Refusal) => Some(format!("{} declined to answer this request.", endpoint.model)),
                _ => None,
            };
        }
    }
    let container = reply.container.as_ref().map(|container| container.id.clone());
    // The API rejects empty text in a request.
    reply.content.retain(|block| !matches!(block, ContentBlock::Text(text) if text.text.is_empty()));
    if turn.paused || !turn.calls.is_empty() {
        let mut next = params.as_ref().clone().add_message(reply);
        if let Some(container) = container {
            next = next.container(container);
        }
        **params = next;
    }
    Ok(turn)
}

/// Reads a stream of JSON events until it ends or `on_event` says it is done.
async fn each_event(
    endpoint: &Endpoint,
    response: Response,
    mut on_event: impl FnMut(Value) -> Result<bool, String>,
) -> Result<(), String> {
    let mut reader = EventReader::default();
    let mut body = response.bytes_stream();
    let mut finished = false;
    while let Some(part) = body.next().await {
        let part = part.map_err(|error| format!("The connection to {} broke off: {}", endpoint.provider, error.without_url()))?;
        for data in reader.feed(&part) {
            if data.trim() == "[DONE]" {
                return Ok(());
            }
            let Ok(event) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            finished |= on_event(event)?;
        }
    }
    if finished {
        Ok(())
    } else {
        Err(format!("The connection to {} broke off before the reply was complete.", endpoint.provider))
    }
}

fn count(value: &Value, place: &str) -> u32 {
    value.pointer(place).and_then(Value::as_u64).unwrap_or_default() as u32
}

async fn responses_turn(
    endpoint: &Endpoint,
    system: &str,
    input: &mut Vec<Value>,
    offered: &[Offered],
    search: bool,
    without: &mut Without,
    writer: &mut Writer<'_>,
) -> Result<Turn, String> {
    let response = loop {
        let mut tools: Vec<Value> = Vec::new();
        if !without.tools {
            tools.extend(offered.iter().map(|tool| {
                json!({ "type": "function", "name": tool.name, "description": tool.description, "parameters": tool.schema, "strict": false })
            }));
            if search && !without.search {
                tools.push(json!({ "type": "web_search" }));
            }
        }
        let mut body = json!({
            "model": endpoint.model,
            "instructions": if without.tools { format!("{system}{NO_TOOLS}") } else { system.to_string() },
            "input": input,
            "stream": true,
            // Nothing is kept at the provider, so reasoning comes back here
            // in a sealed form and is returned with the next request.
            "store": false,
        });
        if !without.encrypted_reasoning {
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
        }
        match open_stream(endpoint, "responses", &body).await {
            Ok(response) => break response,
            Err((status, detail)) if without.learn(status, &detail) => continue,
            Err((0, problem)) => return Err(endpoint.unreachable(&problem)),
            Err((status, detail)) => return Err(endpoint.explain(status, &detail)),
        }
    };

    let mut turn = Turn::default();
    let mut items = Vec::new();
    each_event(endpoint, response, |event| {
        match event.get("type").and_then(Value::as_str).unwrap_or_default() {
            "response.output_item.added" => {
                writer.fresh |= event.pointer("/item/type").and_then(Value::as_str) == Some("message") && !writer.content.is_empty();
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                writer.text(event.get("delta").and_then(Value::as_str).unwrap_or_default());
            }
            "response.output_item.done" => {
                let item = event.get("item").cloned().unwrap_or(Value::Null);
                let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
                match field("type").as_str() {
                    "function_call" => turn.calls.push(Call {
                        id: field("call_id"),
                        name: field("name"),
                        input: parse_input(&field("arguments")),
                    }),
                    "web_search_call" => {
                        writer.searched(item.pointer("/action/query").and_then(Value::as_str).unwrap_or_default());
                    }
                    _ => {}
                }
                items.push(item);
            }
            kind @ ("response.completed" | "response.incomplete") => {
                turn.prompt_tokens = count(&event, "/response/usage/input_tokens");
                turn.completion_tokens = count(&event, "/response/usage/output_tokens");
                if kind == "response.incomplete" {
                    turn.calls.clear();
                    let reason = event.pointer("/response/incomplete_details/reason").and_then(Value::as_str).unwrap_or_default();
                    turn.cut_short = Some(if reason == "content_filter" {
                        format!("{} stopped this reply.", endpoint.provider)
                    } else {
                        "The reply reached its length limit.".into()
                    });
                }
                return Ok(true);
            }
            "response.failed" => {
                let detail = event.pointer("/response/error/message").and_then(Value::as_str).unwrap_or_default();
                return Err(endpoint.explain(0, detail));
            }
            "error" => {
                let detail = event.get("message").or(event.pointer("/error/message")).and_then(Value::as_str);
                return Err(endpoint.explain(0, detail.unwrap_or_default()));
            }
            _ => {}
        }
        Ok(false)
    })
    .await?;
    // Reasoning can only be handed back together with its sealed content.
    items.retain(|item| {
        item.get("type").and_then(Value::as_str) != Some("reasoning")
            || item.get("encrypted_content").and_then(Value::as_str).is_some_and(|sealed| !sealed.is_empty())
    });
    input.extend(items);
    Ok(turn)
}

async fn chat_turn(
    endpoint: &Endpoint,
    messages: &mut Vec<Value>,
    offered: &[Offered],
    without: &mut Without,
    writer: &mut Writer<'_>,
) -> Result<Turn, String> {
    let response = loop {
        let mut sent = messages.clone();
        let mut body = json!({ "model": endpoint.model, "stream": true });
        if without.tools {
            if let Some(Value::String(system)) = sent.first_mut().and_then(|first| first.get_mut("content")) {
                system.push_str(NO_TOOLS);
            }
        } else if !offered.is_empty() {
            body["tools"] = offered
                .iter()
                .map(|tool| {
                    json!({ "type": "function", "function": { "name": tool.name, "description": tool.description, "parameters": tool.schema } })
                })
                .collect();
        }
        if !without.usage {
            body["stream_options"] = json!({ "include_usage": true });
        }
        body["messages"] = Value::Array(sent);
        match open_stream(endpoint, "chat/completions", &body).await {
            Ok(response) => break response,
            Err((status, detail)) if without.learn(status, &detail) => continue,
            Err((0, problem)) => return Err(endpoint.unreachable(&problem)),
            Err((status, detail)) => return Err(endpoint.explain(status, &detail)),
        }
    };

    let mut turn = Turn::default();
    let (mut said, mut reasoning) = (String::new(), String::new());
    // Calls arrive in pieces, told apart by their place in the list.
    let mut calls: Vec<Map<String, Value>> = Vec::new();
    let mut written: Vec<String> = Vec::new();
    let mut places: Vec<u64> = Vec::new();
    writer.fresh = true;
    each_event(endpoint, response, |event| {
        if let Some(error) = event.get("error").filter(|error| !error.is_null()) {
            let detail = error.get("message").and_then(Value::as_str).or(error.as_str()).unwrap_or_default();
            return Err(endpoint.explain(0, detail));
        }
        if event.get("usage").is_some_and(Value::is_object) {
            turn.prompt_tokens = count(&event, "/usage/prompt_tokens");
            turn.completion_tokens = count(&event, "/usage/completion_tokens");
        }
        let Some(choice) = event.pointer("/choices/0") else {
            return Ok(false);
        };
        let delta = choice.get("delta").unwrap_or(&Value::Null);
        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            said.push_str(text);
            writer.text(text);
        }
        if let Some(text) = delta.get("reasoning_content").and_then(Value::as_str) {
            reasoning.push_str(text);
        }
        for piece in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            let id = piece.get("id").and_then(Value::as_str).filter(|id| !id.is_empty());
            let place = piece.get("index").and_then(Value::as_u64);
            // Some services give every call the same place, or none; a new
            // id then means a new call.
            let found = calls.iter().zip(&places).rposition(|(call, known)| match id {
                Some(id) => call.get("id").and_then(Value::as_str) == Some(id),
                None => place.is_none_or(|place| place == *known),
            });
            let at = found.unwrap_or_else(|| {
                let mut call = Map::new();
                call.insert("type".into(), json!("function"));
                calls.push(call);
                written.push(String::new());
                places.push(place.unwrap_or(places.len() as u64));
                calls.len() - 1
            });
            if let Some(id) = id {
                calls[at].insert("id".into(), json!(id));
            }
            // Gemini needs its signature back with the call.
            if let Some(extra) = piece.get("extra_content") {
                calls[at].insert("extra_content".into(), extra.clone());
            }
            if let Some(name) = piece.pointer("/function/name").and_then(Value::as_str).filter(|name| !name.is_empty()) {
                calls[at].insert("name".into(), json!(name));
            }
            match piece.pointer("/function/arguments") {
                Some(Value::String(text)) => written[at].push_str(text),
                Some(object @ Value::Object(_)) => written[at] = object.to_string(),
                _ => {}
            }
        }
        match choice.get("finish_reason").and_then(Value::as_str) {
            Some("length") => turn.cut_short = Some("The reply reached its length limit.".into()),
            Some("content_filter") => turn.cut_short = Some(format!("{} stopped this reply.", endpoint.provider)),
            Some(_) => {}
            None => return Ok(false),
        }
        Ok(true)
    })
    .await?;

    if turn.cut_short.is_some() {
        return Ok(turn);
    }
    let mut sent_calls = Vec::new();
    for (number, (mut call, written)) in calls.into_iter().zip(written).enumerate() {
        let name = call.remove("name").and_then(|name| name.as_str().map(str::to_string)).unwrap_or_default();
        let id = match call.get("id").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => format!("call_{}_{number}", messages.len()),
        };
        let input = parse_input(&written);
        let arguments = if input.is_ok() && !written.trim().is_empty() { written } else { "{}".to_string() };
        call.insert("id".into(), json!(id));
        call.insert("function".into(), json!({ "name": name, "arguments": arguments }));
        sent_calls.push(Value::Object(call));
        turn.calls.push(Call { id, name, input });
    }
    if !sent_calls.is_empty() {
        let mut message = json!({ "role": "assistant", "content": said, "tool_calls": sent_calls });
        if !reasoning.is_empty() {
            message["reasoning_content"] = json!(reasoning);
        }
        messages.push(message);
    }
    Ok(turn)
}

/// The tools for this reply, in the order the model sees them.
fn offer(job: &Job<'_, '_>, plugins: &Toolbox) -> Vec<Offered> {
    let mut offered: Vec<Offered> = job
        .host_tools
        .iter()
        .enumerate()
        .map(|(index, tool)| Offered {
            name: tool.name.to_string(),
            description: tool.description.clone(),
            schema: tool.input_schema.clone(),
            source: Source::Host(index),
        })
        .collect();
    if job.in_workspace {
        offered.extend(files::TOOLS.iter().enumerate().map(|(index, tool)| Offered {
            name: tool.name.to_string(),
            description: tool.description.to_string(),
            schema: (tool.schema)(),
            source: Source::File(index),
        }));
    }
    if job.web {
        offered.push(Offered {
            name: "WebFetch".into(),
            description: "Read a public web page as text. It needs the full address.".into(),
            schema: json!({
                "type": "object",
                "properties": { "url": { "type": "string", "description": "The full address, starting with https://." } },
                "required": ["url"]
            }),
            source: Source::Web,
        });
    }
    offered.extend(plugins.tools.iter().enumerate().map(|(index, tool)| Offered {
        name: tool.name.clone(),
        description: tool.description.clone(),
        schema: tool.schema.clone(),
        source: Source::Plugin(index),
    }));
    offered
}

/// Does one tool call: asks first where that is needed, then shows in the
/// thread what was done.
async fn perform(job: &Job<'_, '_>, plugins: &Toolbox, offered: &[Offered], call: &Call) -> Result<String, String> {
    let input = call.input.as_ref().map_err(Clone::clone)?;
    let tool = offered
        .iter()
        .find(|tool| tool.name == call.name)
        .ok_or_else(|| format!("There is no tool named {}.", call.name))?;
    let show = |name: &str, summary: String| {
        if let Some(hooks) = job.workspace {
            (hooks.on_tool)(ToolUse { tool: name.to_string(), summary });
        }
    };
    // Without anyone to ask, the answer is no.
    let allowed = |question: ToolRequest| async move {
        match job.workspace {
            Some(hooks) => (hooks.approve)(question).await,
            None => false,
        }
    };
    match tool.source {
        // The app's own tools say in the thread what they did.
        Source::Host(index) => {
            let host = &job.host_tools[index];
            if let Some(describe) = host.approval {
                let name = format!("mcp__{HOST_SERVER}__{}", host.name);
                let (summary, detail) = describe(host.name, input);
                if !allowed(ToolRequest { tool: name.clone(), summary: summary.clone(), detail }).await {
                    show(&name, format!("Not allowed: {summary}"));
                    return Err(DECLINED.into());
                }
            }
            (host.call)(input.clone()).await
        }
        Source::File(index) => {
            let file = &files::TOOLS[index];
            let summary = describe_use(file.name, input, job.cwd);
            if file.asks && !allowed(describe_request(file.name, input, job.cwd)).await {
                show(file.name, format!("Not allowed: {summary}"));
                return Err(DECLINED.into());
            }
            let result = files::call(job.cwd, file.name, input).await;
            // A command that failed still ran.
            show(file.name, if result.is_ok() || file.name == "Bash" { summary } else { format!("Did not work: {summary}") });
            result
        }
        Source::Web => {
            show("WebFetch", describe_use("WebFetch", input, job.cwd));
            let page = web::read_page(input.get("url").and_then(Value::as_str).unwrap_or_default()).await?;
            Ok(match page.char_indices().nth(MAX_PAGE_CHARS) {
                Some((end, _)) => format!("{}\n[Cut here: the rest of the page is not shown.]", &page[..end]),
                None => page,
            })
        }
        Source::Plugin(index) => {
            let plugin = &plugins.tools[index];
            let summary = describe_use(&plugin.full_name, input, job.cwd);
            if plugin.asks && !allowed(describe_request(&plugin.full_name, input, job.cwd)).await {
                show(&plugin.full_name, format!("Not allowed: {summary}"));
                return Err(DECLINED.into());
            }
            show(&plugin.full_name, summary);
            plugins.call(plugin, input).await
        }
    }
}

/// Makes a reply. When stopped, returns what was written until then.
pub async fn run(
    endpoint: &Endpoint,
    job: Job<'_, '_>,
    on_chunk: &(dyn Fn(String) + Sync),
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<ClaudeOutcome, String> {
    std::fs::create_dir_all(job.cwd).map_err(|error| error.to_string())?;
    let started = Instant::now();
    let mut writer = Writer { content: String::new(), fresh: false, on_chunk, hooks: job.workspace };
    let (mut prompt_tokens, mut completion_tokens) = (0, 0);
    let outcome = tokio::select! {
        outcome = converse(endpoint, &job, &mut writer, &mut prompt_tokens, &mut completion_tokens) => outcome,
        _ = until_cancelled(is_cancelled) => Ok(()),
    };
    outcome?;
    if completion_tokens == 0 {
        completion_tokens = writer.content.split_whitespace().count() as u32;
    }
    Ok(ClaudeOutcome {
        tokens_per_second: completion_tokens as f64 / started.elapsed().as_secs_f64().max(0.001),
        content: writer.content,
        prompt_tokens,
        completion_tokens,
    })
}

async fn converse(
    endpoint: &Endpoint,
    job: &Job<'_, '_>,
    writer: &mut Writer<'_>,
    prompt_tokens: &mut u32,
    completion_tokens: &mut u32,
) -> Result<(), String> {
    let plugins = match job.plugins {
        Some(set) => Toolbox::connect(set, job.cwd).await,
        None => Toolbox::default(),
    };
    if let Some(hooks) = job.workspace {
        for problem in &plugins.problems {
            (hooks.on_tool)(ToolUse { tool: "Plugin".into(), summary: problem.clone() });
        }
    }
    let offered = offer(job, &plugins);
    let search = job.web && endpoint.can_search();
    let mut thread = Thread::start(endpoint, job, &offered, search)?;
    let mut without = Without::default();
    for _ in 0..MAX_STEPS {
        let turn = match &mut thread {
            Thread::Claude(params) => claude_turn(endpoint, params, writer).await?,
            Thread::Responses(input) => {
                responses_turn(endpoint, job.system, input, &offered, search, &mut without, writer).await?
            }
            Thread::Chat(messages) => chat_turn(endpoint, messages, &offered, &mut without, writer).await?,
        };
        *prompt_tokens += turn.prompt_tokens;
        *completion_tokens += turn.completion_tokens;
        if let Some(reason) = turn.cut_short {
            if writer.content.trim().is_empty() {
                return Err(reason);
            }
            writer.fresh = true;
            writer.text(&format!("*{reason}*"));
            return Ok(());
        }
        if turn.calls.is_empty() && !turn.paused {
            return Ok(());
        }
        writer.fresh = true;
        if turn.calls.is_empty() {
            continue;
        }
        // One after another, so two questions never wait at the same time.
        let mut answers = Vec::new();
        for call in &turn.calls {
            let result = perform(job, &plugins, &offered, call).await;
            let failed = result.is_err();
            let text = result.unwrap_or_else(|message| message);
            answers.push(Answer { id: call.id.clone(), text: if text.is_empty() { "[Nothing.]".into() } else { text }, failed });
        }
        thread.add(answers);
    }
    writer.fresh = true;
    writer.text(&format!("*Stopped here after {MAX_STEPS} steps. Say \"continue\" to go on.*"));
    Ok(())
}

/// The names of the models a provider offers this key.
pub async fn list_models(endpoint: &Endpoint) -> Result<Vec<String>, String> {
    if endpoint.kind == Kind::Anthropic {
        let page = endpoint.claude()?.models().list(anthropic::types::models::ModelListParams::new().limit(1000)).await;
        return match page {
            Ok(page) => Ok(page.data.iter().map(|model| model.id.clone()).collect()),
            Err(anthropic::CallError::Api(refused)) => {
                Err(endpoint.explain(refused.status().as_u16(), refused.message().unwrap_or_default()))
            }
            Err(error) => Err(endpoint.unreachable(&error.to_string())),
        };
    }
    let mut request = endpoint.client()?.get(endpoint.address("models")).timeout(Duration::from_secs(20));
    if !endpoint.key.is_empty() {
        request = request.bearer_auth(&endpoint.key);
    }
    let response = request.send().await.map_err(|error| endpoint.unreachable(&error.without_url().to_string()))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(endpoint.explain(status.as_u16(), &error_text(&body)));
    }
    let parsed: Value = serde_json::from_str(&body).map_err(|_| format!("{} did not send a list of models.", endpoint.provider))?;
    // Most answer {"data": [...]}, a few just the list.
    let listed = parsed.get("data").unwrap_or(&parsed).as_array().cloned().unwrap_or_default();
    let mut models: Vec<String> = listed
        .iter()
        .filter_map(|model| model.get("id").and_then(Value::as_str))
        .map(|id| id.trim_start_matches("models/").to_string())
        .filter(|id| writes_text(id))
        .collect();
    models.sort();
    models.dedup();
    Ok(models)
}

/// Leaves out models that make pictures, sound or number lists.
fn writes_text(model: &str) -> bool {
    let model = model.to_lowercase();
    ![
        "embed", "whisper", "tts", "dall-e", "image", "moderation", "audio", "realtime", "transcribe", "sora", "rerank", "veo",
        "imagen",
    ]
    .iter()
    .any(|other| model.contains(other))
}

#[cfg(test)]
#[path = "llm_tests.rs"]
mod tests;
