//! The app's side of Aeris Core: keeps teammates, threads and skills in step
//! with it, brings the team's shared memory into replies, and reports what
//! teammates did to its audit log. Core is a separate program that is not
//! part of this source code: this app can start it on this Mac when it is
//! installed, or connect to one on any server. Without one, everything stays
//! in this Mac's own database.
//!
//! Never sent: account sign-ins, model keys, plugins and their secrets, files
//! in the workspace, and what a teammate may do on this Mac.

use crate::{
    claude_code::search_path,
    database::{now_ms, DatabaseState, AERIS_BOT_ID},
    secrets, web,
};
use reqwest::{redirect, Client, Method};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, env, path::PathBuf, process::Stdio, sync::Mutex, time::Duration};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
};
use uuid::Uuid;

const KEY: &str = "core";
const TOKEN: &str = "core-token";
/// The file in its data folder where Core leaves the first token.
const TOKEN_FILE: &str = "admin-token";
const PROGRAM: &str = "aeris-core";
const PORT: u16 = 4700;
const BATCH: usize = 200;
const BATCH_BYTES: usize = 4_000_000;
/// Bigger than this and Core would refuse it.
const MAX_RECORD_BYTES: usize = 900_000;
const MAX_MEMORY_CHARS: usize = 6_000;
const MAX_EVENTS: i64 = 20_000;
const SYNC_EVERY: Duration = Duration::from_secs(120);
/// A message this new may still be getting its notes saved.
const SETTLING_MS: i64 = 3_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Link {
    /// Empty when not connected, `here` when this app runs Core, or `server`.
    mode: String,
    url: String,
    /// Run here, but also answer other devices on the network.
    network: bool,
    /// Which database and member this Mac last synced with.
    identity: String,
    since: i64,
    member: String,
    role: String,
    version: String,
    last_sync: i64,
    last_error: String,
}

/// The Core this app started, and the one sync allowed at a time.
#[derive(Default)]
pub struct CoreState {
    running: Mutex<Option<Child>>,
    syncing: tokio::sync::Mutex<()>,
}

fn text(error: impl ToString) -> String {
    error.to_string()
}

fn load(database: &DatabaseState) -> Link {
    let Ok(connection) = database.0.lock() else {
        return Link::default();
    };
    connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |row| row.get::<_, String>(0))
        .ok()
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default()
}

fn save(database: &DatabaseState, link: &Link) -> Result<(), String> {
    let value = serde_json::to_string(link).map_err(text)?;
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    connection
        .execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            [KEY, &value],
        )
        .map(|_| ())
        .map_err(text)
}

/// A connection to Core with this member's token.
#[derive(Clone)]
struct Remote {
    client: Client,
    url: String,
    token: String,
}

impl Remote {
    fn new(url: &str, token: &str) -> Result<Self, String> {
        Ok(Self {
            client: Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(60))
                // The token must not travel on to somewhere else.
                .redirect(redirect::Policy::none())
                .build()
                .map_err(text)?,
            url: url.trim().trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
        })
    }

    async fn call<T: DeserializeOwned>(&self, method: Method, path: &str, body: Option<Value>) -> Result<T, String> {
        let mut request = self.client.request(method, format!("{}{path}", self.url)).bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|_| format!("Could not reach Aeris Core at {}. Is it running?", self.url))?;
        let status = response.status();
        if status.as_u16() == 401 {
            return Err("Aeris Core did not accept the access token.".into());
        }
        let body: Value = response
            .json()
            .await
            .map_err(|_| format!("{} answered, but not like Aeris Core.", self.url))?;
        if !status.is_success() {
            return Err(body.get("error").and_then(Value::as_str).unwrap_or("Aeris Core refused the request.").to_string());
        }
        serde_json::from_value(body).map_err(|_| format!("{} answered, but not like Aeris Core.", self.url))
    }
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(text)?.join("core"))
}

fn remote(app: &AppHandle, link: &Link) -> Result<Option<Remote>, String> {
    match link.mode.as_str() {
        "here" => {
            let token = std::fs::read_to_string(data_dir(app)?.join(TOKEN_FILE))
                .map_err(|_| "The access token for Aeris Core on this Mac is missing.".to_string())?;
            Remote::new(&format!("http://127.0.0.1:{PORT}"), &token).map(Some)
        }
        "server" => {
            let token = secrets::load(TOKEN)?.ok_or("The access token for Aeris Core is not on this Mac. Connect again.")?;
            Remote::new(&link.url, &token).map(Some)
        }
        _ => Ok(None),
    }
}

// ---- What is kept in step ----

#[derive(Serialize, Deserialize)]
struct BotData {
    name: String,
    title: String,
    description: String,
    instructions: String,
    memory: String,
    memory_enabled: bool,
    created_at: i64,
}

#[derive(Serialize, Deserialize)]
struct SkillData {
    name: String,
    description: String,
    instructions: String,
    created_at: i64,
}

#[derive(Serialize, Deserialize)]
struct ThreadData {
    title: String,
    bot_id: String,
    members: String,
    created_at: i64,
    updated_at: i64,
    prompt_tokens: u32,
    completion_tokens: u32,
}

#[derive(Serialize, Deserialize)]
struct MessageData {
    chat_id: String,
    role: String,
    content: String,
    created_at: i64,
    bot_id: String,
    /// `(agent, notes)` in order.
    steps: Vec<(String, String)>,
}

#[derive(Debug, Clone, Deserialize)]
struct Incoming {
    kind: String,
    id: String,
    seq: i64,
    deleted: bool,
    data: Value,
}

#[derive(Debug, Deserialize)]
struct Accepted {
    kind: String,
    id: String,
    seq: i64,
}

#[derive(Debug, Deserialize)]
struct SyncAnswer {
    seq: i64,
    more: bool,
    accepted: Vec<Accepted>,
    changes: Vec<Incoming>,
}

struct Outgoing {
    kind: &'static str,
    id: String,
    base: i64,
    /// `None` when it was deleted here.
    data: Option<String>,
    hash: String,
}

fn hash(data: &str) -> String {
    Sha256::digest(data.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Every record of one kind on this Mac, as `(id, data)`.
fn local_records(connection: &Connection, kind: &str) -> Result<Vec<(String, String)>, String> {
    let query = match kind {
        "bot" => "SELECT id, name, title, description, instructions, memory, memory_enabled, created_at FROM bots",
        "skill" => "SELECT id, name, description, instructions, created_at FROM skills",
        // Every device opens with an empty thread for each teammate; those
        // are worth sending only once something is in them.
        _ => {
            "SELECT id, title, bot_id, members, created_at, updated_at, prompt_tokens, completion_tokens FROM chats
             WHERE EXISTS (SELECT 1 FROM messages WHERE chat_id = chats.id)
                OR EXISTS (SELECT 1 FROM core_sync WHERE kind = 'thread' AND id = chats.id)
                OR members != ''"
        }
    };
    let mut statement = connection.prepare(query).map_err(text)?;
    let rows = statement
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let data = match kind {
                "bot" => serde_json::to_string(&BotData {
                    name: row.get(1)?,
                    title: row.get(2)?,
                    description: row.get(3)?,
                    instructions: row.get(4)?,
                    memory: row.get(5)?,
                    memory_enabled: row.get(6)?,
                    created_at: row.get(7)?,
                }),
                "skill" => serde_json::to_string(&SkillData {
                    name: row.get(1)?,
                    description: row.get(2)?,
                    instructions: row.get(3)?,
                    created_at: row.get(4)?,
                }),
                _ => serde_json::to_string(&ThreadData {
                    title: row.get(1)?,
                    bot_id: row.get(2)?,
                    members: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                    prompt_tokens: row.get(6)?,
                    completion_tokens: row.get(7)?,
                }),
            };
            Ok((id, data.unwrap_or_default()))
        })
        .map_err(text)?;
    rows.collect::<Result<_, _>>().map_err(text)
}

/// Messages Core has not seen. They never change once written.
fn new_messages(connection: &Connection, before: i64) -> Result<Vec<(String, String)>, String> {
    let mut statement = connection
        .prepare(
            "SELECT id, chat_id, role, content, created_at, bot_id FROM messages m
             WHERE created_at < ?1 AND NOT EXISTS (SELECT 1 FROM core_sync WHERE kind = 'message' AND id = m.id)
             ORDER BY created_at, rowid",
        )
        .map_err(text)?;
    let mut steps = connection
        .prepare("SELECT agent, content FROM agent_steps WHERE message_id = ?1 ORDER BY position")
        .map_err(text)?;
    let rows = statement
        .query_map([before], |row| {
            let id: String = row.get(0)?;
            let message = MessageData {
                chat_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
                bot_id: row.get(5)?,
                steps: steps.query_map([&id], |step| Ok((step.get(0)?, step.get(1)?)))?.collect::<Result<_, _>>()?,
            };
            Ok((id, serde_json::to_string(&message).unwrap_or_default()))
        })
        .map_err(text)?;
    rows.collect::<Result<_, _>>().map_err(text)
}

/// Everything that changed here since Core last saw it.
fn outgoing(connection: &Connection, now: i64) -> Result<Vec<Outgoing>, String> {
    let mut known: HashMap<(String, String), (i64, String)> = HashMap::new();
    {
        let mut statement = connection.prepare("SELECT kind, id, seq, hash FROM core_sync").map_err(text)?;
        let rows = statement
            .query_map([], |row| Ok(((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?))))
            .map_err(text)?;
        for row in rows {
            let (key, value) = row.map_err(text)?;
            known.insert(key, value);
        }
    }
    let mut changes = Vec::new();
    for kind in ["bot", "skill", "thread"] {
        for (id, data) in local_records(connection, kind)? {
            let hash = hash(&data);
            let seen = known.remove(&(kind.to_string(), id.clone()));
            if seen.as_ref().is_some_and(|(_, known)| *known == hash) || data.len() > MAX_RECORD_BYTES {
                continue;
            }
            changes.push(Outgoing { kind, id, base: seen.map(|(seq, _)| seq).unwrap_or_default(), data: Some(data), hash });
        }
    }
    for (id, data) in new_messages(connection, now - SETTLING_MS)? {
        if data.len() <= MAX_RECORD_BYTES {
            changes.push(Outgoing { kind: "message", id, base: 0, hash: String::new(), data: Some(data) });
        }
    }
    // Known to Core and no longer here: it was deleted.
    for ((kind, id), (seq, _)) in known {
        let kind = match kind.as_str() {
            "message" => {
                let here: bool = connection
                    .query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE id = ?1)", [&id], |row| row.get(0))
                    .map_err(text)?;
                if here {
                    continue;
                }
                "message"
            }
            "bot" => "bot",
            "skill" => "skill",
            _ => "thread",
        };
        changes.push(Outgoing { kind, id, base: seq, data: None, hash: String::new() });
    }
    Ok(changes)
}

fn remember_seen(connection: &Connection, kind: &str, id: &str, seq: i64, hash: &str) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO core_sync (kind, id, seq, hash) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(kind, id) DO UPDATE SET seq = ?3, hash = ?4",
            params![kind, id, seq, hash],
        )
        .map(|_| ())
        .map_err(text)
}

/// Two versions of a teammate's memory as one: the newer lines, then the
/// ones only the other has.
fn merge_memory(newer: &str, other: &str) -> String {
    let mut merged = newer.trim().to_string();
    for line in other.lines().map(str::trim_end).filter(|line| !line.trim().is_empty()) {
        if merged.lines().any(|known| known.trim() == line.trim()) {
            continue;
        }
        if merged.chars().count() + line.chars().count() + 1 > MAX_MEMORY_CHARS {
            break;
        }
        if !merged.is_empty() {
            merged.push('\n');
        }
        merged.push_str(line);
    }
    merged
}

/// Puts one change from Core into this Mac's database.
fn apply(connection: &Connection, change: &Incoming) -> Result<(), String> {
    let (kind, id) = (change.kind.as_str(), change.id.as_str());
    let run = |query: &str| connection.execute(query, [id]).map_err(text);
    if change.deleted {
        match kind {
            "bot" if id != AERIS_BOT_ID => {
                run("DELETE FROM chats WHERE bot_id = ?1")?;
                run("DELETE FROM routines WHERE bot_id = ?1")?;
                run("DELETE FROM bots WHERE id = ?1")?;
            }
            "skill" => drop(run("DELETE FROM skills WHERE id = ?1")?),
            "thread" => drop(run("DELETE FROM chats WHERE id = ?1")?),
            "message" => drop(run("DELETE FROM messages WHERE id = ?1")?),
            _ => {}
        }
        connection
            .execute("DELETE FROM core_sync WHERE kind = ?1 AND id = ?2", params![kind, id])
            .map_err(text)?;
        return Ok(());
    }
    let seen_hash = match kind {
        "bot" => {
            let bot: BotData = serde_json::from_value(change.data.clone()).map_err(text)?;
            let hash = hash(&serde_json::to_string(&bot).map_err(text)?);
            let here: Option<String> =
                connection.query_row("SELECT memory FROM bots WHERE id = ?1", [id], |row| row.get(0)).optional().map_err(text)?;
            let synced: Option<String> = connection
                .query_row("SELECT hash FROM core_sync WHERE kind = 'bot' AND id = ?1", [id], |row| row.get(0))
                .optional()
                .map_err(text)?;
            let unsent = match &here {
                Some(_) => {
                    let now = local_records(connection, "bot")?.into_iter().find(|(known, _)| known == id);
                    now.map(|(_, data)| self::hash(&data)) != synced
                }
                None => false,
            };
            // What was learned here in the meantime is kept too.
            let memory = match &here {
                Some(here) if unsent => merge_memory(&bot.memory, here),
                _ => bot.memory.clone(),
            };
            if id == AERIS_BOT_ID {
                connection.execute(
                    "UPDATE bots SET memory = ?1, memory_enabled = ?2 WHERE id = ?3",
                    params![memory, bot.memory_enabled, id],
                )
            } else {
                // A teammate that arrives from another device may not touch
                // this Mac's files until the user allows it here.
                connection.execute(
                    "INSERT INTO bots (id, name, title, description, instructions, memory, memory_enabled, created_at, workspace_enabled)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)
                     ON CONFLICT(id) DO UPDATE SET name = ?2, title = ?3, description = ?4, instructions = ?5, memory = ?6, memory_enabled = ?7",
                    params![id, bot.name, bot.title, bot.description, bot.instructions, memory, bot.memory_enabled, bot.created_at],
                )
            }
            .map_err(text)?;
            hash
        }
        "skill" => {
            let skill: SkillData = serde_json::from_value(change.data.clone()).map_err(text)?;
            connection
                .execute(
                    "INSERT INTO skills (id, name, description, instructions, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(id) DO UPDATE SET name = ?2, description = ?3, instructions = ?4",
                    params![id, skill.name, skill.description, skill.instructions, skill.created_at],
                )
                .map_err(text)?;
            hash(&serde_json::to_string(&skill).map_err(text)?)
        }
        "thread" => {
            let thread: ThreadData = serde_json::from_value(change.data.clone()).map_err(text)?;
            connection
                .execute(
                    "INSERT INTO chats (id, title, bot_id, members, created_at, updated_at, prompt_tokens, completion_tokens)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(id) DO UPDATE SET title = ?2, bot_id = ?3, members = ?4, updated_at = ?6, prompt_tokens = ?7, completion_tokens = ?8",
                    params![
                        id,
                        thread.title,
                        thread.bot_id,
                        thread.members,
                        thread.created_at,
                        thread.updated_at,
                        thread.prompt_tokens,
                        thread.completion_tokens
                    ],
                )
                .map_err(text)?;
            hash(&serde_json::to_string(&thread).map_err(text)?)
        }
        "message" => {
            let message: MessageData = serde_json::from_value(change.data.clone()).map_err(text)?;
            let thread_is_here: bool = connection
                .query_row("SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1)", [&message.chat_id], |row| row.get(0))
                .map_err(text)?;
            if !thread_is_here {
                return Ok(());
            }
            connection
                .execute(
                    "INSERT OR IGNORE INTO messages (id, chat_id, role, content, created_at, bot_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, message.chat_id, message.role, message.content, message.created_at, message.bot_id],
                )
                .map_err(text)?;
            for (position, (agent, content)) in message.steps.iter().enumerate() {
                connection
                    .execute(
                        "INSERT OR REPLACE INTO agent_steps (message_id, position, agent, content) VALUES (?1, ?2, ?3, ?4)",
                        params![id, position as u32, agent, content],
                    )
                    .map_err(text)?;
            }
            String::new()
        }
        // Something a newer version of the app keeps there.
        _ => return Ok(()),
    };
    remember_seen(connection, kind, id, change.seq, &seen_hash)
}

/// Applies what came in, parents first, all of it or nothing.
fn apply_all(connection: &mut Connection, mut changes: Vec<Incoming>) -> Result<(), String> {
    let order = |kind: &str| ["bot", "skill", "thread", "message"].iter().position(|known| *known == kind).unwrap_or(9);
    changes.sort_by_key(|change| (order(&change.kind), change.seq));
    let transaction = connection.transaction().map_err(text)?;
    for change in &changes {
        // One record this version can't read must not hold up the rest.
        if let Err(problem) = apply(&transaction, change) {
            eprintln!("Aeris Core: skipped {} {}: {problem}", change.kind, change.id);
        }
    }
    transaction.commit().map_err(text)
}

/// Sends what changed here and takes in what changed elsewhere. Returns
/// whether anything came in.
async fn exchange(database: &DatabaseState, remote: &Remote, link: &mut Link) -> Result<bool, String> {
    let me: Value = remote.call(Method::GET, "/v1/me", None).await?;
    let word = |place: &str| me.pointer(place).and_then(Value::as_str).unwrap_or_default().to_string();
    let identity = format!("{}/{}", word("/server"), word("/member/id"));
    if identity == "/" {
        return Err(format!("{} answered, but not like Aeris Core.", remote.url));
    }
    (link.member, link.role, link.version) = (word("/member/name"), word("/member/role"), word("/version"));
    if link.identity != identity {
        // Another database or another member: start over. Nothing here is
        // deleted; what both have is matched up again.
        let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
        connection.execute("DELETE FROM core_sync", []).map_err(text)?;
        (link.identity, link.since) = (identity, 0);
    }

    let pending = {
        let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
        outgoing(&connection, now_ms())?
    };
    let mut batches: Vec<Vec<Outgoing>> = vec![Vec::new()];
    let mut bytes = 0;
    for change in pending {
        let size = change.data.as_ref().map_or(100, String::len);
        if batches.last().is_some_and(|batch| batch.len() >= BATCH || (bytes + size > BATCH_BYTES && !batch.is_empty())) {
            batches.push(Vec::new());
            bytes = 0;
        }
        bytes += size;
        if let Some(batch) = batches.last_mut() {
            batch.push(change);
        }
    }

    let mut incoming: HashMap<(String, String), Incoming> = HashMap::new();
    let mut since = link.since;
    let mut batches = batches.into_iter();
    let mut batch = batches.next();
    let mut more = true;
    while batch.is_some() || more {
        let sent = batch.take().unwrap_or_default();
        let changes: Vec<Value> = sent
            .iter()
            .map(|change| {
                let data: Value = change.data.as_ref().and_then(|data| serde_json::from_str(data).ok()).unwrap_or(Value::Null);
                json!({ "kind": change.kind, "id": change.id, "base": change.base, "deleted": change.data.is_none(), "data": data })
            })
            .collect();
        let answer: SyncAnswer =
            remote.call(Method::POST, "/v1/sync", Some(json!({ "since": since, "changes": changes }))).await?;
        (since, more) = (answer.seq, answer.more);
        {
            let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
            for accepted in &answer.accepted {
                let Some(change) = sent.iter().find(|change| change.kind == accepted.kind && change.id == accepted.id) else {
                    continue;
                };
                if change.data.is_some() {
                    remember_seen(&connection, change.kind, &change.id, accepted.seq, &change.hash)?;
                } else {
                    connection
                        .execute("DELETE FROM core_sync WHERE kind = ?1 AND id = ?2", params![change.kind, change.id])
                        .map_err(text)?;
                }
                // An earlier page may hold what this one replaced.
                incoming.remove(&(accepted.kind.clone(), accepted.id.clone()));
            }
        }
        for change in answer.changes {
            incoming.insert((change.kind.clone(), change.id.clone()), change);
        }
        batch = batches.next();
    }
    let changed = !incoming.is_empty();
    if changed {
        let mut connection = database.0.lock().map_err(|_| "Could not lock the database")?;
        apply_all(&mut connection, incoming.into_values().collect())?;
    }
    link.since = since;
    send_events(database, remote).await?;
    Ok(changed)
}

/// Delivers the queued audit events.
async fn send_events(database: &DatabaseState, remote: &Remote) -> Result<(), String> {
    loop {
        let events: Vec<Value> = {
            let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
            let mut statement = connection
                .prepare("SELECT id, at, action, detail, bot, thread FROM core_events ORDER BY at, rowid LIMIT ?1")
                .map_err(text)?;
            let rows = statement
                .query_map([BATCH as i64], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?,
                        "at": row.get::<_, i64>(1)?,
                        "action": row.get::<_, String>(2)?,
                        "detail": row.get::<_, String>(3)?,
                        "bot": row.get::<_, String>(4)?,
                        "thread": row.get::<_, String>(5)?
                    }))
                })
                .map_err(text)?;
            rows.collect::<Result<_, _>>().map_err(text)?
        };
        if events.is_empty() {
            return Ok(());
        }
        let _: Value = remote.call(Method::POST, "/v1/audit", Some(json!({ "events": events }))).await?;
        let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
        for event in &events {
            connection
                .execute("DELETE FROM core_events WHERE id = ?1", [event["id"].as_str().unwrap_or_default()])
                .map_err(text)?;
        }
    }
}

/// Notes something a teammate did, for the audit log. Does nothing without
/// Aeris Core.
pub fn record(database: &DatabaseState, action: &str, detail: &str, bot: &str, thread: &str) {
    if load(database).mode.is_empty() {
        return;
    }
    let Ok(connection) = database.0.lock() else {
        return;
    };
    let detail: String = detail.chars().take(2_000).collect();
    let _ = connection.execute(
        "INSERT INTO core_events (id, at, action, detail, bot, thread) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![Uuid::new_v4().to_string(), now_ms(), action, detail, bot, thread],
    );
    let _ = connection.execute(
        "DELETE FROM core_events WHERE rowid <= (SELECT MAX(rowid) FROM core_events) - ?1",
        [MAX_EVENTS],
    );
}

/// One sync, and its outcome in the settings. The interface is told when
/// something new came in.
async fn sync(app: &AppHandle) -> Result<(), String> {
    let core = app.state::<CoreState>();
    let _one_at_a_time = core.syncing.lock().await;
    let database = app.state::<DatabaseState>();
    let mut link = load(&database);
    let outcome = match remote(app, &link) {
        Ok(Some(remote)) => exchange(&database, &remote, &mut link).await,
        Ok(None) => return Ok(()),
        Err(problem) => Err(problem),
    };
    match &outcome {
        Ok(_) => (link.last_sync, link.last_error) = (now_ms(), String::new()),
        Err(problem) => link.last_error = problem.clone(),
    }
    save(&database, &link)?;
    if outcome? {
        let _ = app.emit("core-synced", ());
    }
    Ok(())
}

/// Syncs soon, without anyone waiting for it.
pub fn sync_soon(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(SETTLING_MS as u64 + 1_000)).await;
        let _ = sync(&app).await;
    });
}

/// Starts Core here if that was chosen, and keeps syncing while the app runs.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let database = app.state::<DatabaseState>();
        let mut link = load(&database);
        if link.mode == "here" {
            if let Err(problem) = run_here(&app, link.network).await {
                link.last_error = problem;
                let _ = save(&database, &link);
            }
        }
        loop {
            let _ = sync(&app).await;
            tokio::time::sleep(SYNC_EVERY).await;
        }
    });
}

/// Where the Core program is on this Mac: inside the app, or installed.
fn program() -> Option<PathBuf> {
    if let Some(chosen) = env::var_os("AERIS_CORE_BIN") {
        return Some(PathBuf::from(chosen)).filter(|path| path.is_file());
    }
    let beside = env::current_exe().ok().and_then(|app| Some(app.parent()?.to_path_buf()));
    let cargo = env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo/bin"));
    beside
        .into_iter()
        .chain(env::split_paths(&search_path()).collect::<Vec<_>>())
        .chain(cargo)
        .map(|folder| folder.join(PROGRAM))
        .find(|path| path.is_file())
}

/// Starts Core with this app and waits until it answers.
async fn run_here(app: &AppHandle, network: bool) -> Result<(), String> {
    let program = program().ok_or("Aeris Core is not installed on this Mac.")?;
    stop_here(app).await;
    let data = data_dir(app)?;
    let host = if network { "0.0.0.0" } else { "127.0.0.1" };
    let mut child = Command::new(program)
        .env("AERIS_CORE_ADDR", format!("{host}:{PORT}"))
        .env("AERIS_CORE_DATA", &data)
        // It stops when the app lets go of its input, even after a crash.
        .env("AERIS_CORE_WITH_APP", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("Aeris Core could not be started: {error}"))?;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Some(status) = child.try_wait().map_err(text)? {
            let mut said = String::new();
            if let Some(mut errors) = child.stderr.take() {
                let _ = errors.read_to_string(&mut said).await;
            }
            let said = said.trim();
            return Err(if said.is_empty() { format!("Aeris Core stopped: {status}.") } else { format!("Aeris Core stopped. {said}") });
        }
        let token = std::fs::read_to_string(data.join(TOKEN_FILE)).unwrap_or_default();
        let here = Remote::new(&format!("http://127.0.0.1:{PORT}"), &token)?;
        if here.call::<Value>(Method::GET, "/v1/me", None).await.is_ok() {
            *app.state::<CoreState>().running.lock().map_err(|_| "Could not lock Aeris Core")? = Some(child);
            return Ok(());
        }
    }
    Err("Aeris Core did not answer within ten seconds.".into())
}

async fn stop_here(app: &AppHandle) {
    let running = app.state::<CoreState>().running.lock().ok().and_then(|mut running| running.take());
    if let Some(mut child) = running {
        // Letting go of its input asks it to finish; if not, it is stopped.
        drop(child.stdin.take());
        if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
    }
}

// ---- The team's shared memory ----

#[derive(Debug, Clone, Deserialize)]
pub struct TeamMemory {
    pub content: String,
    pub author: String,
}

/// Shared memories that fit a question. Quick, and empty when Core can't be
/// reached: a reply never waits long for it.
pub async fn team_memories(app: &AppHandle, question: &str, limit: usize) -> Option<Vec<TeamMemory>> {
    let remote = remote(app, &load(&app.state::<DatabaseState>())).ok().flatten()?;
    let question: String = question.chars().take(1_000).collect();
    let search = remote.call(Method::POST, "/v1/memories/search", Some(json!({ "q": question, "limit": limit })));
    Some(tokio::time::timeout(Duration::from_millis(2_500), search).await.ok()?.unwrap_or_default())
}

pub async fn save_team_memory(app: &AppHandle, content: &str, bot: &str) -> Result<(), String> {
    let remote = remote(app, &load(&app.state::<DatabaseState>()))?.ok_or("Aeris Core is not connected.")?;
    let _: Value = remote.call(Method::POST, "/v1/memories", Some(json!({ "content": content, "bot": bot }))).await?;
    Ok(())
}

// ---- For the interface ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreStatus {
    mode: String,
    url: String,
    network: bool,
    /// Whether the Core program is on this Mac, so it can be started here.
    can_run_here: bool,
    /// How other devices reach Core while this app runs it.
    network_url: String,
    member: String,
    role: String,
    version: String,
    last_sync: i64,
    last_error: String,
}

fn status_of(link: Link) -> CoreStatus {
    let network_url = if link.mode == "here" && link.network {
        std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "LocalHostName"])
            .output()
            .ok()
            .map(|output| format!("http://{}.local:{PORT}", String::from_utf8_lossy(&output.stdout).trim()))
            .unwrap_or_default()
    } else {
        String::new()
    };
    CoreStatus {
        mode: link.mode,
        url: link.url,
        network: link.network,
        can_run_here: program().is_some(),
        network_url,
        member: link.member,
        role: link.role,
        version: link.version,
        last_sync: link.last_sync,
        last_error: link.last_error,
    }
}

#[tauri::command]
pub fn core_status(database: State<'_, DatabaseState>) -> CoreStatus {
    status_of(load(&database))
}

/// Connects to a Core that runs somewhere else.
#[tauri::command]
pub async fn core_connect(url: String, token: String, app: AppHandle) -> Result<CoreStatus, String> {
    web::server_url(&url)?;
    if token.trim().is_empty() {
        return Err("Enter the access token you were given.".into());
    }
    // Make sure it answers before anything is changed.
    let candidate = Remote::new(&url, &token)?;
    let _: Value = candidate.call(Method::GET, "/v1/me", None).await?;
    secrets::save(TOKEN, &candidate.token)?;
    switch(&app, |link| (link.mode, link.url, link.network) = ("server".into(), candidate.url, false)).await?;
    stop_here(&app).await;
    let _ = sync(&app).await;
    Ok(core_status(app.state()))
}

/// Starts Core on this Mac and connects to it.
#[tauri::command]
pub async fn core_run_here(network: bool, app: AppHandle) -> Result<CoreStatus, String> {
    run_here(&app, network).await?;
    switch(&app, |link| (link.mode, link.url, link.network) = ("here".into(), String::new(), network)).await?;
    let _ = sync(&app).await;
    Ok(core_status(app.state()))
}

/// The token of the Core on this Mac, for the user's own other devices.
#[tauri::command]
pub fn core_own_token(app: AppHandle) -> Result<String, String> {
    if load(&app.state::<DatabaseState>()).mode != "here" {
        return Err("Aeris Core is not running on this Mac.".into());
    }
    std::fs::read_to_string(data_dir(&app)?.join(TOKEN_FILE))
        .map(|token| token.trim().to_string())
        .map_err(|_| "The access token for Aeris Core on this Mac is missing.".to_string())
}

/// Stops using Core. Everything stays, here and there.
#[tauri::command]
pub async fn core_disconnect(app: AppHandle) -> Result<CoreStatus, String> {
    switch(&app, |link| (link.mode, link.url, link.network) = Default::default()).await?;
    stop_here(&app).await;
    secrets::delete(TOKEN)?;
    let database = app.state::<DatabaseState>();
    if let Ok(connection) = database.0.lock() {
        let _ = connection.execute("DELETE FROM core_events", []);
    }
    Ok(core_status(app.state()))
}

/// Changes the connection once no sync is using the old one.
async fn switch(app: &AppHandle, change: impl FnOnce(&mut Link)) -> Result<(), String> {
    let core = app.state::<CoreState>();
    let _one_at_a_time = core.syncing.lock().await;
    let database = app.state::<DatabaseState>();
    let mut link = load(&database);
    change(&mut link);
    link.last_error.clear();
    save(&database, &link)
}

#[tauri::command]
pub async fn core_sync_now(app: AppHandle) -> Result<CoreStatus, String> {
    let _ = sync(&app).await;
    Ok(core_status(app.state()))
}

/// What the interface may ask Core for.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CoreRequest {
    License,
    SetLicense { key: String },
    Members,
    AddMember { name: String, role: String },
    RemoveMember { id: String },
    RenewToken { id: String },
    Memories { query: String },
    SaveMemory { id: Option<String>, content: String },
    DeleteMemory { id: String },
    Audit { before: Option<i64> },
}

#[tauri::command]
pub async fn core_request(request: CoreRequest, app: AppHandle) -> Result<Value, String> {
    let remote = remote(&app, &load(&app.state::<DatabaseState>()))?.ok_or("Aeris Core is not connected.")?;
    // Ids go into the address, so only the characters of an id may.
    let safe = |id: String| {
        if !id.is_empty() && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-') {
            Ok(id)
        } else {
            Err("That id can't be used.".to_string())
        }
    };
    let (method, path, body) = match request {
        CoreRequest::License => (Method::GET, "/v1/license".to_string(), None),
        CoreRequest::SetLicense { key } => (Method::PUT, "/v1/license".to_string(), Some(json!({ "key": key }))),
        CoreRequest::Members => (Method::GET, "/v1/members".to_string(), None),
        CoreRequest::AddMember { name, role } => {
            (Method::POST, "/v1/members".to_string(), Some(json!({ "name": name, "role": role })))
        }
        CoreRequest::RemoveMember { id } => (Method::DELETE, format!("/v1/members/{}", safe(id)?), None),
        CoreRequest::RenewToken { id } => (Method::POST, format!("/v1/members/{}/token", safe(id)?), None),
        CoreRequest::Memories { query } => {
            (Method::POST, "/v1/memories/search".to_string(), Some(json!({ "q": query, "limit": 100 })))
        }
        CoreRequest::SaveMemory { id: None, content } => {
            (Method::POST, "/v1/memories".to_string(), Some(json!({ "content": content })))
        }
        CoreRequest::SaveMemory { id: Some(id), content } => {
            (Method::PUT, format!("/v1/memories/{}", safe(id)?), Some(json!({ "content": content })))
        }
        CoreRequest::DeleteMemory { id } => (Method::DELETE, format!("/v1/memories/{}", safe(id)?), None),
        CoreRequest::Audit { before } => {
            let before = before.map(|before| format!("&before={before}")).unwrap_or_default();
            (Method::GET, format!("/v1/audit?limit=100{before}"), None)
        }
    };
    remote.call(method, &path, body).await
}

#[cfg(test)]
#[path = "core_link_tests.rs"]
mod tests;
