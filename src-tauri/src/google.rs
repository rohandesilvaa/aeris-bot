//! A connected Google account: Gmail, Calendar and Drive tools for the team.
//!
//! The user creates their own OAuth client in Google Cloud and signs in from
//! the Plugins dialog. Tokens stay in the app's database on this Mac, and the
//! app talks to Google directly; nothing passes through another service.

use crate::{
    database::{now_ms, DatabaseState},
    signin::{self, SignIn},
    toolkit::{self, addresses, client, html_to_text, parse_when, shorten, text, ToolSpec, MAX_TEXT_CHARS},
};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use chrono::{DateTime, Duration as TimeSpan, Local};
use futures_util::future::join_all;
use reqwest::{Client, RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::State;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const CALENDAR: &str = "https://www.googleapis.com/calendar/v3/calendars/primary";
const DRIVE: &str = "https://www.googleapis.com/drive/v3/files";
const DRIVE_UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3/files";
const SETUP_URL: &str = "https://console.cloud.google.com/apis/credentials";
/// Read mail, send mail, read and add calendar events, read Drive files, and
/// create new Drive files. The app cannot change or delete existing files.
const SCOPES: &str = "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.send https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/drive.readonly https://www.googleapis.com/auth/drive.file";
const KEY: &str = "google";
const RECONNECT: &str = "Google access has expired or was withdrawn. Connect the Google account again in Plugins.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Account {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    access_token: String,
    /// When the access token stops working, in milliseconds.
    expires_at: i64,
    email: String,
}

/// What the Plugins dialog shows. The secret and tokens never leave Rust.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleStatus {
    pub connected: bool,
    pub email: String,
    pub client_id: String,
    pub has_secret: bool,
}

fn load(database: &DatabaseState) -> Account {
    let Ok(connection) = database.0.lock() else {
        return Account::default();
    };
    connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |row| row.get::<_, String>(0))
        .ok()
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default()
}

fn save(database: &DatabaseState, account: &Account) -> Result<(), String> {
    let value = serde_json::to_string(account).map_err(|error| error.to_string())?;
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    connection
        .execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            [KEY, &value],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn status_of(account: &Account) -> GoogleStatus {
    GoogleStatus {
        connected: !account.refresh_token.is_empty(),
        email: account.email.clone(),
        client_id: account.client_id.clone(),
        has_secret: !account.client_secret.is_empty(),
    }
}

/// The connected account's address, or `None` when no account is connected.
pub fn connected_email(database: &DatabaseState) -> Option<String> {
    let account = load(database);
    (!account.refresh_token.is_empty()).then_some(account.email)
}

#[tauri::command]
pub fn google_status(database: State<'_, DatabaseState>) -> GoogleStatus {
    status_of(&load(&database))
}

/// Opens the Google Cloud page where the OAuth client is created.
#[tauri::command]
pub fn open_google_setup() -> Result<(), String> {
    signin::open_in_browser(SETUP_URL)
}

/// The message Google gave for a failed request, in a sentence.
fn google_error(status: u16, body: &Value) -> String {
    let detail = body
        .pointer("/error/message")
        .or_else(|| body.get("error_description"))
        .and_then(Value::as_str)
        .or_else(|| body.get("error").and_then(Value::as_str))
        .unwrap_or("no details given");
    match status {
        401 => RECONNECT.to_string(),
        _ => format!("Google answered with an error ({status}): {detail}"),
    }
}

async fn read_json(request: RequestBuilder) -> Result<Value, String> {
    toolkit::send(request).await.map_err(|(status, body)| match status {
        0 => format!("Could not reach Google: {}", body.as_str().unwrap_or_default()),
        _ => google_error(status, &body),
    })
}

/// The address the sign-in page is opened at.
fn sign_in_url(client_id: &str, redirect: &str, state: &str, challenge: &str) -> String {
    Url::parse_with_params(
        AUTH_URL,
        [
            ("client_id", client_id),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("state", state),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            // Both are needed for Google to hand out a refresh token.
            ("access_type", "offline"),
            ("prompt", "consent"),
        ],
    )
    .map(String::from)
    .unwrap_or_default()
}

/// Signs in to Google in the browser and stores the account. An empty secret
/// means "use the one saved earlier".
#[tauri::command]
pub async fn google_connect(
    client_id: String,
    client_secret: String,
    database: State<'_, DatabaseState>,
) -> Result<GoogleStatus, String> {
    let saved = load(&database);
    let client_id = client_id.trim().to_string();
    let client_secret = match client_secret.trim() {
        "" => saved.client_secret.clone(),
        typed => typed.to_string(),
    };
    if !client_id.ends_with(".apps.googleusercontent.com") {
        return Err("The client ID should end with .apps.googleusercontent.com.".into());
    }
    if client_secret.is_empty() {
        return Err("Enter the client secret from Google Cloud.".into());
    }

    let sign_in = SignIn::begin("127.0.0.1", "").await?;
    let (redirect, verifier) = (sign_in.redirect.clone(), sign_in.verifier.clone());
    let page = sign_in_url(&client_id, &redirect, &sign_in.state, &sign_in.challenge);
    let code = sign_in.finish(&page, "Google").await?;

    let http = client()?;
    let tokens = read_json(http.post(TOKEN_URL).form(&[
        ("code", code.as_str()),
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("code_verifier", verifier.as_str()),
        ("grant_type", "authorization_code"),
    ]))
    .await?;
    let text = |key: &str| tokens.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let (access_token, refresh_token) = (text("access_token"), text("refresh_token"));
    if access_token.is_empty() || refresh_token.is_empty() {
        return Err("Google did not return a lasting sign-in. Try connecting again.".into());
    }
    let granted = text("scope");
    if SCOPES.split(' ').any(|scope| !granted.split(' ').any(|given| given == scope)) {
        return Err("Some permissions were left unticked on Google's page. Connect again and tick every one.".into());
    }
    let profile = read_json(http.get(format!("{GMAIL}/profile")).bearer_auth(&access_token)).await?;
    let account = Account {
        client_id,
        client_secret,
        refresh_token,
        access_token,
        expires_at: now_ms() + tokens.get("expires_in").and_then(Value::as_i64).unwrap_or(3_600) * 1_000,
        email: profile.get("emailAddress").and_then(Value::as_str).unwrap_or_default().to_string(),
    };
    save(&database, &account)?;
    Ok(status_of(&account))
}

/// Forgets the sign-in and asks Google to cancel it. The client ID and secret
/// are kept so connecting again is one click.
#[tauri::command]
pub async fn google_disconnect(database: State<'_, DatabaseState>) -> Result<GoogleStatus, String> {
    let mut account = load(&database);
    let token = std::mem::take(&mut account.refresh_token);
    account.access_token.clear();
    account.expires_at = 0;
    account.email.clear();
    save(&database, &account)?;
    if !token.is_empty() {
        // Best effort: the sign-in is already gone from this Mac.
        if let Ok(http) = client() {
            let _ = http.post(REVOKE_URL).form(&[("token", token.as_str())]).send().await;
        }
    }
    Ok(status_of(&account))
}

/// A working access token, renewed when the saved one is about to run out.
async fn access_token(database: &DatabaseState) -> Result<String, String> {
    let mut account = load(database);
    if account.refresh_token.is_empty() {
        return Err("No Google account is connected. It can be connected in Plugins.".into());
    }
    if account.expires_at > now_ms() + 60_000 {
        return Ok(account.access_token);
    }
    let renewed = read_json(client()?.post(TOKEN_URL).form(&[
        ("client_id", account.client_id.as_str()),
        ("client_secret", account.client_secret.as_str()),
        ("refresh_token", account.refresh_token.as_str()),
        ("grant_type", "refresh_token"),
    ]))
    .await
    .map_err(|message| if message.contains("(400)") { RECONNECT.to_string() } else { message })?;
    account.access_token = renewed
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or(RECONNECT)?
        .to_string();
    account.expires_at = now_ms() + renewed.get("expires_in").and_then(Value::as_i64).unwrap_or(3_600) * 1_000;
    save(database, &account)?;
    Ok(account.access_token)
}

pub const TOOLS: [ToolSpec; 8] = [
    ToolSpec {
        name: "gmail_search",
        description: "Search the user's Gmail. Returns matching emails, newest first, with an id, sender, subject, date and a short preview.",
        schema: || json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "A Gmail search, such as `is:unread newer_than:2d` or `from:someone@example.com invoice`. Leave empty for the latest emails in the inbox." },
                "max_results": { "type": "integer", "description": "How many emails to return, 1 to 20. Default 10." }
            }
        }),
        asks: false,
    },
    ToolSpec {
        name: "gmail_read",
        description: "Read one email in full: its headers and text. Use an id from gmail_search.",
        schema: || json!({
            "type": "object",
            "properties": { "id": { "type": "string", "description": "The email's id from gmail_search." } },
            "required": ["id"]
        }),
        asks: false,
    },
    ToolSpec {
        name: "gmail_send",
        description: "Send an email from the user's Gmail address. The user sees the full email and approves it before it goes out.",
        schema: || json!({
            "type": "object",
            "properties": {
                "to": { "type": "string", "description": "Recipient addresses, separated by commas." },
                "cc": { "type": "string", "description": "Addresses to copy, separated by commas." },
                "subject": { "type": "string" },
                "body": { "type": "string", "description": "The email text, as plain text." },
                "reply_to_id": { "type": "string", "description": "To reply within a conversation, the id of the email being answered." }
            },
            "required": ["to", "body"]
        }),
        asks: true,
    },
    ToolSpec {
        name: "calendar_events",
        description: "List events on the user's main Google Calendar between two times, earliest first.",
        schema: || json!({
            "type": "object",
            "properties": {
                "from": { "type": "string", "description": "Start of the period, as YYYY-MM-DD or YYYY-MM-DDTHH:MM in the Mac's local time. Default: now." },
                "to": { "type": "string", "description": "End of the period, same format. Default: seven days after the start." },
                "query": { "type": "string", "description": "Only events containing this text." }
            }
        }),
        asks: false,
    },
    ToolSpec {
        name: "calendar_add",
        description: "Add an event to the user's main Google Calendar. The user approves it first. People listed as attendees are sent an invitation.",
        schema: || json!({
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "start": { "type": "string", "description": "YYYY-MM-DDTHH:MM in the Mac's local time, or YYYY-MM-DD for an all-day event." },
                "end": { "type": "string", "description": "Same format as start. Default: one hour after the start, or the same day for an all-day event." },
                "description": { "type": "string" },
                "location": { "type": "string" },
                "attendees": { "type": "array", "items": { "type": "string" }, "description": "Email addresses to invite." }
            },
            "required": ["title", "start"]
        }),
        asks: true,
    },
    ToolSpec {
        name: "drive_search",
        description: "Find files in the user's Google Drive: Docs, Sheets, Slides, PDFs and other files. Returns each file's id, name, type, when it last changed, and a link. Newest first when no text is given.",
        schema: || json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Words to look for in file names and contents. Leave empty for the most recently changed files." },
                "kind": { "type": "string", "enum": ["doc", "sheet", "slides", "pdf", "folder"], "description": "Only files of this kind." },
                "max_results": { "type": "integer", "description": "How many files to return, 1 to 25. Default 10." }
            }
        }),
        asks: false,
    },
    ToolSpec {
        name: "drive_read",
        description: "Read a Google Drive file as text: a Doc's text, a Sheet's first tab as CSV, the text of a Slides deck, or a plain text file. Use an id from drive_search.",
        schema: || json!({
            "type": "object",
            "properties": { "id": { "type": "string", "description": "The file's id from drive_search." } },
            "required": ["id"]
        }),
        asks: false,
    },
    ToolSpec {
        name: "drive_create",
        description: "Create a new Google Doc or Google Sheet in the user's Drive and return its link. The user approves it first. Existing files cannot be changed.",
        schema: || json!({
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "kind": { "type": "string", "enum": ["doc", "sheet"], "description": "doc for a Google Doc, sheet for a Google Sheet." },
                "content": { "type": "string", "description": "For a doc: the text in Markdown (headings, lists, tables, bold). For a sheet: the rows as CSV, header row first." }
            },
            "required": ["title", "kind", "content"]
        }),
        asks: true,
    },
];

/// The question put to the user before a tool that asks: `(summary, detail)`.
pub fn approval(tool: &str, arguments: &Value) -> (String, String) {
    match tool {
        "gmail_send" => {
            let mut detail = format!("To: {}", text(arguments, "to"));
            if !text(arguments, "cc").is_empty() {
                detail.push_str(&format!("\nCc: {}", text(arguments, "cc")));
            }
            let subject = match (text(arguments, "subject"), text(arguments, "reply_to_id")) {
                ("", "") => "(no subject)",
                ("", _) => "(reply in the same conversation)",
                (subject, _) => subject,
            };
            detail.push_str(&format!("\nSubject: {subject}\n\n{}", shorten(text(arguments, "body"), 2_000)));
            (format!("Send an email to {}", shorten(text(arguments, "to"), 80)), detail)
        }
        "calendar_add" => {
            let mut detail = format!("When: {}", text(arguments, "start"));
            if !text(arguments, "end").is_empty() {
                detail.push_str(&format!(" to {}", text(arguments, "end")));
            }
            if !text(arguments, "location").is_empty() {
                detail.push_str(&format!("\nWhere: {}", text(arguments, "location")));
            }
            let invited = addresses(arguments, "attendees");
            if !invited.is_empty() {
                detail.push_str(&format!("\nInvitations go to: {}", invited.join(", ")));
            }
            if !text(arguments, "description").is_empty() {
                detail.push_str(&format!("\n\n{}", shorten(text(arguments, "description"), 1_000)));
            }
            (format!("Add \"{}\" to the calendar", shorten(text(arguments, "title"), 80)), detail)
        }
        "drive_create" => {
            let kind = if text(arguments, "kind") == "sheet" { "Google Sheet" } else { "Google Doc" };
            (
                format!("Create the {kind} \"{}\"", shorten(text(arguments, "title"), 80)),
                shorten(text(arguments, "content"), 2_000),
            )
        }
        other => (format!("Use {}", other.replace('_', " ")), String::new()),
    }
}

/// The line added to the thread once a tool has run.
pub fn done_line(tool: &str, arguments: &Value) -> String {
    match tool {
        "gmail_search" if text(arguments, "query").is_empty() => "Checked the Gmail inbox".to_string(),
        "gmail_search" => format!("Searched Gmail for \"{}\"", shorten(text(arguments, "query"), 80)),
        "gmail_read" => "Read an email".to_string(),
        "gmail_send" => format!("Sent an email to {}", shorten(text(arguments, "to"), 80)),
        "calendar_events" => "Checked the calendar".to_string(),
        "calendar_add" => format!("Added \"{}\" to the calendar", shorten(text(arguments, "title"), 80)),
        "drive_search" if text(arguments, "query").is_empty() => "Checked recent Google Drive files".to_string(),
        "drive_search" => format!("Searched Google Drive for \"{}\"", shorten(text(arguments, "query"), 80)),
        "drive_read" => "Read a Google Drive file".to_string(),
        "drive_create" => format!("Created \"{}\" in Google Drive", shorten(text(arguments, "title"), 80)),
        other => format!("Used {}", other.replace('_', " ")),
    }
}

/// Runs one of the tools for the connected account.
pub async fn call(database: &DatabaseState, tool: &str, arguments: &Value) -> Result<String, String> {
    let token = access_token(database).await?;
    let http = client()?;
    match tool {
        "gmail_search" => gmail_search(&http, &token, arguments).await,
        "gmail_read" => gmail_read(&http, &token, arguments).await,
        "gmail_send" => gmail_send(&http, &token, arguments).await,
        "calendar_events" => calendar_events(&http, &token, arguments).await,
        "calendar_add" => calendar_add(&http, &token, arguments).await,
        "drive_search" => drive_search(&http, &token, arguments).await,
        "drive_read" => drive_read(&http, &token, arguments).await,
        "drive_create" => drive_create(&http, &token, arguments).await,
        other => Err(format!("There is no Google tool named {other}.")),
    }
}

fn header<'a>(message: &'a Value, name: &str) -> &'a str {
    message
        .pointer("/payload/headers")
        .and_then(Value::as_array)
        .and_then(|headers| {
            headers.iter().find(|header| {
                header
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|found| found.eq_ignore_ascii_case(name))
            })
        })
        .and_then(|header| header.get("value"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

async fn gmail_search(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let limit = arguments.get("max_results").and_then(Value::as_u64).unwrap_or(10).clamp(1, 20);
    let mut query = vec![("maxResults", limit.to_string())];
    match text(arguments, "query") {
        "" => query.push(("labelIds", "INBOX".to_string())),
        search => query.push(("q", search.to_string())),
    }
    let found = read_json(http.get(format!("{GMAIL}/messages")).bearer_auth(token).query(&query)).await?;
    let ids: Vec<&str> = found
        .get("messages")
        .and_then(Value::as_array)
        .map(|messages| messages.iter().filter_map(|message| message.get("id")?.as_str()).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok("No emails matched.".into());
    }
    let details = join_all(ids.iter().map(|id| {
        read_json(http.get(format!("{GMAIL}/messages/{id}")).bearer_auth(token).query(&[
            ("format", "metadata"),
            ("metadataHeaders", "From"),
            ("metadataHeaders", "Subject"),
            ("metadataHeaders", "Date"),
        ]))
    }))
    .await;
    let lines: Vec<String> = ids
        .iter()
        .zip(details)
        .filter_map(|(id, message)| message.ok().map(|message| (id, message)))
        .map(|(id, message)| {
            let unread = message
                .get("labelIds")
                .and_then(Value::as_array)
                .is_some_and(|labels| labels.iter().any(|label| label == "UNREAD"));
            format!(
                "- id {id}{}\n  From: {}\n  Subject: {}\n  Date: {}\n  Preview: {}",
                if unread { " (unread)" } else { "" },
                header(&message, "From"),
                header(&message, "Subject"),
                header(&message, "Date"),
                message.get("snippet").and_then(Value::as_str).unwrap_or_default()
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

fn decode_part(data: &str) -> Option<String> {
    let bytes = URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The first part of an email with this type, searching nested parts too.
fn find_part(payload: &Value, mime_type: &str) -> Option<String> {
    if payload.get("mimeType").and_then(Value::as_str) == Some(mime_type) {
        if let Some(text) = payload.pointer("/body/data").and_then(Value::as_str).and_then(decode_part) {
            return Some(text);
        }
    }
    payload
        .get("parts")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|part| find_part(part, mime_type))
}

fn email_text(payload: &Value) -> String {
    find_part(payload, "text/plain")
        .filter(|text| !text.trim().is_empty())
        .or_else(|| find_part(payload, "text/html").map(|html| html_to_text(&html)))
        .unwrap_or_default()
}

async fn gmail_read(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let id = text(arguments, "id");
    if id.is_empty() || !id.chars().all(|character| character.is_ascii_alphanumeric()) {
        return Err("Give the email's id from gmail_search.".into());
    }
    let message = read_json(http.get(format!("{GMAIL}/messages/{id}")).bearer_auth(token).query(&[("format", "full")])).await?;
    let body = email_text(message.get("payload").unwrap_or(&Value::Null));
    let body = if body.is_empty() {
        "(This email has no readable text.)".to_string()
    } else {
        shorten(&body, MAX_TEXT_CHARS)
    };
    Ok(format!(
        "From: {}\nTo: {}\nDate: {}\nSubject: {}\n\n{body}",
        header(&message, "From"),
        header(&message, "To"),
        header(&message, "Date"),
        header(&message, "Subject")
    ))
}

/// A header value kept to one line, so text cannot add headers of its own.
fn one_line(value: &str) -> String {
    value.replace(['\r', '\n'], " ").trim().to_string()
}

fn encoded_word(value: &str) -> String {
    if value.is_ascii() {
        value.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(value))
    }
}

/// The email as Gmail wants it: an internet message, base64url encoded.
fn raw_email(to: &str, cc: &str, subject: &str, body: &str, in_reply_to: &str) -> String {
    let mut message = format!("To: {}\r\n", one_line(to));
    if !cc.is_empty() {
        message.push_str(&format!("Cc: {}\r\n", one_line(cc)));
    }
    message.push_str(&format!("Subject: {}\r\n", encoded_word(&one_line(subject))));
    if !in_reply_to.is_empty() {
        let id = one_line(in_reply_to);
        message.push_str(&format!("In-Reply-To: {id}\r\nReferences: {id}\r\n"));
    }
    message.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=\"UTF-8\"\r\nContent-Transfer-Encoding: base64\r\n\r\n");
    let encoded = STANDARD.encode(body);
    for line in encoded.as_bytes().chunks(76) {
        message.push_str(&String::from_utf8_lossy(line));
        message.push_str("\r\n");
    }
    URL_SAFE_NO_PAD.encode(message)
}

async fn gmail_send(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let (to, body) = (text(arguments, "to"), text(arguments, "body"));
    if !to.contains('@') {
        return Err("Give at least one recipient email address.".into());
    }
    if body.is_empty() {
        return Err("The email has no text.".into());
    }
    let mut subject = text(arguments, "subject").to_string();
    let (mut thread_id, mut in_reply_to) = (String::new(), String::new());
    let reply_to = text(arguments, "reply_to_id");
    if !reply_to.is_empty() {
        if !reply_to.chars().all(|character| character.is_ascii_alphanumeric()) {
            return Err("reply_to_id must be an email id from gmail_search.".into());
        }
        let original = read_json(http.get(format!("{GMAIL}/messages/{reply_to}")).bearer_auth(token).query(&[
            ("format", "metadata"),
            ("metadataHeaders", "Subject"),
            ("metadataHeaders", "Message-ID"),
        ]))
        .await?;
        thread_id = original.get("threadId").and_then(Value::as_str).unwrap_or_default().to_string();
        in_reply_to = header(&original, "Message-ID").to_string();
        if subject.is_empty() {
            let earlier = header(&original, "Subject");
            subject = if earlier.to_lowercase().starts_with("re:") {
                earlier.to_string()
            } else {
                format!("Re: {earlier}")
            };
        }
    }
    let mut request = json!({ "raw": raw_email(to, text(arguments, "cc"), &subject, body, &in_reply_to) });
    if !thread_id.is_empty() {
        request["threadId"] = json!(thread_id);
    }
    read_json(http.post(format!("{GMAIL}/messages/send")).bearer_auth(token).json(&request)).await?;
    Ok(format!("The email was sent to {to}."))
}

/// One calendar event as a line of text.
fn event_line(event: &Value) -> String {
    let field = |pointer: &str| event.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
    let clock = |pointer: &str| {
        DateTime::parse_from_rfc3339(field(pointer))
            .map(|time| time.with_timezone(&Local))
            .ok()
    };
    let when = match (clock("/start/dateTime"), clock("/end/dateTime")) {
        (Some(start), Some(end)) if start.date_naive() == end.date_naive() => {
            format!("{} to {}", start.format("%a %-d %b %Y, %H:%M"), end.format("%H:%M"))
        }
        (Some(start), Some(end)) => format!("{} to {}", start.format("%a %-d %b %Y, %H:%M"), end.format("%a %-d %b, %H:%M")),
        _ => format!("{} (all day)", field("/start/date")),
    };
    let mut line = format!("- {when}: {}", if field("/summary").is_empty() { "(no title)" } else { field("/summary") });
    if !field("/location").is_empty() {
        line.push_str(&format!(" at {}", field("/location")));
    }
    line
}

async fn calendar_events(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let from = match text(arguments, "from") {
        "" => Local::now(),
        value => parse_when(value)?.0,
    };
    let to = match text(arguments, "to") {
        "" => from + TimeSpan::days(7),
        // A day given as the end means "through the end of that day".
        value => match parse_when(value)? {
            (day, true) => day + TimeSpan::days(1),
            (time, false) => time,
        },
    };
    if to <= from {
        return Err("The end of the period must be after its start.".into());
    }
    let mut query = vec![
        ("timeMin", from.to_rfc3339()),
        ("timeMax", to.to_rfc3339()),
        ("singleEvents", "true".to_string()),
        ("orderBy", "startTime".to_string()),
        ("maxResults", "50".to_string()),
    ];
    if !text(arguments, "query").is_empty() {
        query.push(("q", text(arguments, "query").to_string()));
    }
    let found = read_json(http.get(format!("{CALENDAR}/events")).bearer_auth(token).query(&query)).await?;
    let lines: Vec<String> = found
        .get("items")
        .and_then(Value::as_array)
        .map(|events| events.iter().map(event_line).collect())
        .unwrap_or_default();
    if lines.is_empty() {
        return Ok("There are no events in that period.".into());
    }
    Ok(lines.join("\n"))
}

/// The event to create, in Google's shape.
fn new_event(arguments: &Value) -> Result<Value, String> {
    let title = text(arguments, "title");
    if title.is_empty() {
        return Err("Give the event a title.".into());
    }
    let (start, all_day) = parse_when(text(arguments, "start"))?;
    let end = match text(arguments, "end") {
        "" if all_day => start,
        "" => start + TimeSpan::hours(1),
        value => parse_when(value)?.0,
    };
    if end < start {
        return Err("The event cannot end before it starts.".into());
    }
    let mut event = if all_day {
        // Google's end date is the day after the last day of the event.
        json!({
            "start": { "date": start.format("%Y-%m-%d").to_string() },
            "end": { "date": (end + TimeSpan::days(1)).format("%Y-%m-%d").to_string() }
        })
    } else {
        json!({ "start": { "dateTime": start.to_rfc3339() }, "end": { "dateTime": end.to_rfc3339() } })
    };
    event["summary"] = json!(title);
    for key in ["description", "location"] {
        if !text(arguments, key).is_empty() {
            event[key] = json!(text(arguments, key));
        }
    }
    let invited = addresses(arguments, "attendees");
    if !invited.is_empty() {
        event["attendees"] = invited.iter().map(|email| json!({ "email": email })).collect();
    }
    Ok(event)
}

async fn calendar_add(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let event = new_event(arguments)?;
    let invites = if event.get("attendees").is_some() { "all" } else { "none" };
    let created = read_json(
        http.post(format!("{CALENDAR}/events"))
            .bearer_auth(token)
            .query(&[("sendUpdates", invites)])
            .json(&event),
    )
    .await?;
    Ok(format!("Added to the calendar:\n{}", event_line(&created)))
}

const DOC: &str = "application/vnd.google-apps.document";
const SHEET: &str = "application/vnd.google-apps.spreadsheet";
const SLIDES: &str = "application/vnd.google-apps.presentation";
const FOLDER: &str = "application/vnd.google-apps.folder";

/// A file type in words.
fn kind_name(mime_type: &str) -> &str {
    match mime_type {
        DOC => "Google Doc",
        SHEET => "Google Sheet",
        SLIDES => "Google Slides",
        FOLDER => "folder",
        "application/pdf" => "PDF",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "Word document",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "Excel workbook",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "PowerPoint deck",
        other => other,
    }
}

/// The Drive search for these words and this kind of file.
fn drive_query(words: &str, kind: &str) -> String {
    let mut parts = vec!["trashed = false".to_string()];
    if !words.is_empty() {
        let quoted = words.replace('\\', "\\\\").replace('\'', "\\'");
        parts.push(format!("fullText contains '{quoted}'"));
    }
    let mime_type = match kind {
        "doc" => DOC,
        "sheet" => SHEET,
        "slides" => SLIDES,
        "folder" => FOLDER,
        "pdf" => "application/pdf",
        _ => "",
    };
    if !mime_type.is_empty() {
        parts.push(format!("mimeType = '{mime_type}'"));
    }
    parts.join(" and ")
}

fn file_line(file: &Value) -> String {
    let field = |key: &str| file.get(key).and_then(Value::as_str).unwrap_or_default();
    format!(
        "- id {}\n  Name: {}\n  Kind: {}\n  Changed: {}\n  Link: {}",
        field("id"),
        field("name"),
        kind_name(field("mimeType")),
        field("modifiedTime"),
        field("webViewLink")
    )
}

async fn drive_search(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let words = text(arguments, "query");
    let limit = arguments.get("max_results").and_then(Value::as_u64).unwrap_or(10).clamp(1, 25);
    let mut query = vec![
        ("q", drive_query(words, text(arguments, "kind"))),
        ("pageSize", limit.to_string()),
        ("fields", "files(id,name,mimeType,modifiedTime,webViewLink)".to_string()),
    ];
    // Google orders a text search by relevance and refuses another order.
    if words.is_empty() {
        query.push(("orderBy", "modifiedTime desc".to_string()));
    }
    let found = read_json(http.get(DRIVE).bearer_auth(token).query(&query)).await?;
    let lines: Vec<String> = found
        .get("files")
        .and_then(Value::as_array)
        .map(|files| files.iter().map(file_line).collect())
        .unwrap_or_default();
    if lines.is_empty() {
        return Ok("No files matched.".into());
    }
    Ok(lines.join("\n"))
}

fn valid_file_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
}

/// How a file's text is fetched: `Some(export type)` for Google's own
/// formats, `Some("")` for a file that already is text, `None` for the rest.
fn text_source(mime_type: &str) -> Option<&'static str> {
    match mime_type {
        DOC | SLIDES => Some("text/plain"),
        SHEET => Some("text/csv"),
        other if other.starts_with("text/") => Some(""),
        "application/json" | "application/xml" | "application/x-yaml" => Some(""),
        _ => None,
    }
}

async fn read_text(request: RequestBuilder) -> Result<String, String> {
    let response = request
        .send()
        .await
        .map_err(|error| format!("Could not reach Google: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.json::<Value>().await.unwrap_or(Value::Null);
        return Err(google_error(status.as_u16(), &body));
    }
    response.text().await.map_err(|error| format!("Could not read the file: {error}"))
}

async fn drive_read(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let id = text(arguments, "id");
    if !valid_file_id(id) {
        return Err("Give the file's id from drive_search.".into());
    }
    let file = read_json(http.get(format!("{DRIVE}/{id}")).bearer_auth(token).query(&[("fields", "name,mimeType,webViewLink")])).await?;
    let field = |key: &str| file.get(key).and_then(Value::as_str).unwrap_or_default();
    let (name, mime_type) = (field("name"), field("mimeType"));
    let content = match text_source(mime_type) {
        Some("") => read_text(http.get(format!("{DRIVE}/{id}")).bearer_auth(token).query(&[("alt", "media")])).await?,
        Some(export) => read_text(http.get(format!("{DRIVE}/{id}/export")).bearer_auth(token).query(&[("mimeType", export)])).await?,
        None => {
            return Ok(format!(
                "\"{name}\" is a {} and cannot be read as text here. Its link: {}",
                kind_name(mime_type),
                field("webViewLink")
            ))
        }
    };
    let content = content.trim_start_matches('\u{feff}').trim();
    if content.is_empty() {
        return Ok(format!("\"{name}\" ({}) is empty.", kind_name(mime_type)));
    }
    Ok(format!("Name: {name}\nKind: {}\n\n{}", kind_name(mime_type), shorten(content, MAX_TEXT_CHARS)))
}

/// The upload that makes Google convert text into a Doc or a Sheet:
/// `(content type, body)`.
fn new_file_upload(title: &str, kind: &str, content: &str) -> (String, String) {
    let (target, source) = if kind == "sheet" { (SHEET, "text/csv") } else { (DOC, "text/markdown") };
    let boundary = "aeris-bot-file";
    let details = json!({ "name": title, "mimeType": target });
    let body = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{details}\r\n--{boundary}\r\nContent-Type: {source}; charset=UTF-8\r\n\r\n{content}\r\n--{boundary}--\r\n"
    );
    (format!("multipart/related; boundary={boundary}"), body)
}

async fn drive_create(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let (title, kind, content) = (text(arguments, "title"), text(arguments, "kind"), text(arguments, "content"));
    if title.is_empty() || content.is_empty() {
        return Err("Give the new file a title and its content.".into());
    }
    if !["doc", "sheet"].contains(&kind) {
        return Err("kind must be doc or sheet.".into());
    }
    let (content_type, body) = new_file_upload(title, kind, content);
    let created = read_json(
        http.post(DRIVE_UPLOAD)
            .bearer_auth(token)
            .query(&[("uploadType", "multipart"), ("fields", "id,name,mimeType,webViewLink")])
            .header("Content-Type", content_type)
            .body(body),
    )
    .await?;
    let link = created.get("webViewLink").and_then(Value::as_str).unwrap_or_default();
    Ok(format!("Created \"{title}\" in Google Drive: {link}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_page_asks_for_a_lasting_sign_in_with_every_permission() {
        let url = Url::parse(&sign_in_url("abc.apps.googleusercontent.com", "http://127.0.0.1:5000", "state-1", "challenge-1")).unwrap();
        let value = |key: &str| url.query_pairs().find(|(name, _)| name == key).map(|(_, value)| value.into_owned()).unwrap();
        assert_eq!(value("redirect_uri"), "http://127.0.0.1:5000");
        assert_eq!((value("access_type").as_str(), value("prompt").as_str()), ("offline", "consent"));
        assert_eq!(value("scope").split(' ').count(), 5);
        assert_eq!(value("code_challenge_method"), "S256");
        assert_eq!(value("code_challenge"), "challenge-1");
    }

    #[test]
    fn builds_an_email_that_cannot_smuggle_in_headers() {
        let raw = raw_email("a@example.com", "", "Hello\r\nBcc: evil@example.com", "Line one\nසුභ දවසක්", "<id-1@mail>");
        let message = String::from_utf8(URL_SAFE_NO_PAD.decode(raw).unwrap()).unwrap();
        let (headers, body) = message.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("To: a@example.com\r\n"));
        assert!(headers.contains("Subject: Hello  Bcc: evil@example.com\r\n"));
        assert!(!headers.contains("\r\nBcc:") && !headers.contains("Cc:\u{20}\r\n"));
        assert!(headers.contains("In-Reply-To: <id-1@mail>\r\nReferences: <id-1@mail>"));
        let decoded = STANDARD.decode(body.replace("\r\n", "")).unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "Line one\nසුභ දවසක්");
        assert!(raw_email("a@example.com", "", "ආයුබෝවන්", "x", "").len() > 10);
        assert!(encoded_word("ආයුබෝවන්").starts_with("=?UTF-8?B?"));
    }

    #[test]
    fn reads_plain_text_first_and_falls_back_to_the_web_page_version() {
        let encode = |text: &str| URL_SAFE_NO_PAD.encode(text);
        let both = json!({ "mimeType": "multipart/alternative", "parts": [
            { "mimeType": "text/plain", "body": { "data": encode("Plain hello") } },
            { "mimeType": "text/html", "body": { "data": encode("<p>HTML hello</p>") } }
        ]});
        assert_eq!(email_text(&both), "Plain hello");
        let html_only = json!({ "mimeType": "multipart/mixed", "parts": [{ "mimeType": "multipart/alternative", "parts": [
            { "mimeType": "text/html", "body": { "data": encode("<html><head><style>p { color: red }</style></head><body><p>Hi&nbsp;Rohan,</p><div>Total: 5 &lt; 10<br>Thanks</div><script>track()</script></body></html>") } }
        ]}]});
        assert_eq!(email_text(&html_only), "Hi Rohan,\n\nTotal: 5 < 10\nThanks");
        assert_eq!(email_text(&json!({})), "");
    }

    #[test]
    fn builds_timed_and_all_day_events() {
        let timed = new_event(&json!({ "title": "Staff meeting", "start": "2026-11-20T14:30", "attendees": ["a@example.com", " "] })).unwrap();
        let start = DateTime::parse_from_rfc3339(timed["start"]["dateTime"].as_str().unwrap()).unwrap();
        let end = DateTime::parse_from_rfc3339(timed["end"]["dateTime"].as_str().unwrap()).unwrap();
        assert_eq!((end - start).num_minutes(), 60);
        assert_eq!(timed["attendees"], json!([{ "email": "a@example.com" }]));
        let all_day = new_event(&json!({ "title": "Sports meet", "start": "2026-11-20" })).unwrap();
        assert_eq!((all_day["start"]["date"].as_str(), all_day["end"]["date"].as_str()), (Some("2026-11-20"), Some("2026-11-21")));
        assert!(new_event(&json!({ "title": "", "start": "2026-11-20" })).is_err());
        assert!(new_event(&json!({ "title": "Back to front", "start": "2026-11-20T10:00", "end": "2026-11-20T09:00" })).is_err());
    }

    #[test]
    fn describes_what_needs_approval_and_what_was_done() {
        let email = json!({ "to": "principal@example.com", "subject": "Leave", "body": "I will be away on Friday." });
        let (summary, detail) = approval("gmail_send", &email);
        assert_eq!(summary, "Send an email to principal@example.com");
        assert_eq!(detail, "To: principal@example.com\nSubject: Leave\n\nI will be away on Friday.");
        assert_eq!(done_line("gmail_send", &email), "Sent an email to principal@example.com");
        let event = json!({ "title": "Staff meeting", "start": "2026-11-20T14:30", "attendees": ["a@example.com"] });
        let (summary, detail) = approval("calendar_add", &event);
        assert_eq!(summary, "Add \"Staff meeting\" to the calendar");
        assert!(detail.contains("Invitations go to: a@example.com"));
        assert_eq!(done_line("gmail_search", &json!({})), "Checked the Gmail inbox");
        let asking: Vec<&str> = TOOLS.iter().filter(|tool| tool.asks).map(|tool| tool.name).collect();
        assert_eq!(asking, ["gmail_send", "calendar_add", "drive_create"]);
    }

    #[test]
    fn lists_events_with_local_times() {
        let timed = json!({ "summary": "Staff meeting", "location": "Library", "start": { "dateTime": "2026-11-20T14:30:00+05:30" }, "end": { "dateTime": "2026-11-20T15:30:00+05:30" } });
        let line = event_line(&timed);
        assert!(line.starts_with("- ") && line.ends_with(": Staff meeting at Library") && line.contains(" to "));
        let all_day = json!({ "start": { "date": "2026-11-20" }, "end": { "date": "2026-11-21" } });
        assert_eq!(event_line(&all_day), "- 2026-11-20 (all day): (no title)");
    }

    #[test]
    fn searches_drive_by_words_and_kind_without_breaking_on_quotes() {
        assert_eq!(drive_query("", ""), "trashed = false");
        assert_eq!(drive_query("Rohan's plan", "sheet"), "trashed = false and fullText contains 'Rohan\\'s plan' and mimeType = 'application/vnd.google-apps.spreadsheet'");
        let line = file_line(&json!({ "id": "f1", "name": "Term plan", "mimeType": DOC, "modifiedTime": "2026-11-10T08:00:00Z", "webViewLink": "https://docs.google.com/x" }));
        assert!(line.contains("Kind: Google Doc") && line.starts_with("- id f1"));
    }

    #[test]
    fn knows_which_drive_files_can_be_read_as_text() {
        assert_eq!(text_source(DOC), Some("text/plain"));
        assert_eq!(text_source(SHEET), Some("text/csv"));
        assert_eq!(text_source(SLIDES), Some("text/plain"));
        assert_eq!(text_source("text/markdown"), Some(""));
        assert_eq!(text_source("application/pdf"), None);
        assert!(valid_file_id("1AbC-d_9") && !valid_file_id("../x") && !valid_file_id(""));
    }

    #[test]
    fn new_files_are_uploaded_for_google_to_convert() {
        let (content_type, body) = new_file_upload("Marks", "sheet", "Name,ICT\nNimal,87");
        assert_eq!(content_type, "multipart/related; boundary=aeris-bot-file");
        let details: Value = body.lines().find_map(|line| serde_json::from_str(line).ok()).unwrap();
        assert_eq!(details, json!({ "name": "Marks", "mimeType": "application/vnd.google-apps.spreadsheet" }));
        assert!(body.contains("Content-Type: text/csv; charset=UTF-8\r\n\r\nName,ICT\nNimal,87\r\n--aeris-bot-file--"));
        assert!(new_file_upload("Notes", "doc", "# Title").1.contains("text/markdown"));
        let (summary, detail) = approval("drive_create", &json!({ "title": "Marks", "kind": "sheet", "content": "Name,ICT" }));
        assert_eq!((summary.as_str(), detail.as_str()), ("Create the Google Sheet \"Marks\"", "Name,ICT"));
    }
}
