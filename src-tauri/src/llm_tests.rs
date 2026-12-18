//! The loop against a scripted provider: real requests over a real socket,
//! with the answers written out as each service sends them.

use super::*;
use crate::agents::turn;
use futures_util::future::BoxFuture;
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Provider {
    url: String,
    /// Each request: its first line and headers, and its body.
    seen: Arc<Mutex<Vec<(String, Value)>>>,
}

/// Answers one request after another with the given status and body.
async fn provider(answers: Vec<(u16, String)>) -> Provider {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        for (status, answer) in answers {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut received = Vec::new();
            let (head, length) = loop {
                let mut part = [0; 4096];
                let read = socket.read(&mut part).await.unwrap();
                received.extend_from_slice(&part[..read]);
                if let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&received[..end]).to_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .and_then(|length| length.parse().ok())
                        .unwrap_or(0);
                    received.drain(..end + 4);
                    break (head, length);
                }
            };
            while received.len() < length {
                let mut part = [0; 4096];
                let read = socket.read(&mut part).await.unwrap();
                received.extend_from_slice(&part[..read]);
            }
            log.lock().unwrap().push((head, serde_json::from_slice(&received).unwrap_or(Value::Null)));
            let kind = if answer.starts_with("event:") || answer.starts_with("data:") { "text/event-stream" } else { "application/json" };
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    Provider { url, seen }
}

impl Provider {
    fn endpoint(&self, kind: Kind) -> Endpoint {
        Endpoint { kind, provider: "Test".into(), base_url: self.url.clone(), key: "sk-secret".into(), model: "model-1".into() }
    }

    fn body(&self, index: usize) -> Value {
        self.seen.lock().unwrap()[index].1.clone()
    }

    fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

fn events(list: &[Value]) -> String {
    list.iter()
        .map(|event| match event.get("type").and_then(Value::as_str) {
            Some(kind) => format!("event: {kind}\ndata: {event}\n\n"),
            None => format!("data: {event}\n\n"),
        })
        .collect()
}

struct Outcome {
    result: Result<ClaudeOutcome, String>,
    shown: Vec<String>,
    asked: Vec<String>,
    streamed: String,
}

/// Runs one reply in a fresh workspace that holds `plan.txt`.
async fn reply(endpoint: &Endpoint, allow: bool) -> Outcome {
    let folder = std::env::temp_dir().join(format!("aeris-llm-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("plan.txt"), "Teach networks").unwrap();
    let (shown, asked, streamed) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()), Mutex::new(String::new()));
    let on_tool = |used: ToolUse| shown.lock().unwrap().push(used.summary);
    let approve = |question: ToolRequest| -> BoxFuture<'static, bool> {
        asked.lock().unwrap().push(question.summary);
        Box::pin(async move { allow })
    };
    let hooks = WorkspaceHooks { on_tool: &on_tool, approve: &approve };
    let result = run(
        endpoint,
        Job {
            system: "You are Aeris.",
            turns: &[turn("user", "Hi".into()), turn("assistant", "Hello".into()), turn("user", "What is the plan?".into())],
            web: true,
            cwd: &folder,
            workspace: Some(&hooks),
            in_workspace: true,
            plugins: None,
            host_tools: &[],
        },
        &|chunk| streamed.lock().unwrap().push_str(&chunk),
        &|| false,
    )
    .await;
    let _ = std::fs::remove_dir_all(&folder);
    Outcome {
        result,
        shown: shown.into_inner().unwrap(),
        asked: asked.into_inner().unwrap(),
        streamed: streamed.into_inner().unwrap(),
    }
}

fn chat(delta: Value, finish: Value) -> Value {
    json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] })
}

fn chat_text(text: &str) -> String {
    events(&[chat(json!({ "content": text }), Value::Null), chat(json!({}), json!("stop"))]) + "data: [DONE]\n\n"
}

#[tokio::test]
async fn a_compatible_model_reads_a_file_and_answers() {
    let asks = events(&[
        chat(json!({ "role": "assistant", "content": "Let me look.", "reasoning_content": "Hmm" }), Value::Null),
        chat(json!({ "tool_calls": [{ "index": 0, "id": "c1", "extra_content": { "google": { "thought_signature": "S" } }, "function": { "name": "Read", "arguments": "{\"file_" } }] }), Value::Null),
        chat(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "path\":\"plan.txt\"}" } }] }), Value::Null),
        chat(json!({}), json!("tool_calls")),
        json!({ "choices": [], "usage": { "prompt_tokens": 10, "completion_tokens": 4 } }),
    ]);
    let provider = provider(vec![(200, asks), (200, chat_text("Networks."))]).await;
    let outcome = reply(&provider.endpoint(Kind::Compatible), true).await;
    let result = outcome.result.unwrap();
    assert_eq!(result.content, "Let me look.\n\nNetworks.");
    assert_eq!(outcome.streamed, result.content);
    assert_eq!((result.prompt_tokens, result.completion_tokens), (10, 4));
    assert_eq!(outcome.shown, ["Read plan.txt"]);
    assert!(outcome.asked.is_empty());

    let first = provider.body(0);
    assert_eq!(first["messages"][0], json!({ "role": "system", "content": "You are Aeris." }));
    assert_eq!(first["messages"].as_array().unwrap().len(), 4);
    let second = provider.body(1);
    let called = &second["messages"][4];
    assert_eq!(called["tool_calls"][0]["function"], json!({ "name": "Read", "arguments": "{\"file_path\":\"plan.txt\"}" }));
    assert_eq!(called["tool_calls"][0]["extra_content"]["google"]["thought_signature"], "S");
    assert_eq!(called["reasoning_content"], "Hmm");
    assert_eq!(second["messages"][5], json!({ "role": "tool", "tool_call_id": "c1", "content": "Teach networks" }));
    assert!(provider.seen.lock().unwrap()[0].0.contains("authorization: bearer sk-secret"));
}

#[tokio::test]
async fn several_calls_without_places_stay_apart_and_bad_input_is_sent_back() {
    let asks = events(&[
        chat(json!({ "tool_calls": [
            { "id": "a", "function": { "name": "Read", "arguments": "{\"file_path\":\"plan.txt\"}" } },
            { "id": "b", "function": { "name": "Read", "arguments": "{oops" } },
            { "id": "c", "function": { "name": "Fly", "arguments": "" } },
        ] }), json!("tool_calls")),
    ]);
    let provider = provider(vec![(200, asks), (200, chat_text("Done."))]).await;
    reply(&provider.endpoint(Kind::Compatible), true).await.result.unwrap();
    let second = provider.body(1);
    let results: Vec<&str> = second["messages"].as_array().unwrap()[5..].iter().filter_map(|message| message["content"].as_str()).collect();
    assert_eq!(results[0], "Teach networks");
    assert!(results[1].contains("not valid JSON"));
    assert_eq!(results[2], "There is no tool named Fly.");
}

#[tokio::test]
async fn nothing_is_written_or_run_when_the_user_says_no() {
    let asks = events(&[
        chat(json!({ "tool_calls": [
            { "index": 0, "id": "a", "function": { "name": "Bash", "arguments": "{\"command\":\"touch made\"}" } },
            { "index": 1, "id": "b", "function": { "name": "Write", "arguments": "{\"file_path\":\"x.txt\",\"content\":\"x\"}" } },
        ] }), json!("tool_calls")),
    ]);
    let provider = provider(vec![(200, asks), (200, chat_text("OK."))]).await;
    let outcome = reply(&provider.endpoint(Kind::Compatible), false).await;
    assert_eq!(outcome.asked, ["Run a command", "Write the file x.txt"]);
    assert_eq!(outcome.shown, ["Not allowed: Ran `touch made`", "Not allowed: Wrote x.txt"]);
    assert_eq!(provider.body(1)["messages"][5]["content"], DECLINED);
}

#[tokio::test]
async fn a_model_without_tools_still_answers() {
    let refusal = json!({ "error": { "message": "registry.ollama.ai/library/tiny does not support tools" } }).to_string();
    let provider = provider(vec![(400, refusal), (200, chat_text("Hi."))]).await;
    assert_eq!(reply(&provider.endpoint(Kind::Compatible), true).await.result.unwrap().content, "Hi.");
    let second = provider.body(1);
    assert!(second.get("tools").is_none());
    assert!(second["messages"][0]["content"].as_str().unwrap().contains("can't use tools"));
}

#[tokio::test]
async fn openai_gets_its_reasoning_back_with_the_result() {
    let reasoning = json!({ "type": "reasoning", "id": "r1", "summary": [], "encrypted_content": "sealed" });
    let call = json!({ "type": "function_call", "id": "f1", "call_id": "c1", "name": "Read", "arguments": "{\"file_path\":\"plan.txt\"}" });
    let asks = events(&[
        json!({ "type": "response.output_item.done", "item": reasoning }),
        json!({ "type": "response.output_item.done", "item": call }),
        json!({ "type": "response.completed", "response": { "usage": { "input_tokens": 7, "output_tokens": 3 } } }),
    ]);
    let says = events(&[
        json!({ "type": "response.output_item.added", "item": { "type": "message" } }),
        json!({ "type": "response.output_text.delta", "delta": "Networks." }),
        json!({ "type": "response.completed", "response": { "usage": { "input_tokens": 9, "output_tokens": 2 } } }),
    ]);
    let refusal = json!({ "error": { "message": "Encrypted content is not supported with this model." } }).to_string();
    let provider = provider(vec![(400, refusal), (200, asks), (200, says)]).await;
    let result = reply(&provider.endpoint(Kind::OpenAi), true).await.result.unwrap();
    assert_eq!((result.content.as_str(), result.prompt_tokens, result.completion_tokens), ("Networks.", 16, 5));
    let (first, second, third) = (provider.body(0), provider.body(1), provider.body(2));
    assert_eq!((&first["store"], &first["instructions"]), (&json!(false), &json!("You are Aeris.")));
    assert!(first.get("include").is_some() && second.get("include").is_none());
    let input = third["input"].as_array().unwrap();
    assert_eq!(&input[3..5], [reasoning, call]);
    assert_eq!(input[5], json!({ "type": "function_call_output", "call_id": "c1", "output": "Teach networks" }));
}

fn claude_message(blocks: &[(Value, Value)], stop: &str) -> String {
    let mut list = vec![json!({ "type": "message_start", "message": {
        "id": "m", "type": "message", "role": "assistant", "model": "model-1", "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": { "input_tokens": 5, "output_tokens": 1, "cache_read_input_tokens": 20 }
    } })];
    for (index, (block, delta)) in blocks.iter().enumerate() {
        list.push(json!({ "type": "content_block_start", "index": index, "content_block": block }));
        for part in delta.as_array().unwrap() {
            list.push(json!({ "type": "content_block_delta", "index": index, "delta": part }));
        }
        list.push(json!({ "type": "content_block_stop", "index": index }));
    }
    list.push(json!({ "type": "message_delta", "delta": { "stop_reason": stop, "stop_sequence": null }, "usage": { "output_tokens": 8 } }));
    list.push(json!({ "type": "message_stop" }));
    events(&list)
}

fn claude_text(text: &str) -> (Value, Value) {
    (json!({ "type": "text", "text": "" }), json!([{ "type": "text_delta", "text": text }]))
}

#[tokio::test]
async fn claude_gets_its_thinking_back_with_the_result() {
    let asks = claude_message(
        &[
            (json!({ "type": "thinking", "thinking": "", "signature": "" }), json!([{ "type": "signature_delta", "signature": "signed" }])),
            claude_text("Let me look."),
            (
                json!({ "type": "tool_use", "id": "t1", "name": "Read", "input": {} }),
                json!([{ "type": "input_json_delta", "partial_json": "{\"file_path\":" }, { "type": "input_json_delta", "partial_json": "\"plan.txt\"}" }]),
            ),
        ],
        "tool_use",
    );
    let says = claude_message(&[claude_text("It is "), claude_text("networks.")], "end_turn");
    let provider = provider(vec![(200, asks), (200, says)]).await;
    let outcome = reply(&provider.endpoint(Kind::Anthropic), true).await;
    let result = outcome.result.unwrap();
    assert_eq!(result.content, "Let me look.\n\nIt is networks.");
    assert_eq!((result.prompt_tokens, result.completion_tokens), (50, 16));
    assert_eq!(outcome.shown, ["Read plan.txt"]);
    let (first, second) = (provider.body(0), provider.body(1));
    assert!(first.get("temperature").is_none() && first.get("thinking").is_none());
    let sent = second["messages"].as_array().unwrap();
    assert_eq!(sent[3]["content"][0]["signature"], "signed");
    assert_eq!(sent[3]["content"][2]["input"], json!({ "file_path": "plan.txt" }));
    assert_eq!((&sent[4]["content"][0]["tool_use_id"], &sent[4]["content"][0]["is_error"]), (&json!("t1"), &json!(false)));
    assert!(provider.seen.lock().unwrap()[0].0.starts_with("post /v1/messages "));
}

#[tokio::test]
async fn a_claude_refusal_is_said_plainly() {
    let provider = provider(vec![(200, claude_message(&[], "refusal"))]).await;
    let error = reply(&provider.endpoint(Kind::Anthropic), true).await.result.err().unwrap();
    assert_eq!(error, "model-1 declined to answer this request.");
}

#[tokio::test]
async fn a_wrong_key_is_explained_without_repeating_it() {
    for kind in [Kind::Anthropic, Kind::OpenAi, Kind::Compatible] {
        let body = json!({ "type": "error", "error": { "type": "authentication_error", "message": "bad key" } }).to_string();
        let provider = provider(vec![(401, body)]).await;
        let error = reply(&provider.endpoint(kind), true).await.result.err().unwrap();
        assert!(error.contains("did not accept the API key") && !error.contains("sk-secret"), "{error}");
        assert_eq!(provider.requests(), 1);
    }
}

#[tokio::test]
async fn a_reply_that_breaks_off_is_not_taken_as_complete() {
    let provider = provider(vec![(200, events(&[chat(json!({ "content": "Half" }), Value::Null)]))]).await;
    let error = reply(&provider.endpoint(Kind::Compatible), true).await.result.err().unwrap();
    assert!(error.contains("broke off"), "{error}");
}

#[tokio::test]
async fn stopping_keeps_what_was_written() {
    // Nothing answers the second request, so only stopping ends it.
    let asks = events(&[
        chat(json!({ "content": "Started." }), Value::Null),
        chat(json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "WebFetch", "arguments": "{\"url\":\"http://localhost\"}" } }] }), json!("tool_calls")),
    ]);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let stopped = Arc::new(Mutex::new(false));
    let stop = stopped.clone();
    tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let mut part = [0; 65536];
        let _ = first.read(&mut part).await;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{asks}", asks.len());
        first.write_all(head.as_bytes()).await.unwrap();
        let _second = listener.accept().await.unwrap();
        *stop.lock().unwrap() = true;
        std::future::pending::<()>().await;
    });
    let endpoint = Endpoint { kind: Kind::Compatible, provider: "Test".into(), base_url: url, key: String::new(), model: "m".into() };
    let job = Job {
        system: "",
        turns: &[turn("user", "Go".into())],
        web: true,
        cwd: &std::env::temp_dir(),
        workspace: None,
        in_workspace: false,
        plugins: None,
        host_tools: &[],
    };
    let result = run(&endpoint, job, &|_| {}, &|| *stopped.lock().unwrap()).await.unwrap();
    assert_eq!(result.content, "Started.");
}

#[tokio::test]
async fn lists_only_models_that_write() {
    let listed = json!({ "data": [{ "id": "models/gemini-x" }, { "id": "text-embedding-3" }, { "id": "gpt-x" }, { "id": "whisper-1" }] }).to_string();
    let provider = provider(vec![(200, listed)]).await;
    assert_eq!(list_models(&provider.endpoint(Kind::Compatible)).await.unwrap(), ["gemini-x", "gpt-x"]);
}

#[test]
fn events_survive_being_cut_anywhere() {
    let stream = "data: {\"a\":\"සිංහල\"}\r\n\r\n: note\ndata: one\ndata: two\n\n";
    for size in 1..8 {
        let mut reader = EventReader::default();
        let found: Vec<String> = stream.as_bytes().chunks(size).flat_map(|part| reader.feed(part)).collect();
        assert_eq!(found, ["{\"a\":\"සිංහල\"}", "one\ntwo"]);
    }
}

#[test]
fn a_group_thread_becomes_one_labelled_transcript() {
    let turns = [turn("Rohan", "Hi all".into()), turn("Guru", "Hello".into()), turn("user", "Your turn".into())];
    let sent = conversation(&turns);
    assert_eq!((sent.len(), sent[0].0), (1, "user"));
    assert!(sent[0].1.contains("<message role=\"Guru\">"));
}

#[test]
fn only_the_providers_own_addresses_search_the_web() {
    let endpoint = |kind, base: &str, model: &str| Endpoint {
        kind,
        provider: String::new(),
        base_url: base.into(),
        key: String::new(),
        model: model.into(),
    };
    assert!(endpoint(Kind::Anthropic, "https://api.anthropic.com", "claude-opus-5-5").can_search());
    assert!(!endpoint(Kind::Anthropic, "https://api.anthropic.com", "claude-haiku-4-5").can_search());
    assert!(!endpoint(Kind::Anthropic, "https://proxy.example.com", "claude-opus-5-5").can_search());
    assert!(endpoint(Kind::OpenAi, "https://api.openai.com/v1", "any").can_search());
    assert!(!endpoint(Kind::Compatible, "https://api.openai.com/v1", "any").can_search());
}
