//! A connected Microsoft account: Outlook mail, Outlook calendar and
//! OneDrive tools for the team, through Microsoft Graph.
//!
//! The user registers their own app in Microsoft Entra and signs in from the
//! Plugins dialog. Tokens stay in the app's database on this Mac.

use crate::{
    database::{now_ms, DatabaseState},
    signin::{self, SignIn},
    toolkit::{self, addresses, client, html_to_text, parse_when, shorten, text, ToolSpec, MAX_TEXT_CHARS},
};
use chrono::{DateTime, Duration as TimeSpan, Local, NaiveDateTime, TimeZone, Utc};
use reqwest::{Client, RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::State;

const AUTHORITY: &str = "https://login.microsoftonline.com/common/oauth2/v2.0";
const GRAPH: &str = "https://graph.microsoft.com/v1.0/me";
const SETUP_URL: &str = "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade";
/// Read mail, send mail, read and add calendar events, and read OneDrive
/// files. `offline_access` keeps the sign-in alive.
const SCOPES: &str = "offline_access User.Read Mail.Read Mail.Send Calendars.ReadWrite Files.Read";
const KEY: &str = "microsoft";
const RECONNECT: &str = "Microsoft access has expired or was withdrawn. Connect the Microsoft account again in Plugins.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Account {
    client_id: String,
    refresh_token: String,
    access_token: String,
    /// When the access token stops working, in milliseconds.
    expires_at: i64,
    email: String,
}

/// What the Plugins dialog shows. Tokens never leave Rust.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrosoftStatus {
    pub connected: bool,
    pub email: String,
    pub client_id: String,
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

fn status_of(account: &Account) -> MicrosoftStatus {
    MicrosoftStatus {
        connected: !account.refresh_token.is_empty(),
        email: account.email.clone(),
        client_id: account.client_id.clone(),
    }
}

/// The connected account's address, or `None` when no account is connected.
pub fn connected_email(database: &DatabaseState) -> Option<String> {
    let account = load(database);
    (!account.refresh_token.is_empty()).then_some(account.email)
}

#[tauri::command]
pub fn microsoft_status(database: State<'_, DatabaseState>) -> MicrosoftStatus {
    status_of(&load(&database))
}

/// Opens the Microsoft Entra page where the app is registered.
#[tauri::command]
pub fn open_microsoft_setup() -> Result<(), String> {
    signin::open_in_browser(SETUP_URL)
}

/// The message Microsoft gave for a failed request, in a sentence.
fn microsoft_error(status: u16, body: &Value) -> String {
    let detail = body
        .pointer("/error/message")
        .or_else(|| body.get("error_description"))
        .and_then(Value::as_str)
        .unwrap_or("no details given");
    // Sign-in errors carry a long trace after the first line.
    let detail = detail.lines().next().unwrap_or(detail);
    match status {
        0 => format!("Could not reach Microsoft: {}", body.as_str().unwrap_or_default()),
        401 => RECONNECT.to_string(),
        _ => format!("Microsoft answered with an error ({status}): {detail}"),
    }
}

async fn read_json(request: RequestBuilder) -> Result<Value, String> {
    toolkit::send(request)
        .await
        .map_err(|(status, body)| microsoft_error(status, &body))
}

/// The address the sign-in page is opened at.
fn sign_in_url(client_id: &str, redirect: &str, state: &str, challenge: &str) -> String {
    Url::parse_with_params(
        &format!("{AUTHORITY}/authorize"),
        [
            ("client_id", client_id),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("response_mode", "query"),
            ("scope", SCOPES),
            ("state", state),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ],
    )
    .map(String::from)
    .unwrap_or_default()
}

fn looks_like_client_id(value: &str) -> bool {
    value.len() == 36
        && value.chars().enumerate().all(|(index, character)| match index {
            8 | 13 | 18 | 23 => character == '-',
            _ => character.is_ascii_hexdigit(),
        })
}

/// Keeps what a token answer holds: `(access token, refresh token, expiry)`.
fn tokens_from(answer: &Value) -> (String, String, i64) {
    let field = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let lifetime = answer.get("expires_in").and_then(Value::as_i64).unwrap_or(3_600);
    (field("access_token"), field("refresh_token"), now_ms() + lifetime * 1_000)
}

/// Signs in to Microsoft in the browser and stores the account.
#[tauri::command]
pub async fn microsoft_connect(client_id: String, database: State<'_, DatabaseState>) -> Result<MicrosoftStatus, String> {
    let client_id = client_id.trim().to_string();
    if !looks_like_client_id(&client_id) {
        return Err("The application (client) ID looks like 1a2b3c4d-0000-0000-0000-123456789abc.".into());
    }
    // Microsoft accepts any port on `http://localhost` for a desktop app.
    let sign_in = SignIn::begin("localhost", "").await?;
    let (redirect, verifier) = (sign_in.redirect.clone(), sign_in.verifier.clone());
    let page = sign_in_url(&client_id, &redirect, &sign_in.state, &sign_in.challenge);
    let code = sign_in.finish(&page, "Microsoft").await?;

    let http = client()?;
    let answer = read_json(http.post(format!("{AUTHORITY}/token")).form(&[
        ("client_id", client_id.as_str()),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("code_verifier", verifier.as_str()),
        ("grant_type", "authorization_code"),
        ("scope", SCOPES),
    ]))
    .await?;
    let (access_token, refresh_token, expires_at) = tokens_from(&answer);
    if access_token.is_empty() || refresh_token.is_empty() {
        return Err("Microsoft did not return a lasting sign-in. Try connecting again.".into());
    }
    let profile = read_json(http.get(GRAPH).bearer_auth(&access_token).query(&[("$select", "mail,userPrincipalName")])).await?;
    let email = ["mail", "userPrincipalName"]
        .iter()
        .find_map(|key| profile.get(*key).and_then(Value::as_str).filter(|value| !value.is_empty()))
        .unwrap_or_default()
        .to_string();
    let account = Account { client_id, refresh_token, access_token, expires_at, email };
    save(&database, &account)?;
    Ok(status_of(&account))
}

/// Forgets the sign-in on this Mac. The application ID is kept so connecting
/// again is one click.
#[tauri::command]
pub fn microsoft_disconnect(database: State<'_, DatabaseState>) -> Result<MicrosoftStatus, String> {
    let account = Account { client_id: load(&database).client_id, ..Account::default() };
    save(&database, &account)?;
    Ok(status_of(&account))
}

/// A working access token, renewed when the saved one is about to run out.
async fn access_token(database: &DatabaseState) -> Result<String, String> {
    let mut account = load(database);
    if account.refresh_token.is_empty() {
        return Err("No Microsoft account is connected. It can be connected in Plugins.".into());
    }
    if account.expires_at > now_ms() + 60_000 {
        return Ok(account.access_token);
    }
    let answer = toolkit::send(client()?.post(format!("{AUTHORITY}/token")).form(&[
        ("client_id", account.client_id.as_str()),
        ("refresh_token", account.refresh_token.as_str()),
        ("grant_type", "refresh_token"),
        ("scope", SCOPES),
    ]))
    .await
    .map_err(|(status, body)| if status == 400 { RECONNECT.to_string() } else { microsoft_error(status, &body) })?;
    let (access_token, refresh_token, expires_at) = tokens_from(&answer);
    if access_token.is_empty() {
        return Err(RECONNECT.into());
    }
    account.access_token = access_token;
    account.expires_at = expires_at;
    // Microsoft hands out a new refresh token each time.
    if !refresh_token.is_empty() {
        account.refresh_token = refresh_token;
    }
    save(database, &account)?;
    Ok(account.access_token)
}

pub const TOOLS: [ToolSpec; 7] = [
    ToolSpec {
        name: "outlook_search",
        description: "Search the user's Outlook mail. Returns matching emails with an id, sender, subject, date and a short preview. With no query, the latest emails in the inbox.",
        schema: || json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Words to look for, such as a sender's name or a subject. Leave empty for the latest emails in the inbox." },
                "max_results": { "type": "integer", "description": "How many emails to return, 1 to 20. Default 10." }
            }
        }),
        asks: false,
    },
    ToolSpec {
        name: "outlook_read",
        description: "Read one Outlook email in full. Use an id from outlook_search.",
        schema: || json!({
            "type": "object",
            "properties": { "id": { "type": "string", "description": "The email's id from outlook_search." } },
            "required": ["id"]
        }),
        asks: false,
    },
    ToolSpec {
        name: "outlook_send",
        description: "Send an email from the user's Outlook address. The user sees the full email and approves it before it goes out.",
        schema: || json!({
            "type": "object",
            "properties": {
                "to": { "type": "string", "description": "Recipient addresses, separated by commas. Not needed for a reply." },
                "cc": { "type": "string", "description": "Addresses to copy, separated by commas." },
                "subject": { "type": "string" },
                "body": { "type": "string", "description": "The email text, as plain text." },
                "reply_to_id": { "type": "string", "description": "To reply to an email's sender within the same conversation, that email's id." }
            },
            "required": ["body"]
        }),
        asks: true,
    },
    ToolSpec {
        name: "outlook_events",
        description: "List events on the user's Outlook calendar between two times, earliest first.",
        schema: || json!({
            "type": "object",
            "properties": {
                "from": { "type": "string", "description": "Start of the period, as YYYY-MM-DD or YYYY-MM-DDTHH:MM in the Mac's local time. Default: now." },
                "to": { "type": "string", "description": "End of the period, same format. Default: seven days after the start." }
            }
        }),
        asks: false,
    },
    ToolSpec {
        name: "outlook_add_event",
        description: "Add an event to the user's Outlook calendar. The user approves it first. People listed as attendees are sent an invitation.",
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
        name: "onedrive_search",
        description: "Find files in the user's OneDrive by name or content. Returns each file's id, name, when it last changed, and a link.",
        schema: || json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Words to look for." },
                "max_results": { "type": "integer", "description": "How many files to return, 1 to 25. Default 10." }
            },
            "required": ["query"]
        }),
        asks: false,
    },
    ToolSpec {
        name: "onedrive_read",
        description: "Read a plain text file from OneDrive (such as .txt, .md, .csv or .json). Word, Excel and PowerPoint files cannot be read as text; their link is returned instead. Use an id from onedrive_search.",
        schema: || json!({
            "type": "object",
            "properties": { "id": { "type": "string", "description": "The file's id from onedrive_search." } },
            "required": ["id"]
        }),
        asks: false,
    },
];

/// The question put to the user before a tool that asks: `(summary, detail)`.
pub fn approval(tool: &str, arguments: &Value) -> (String, String) {
    match tool {
        "outlook_send" => {
            let reply = !text(arguments, "reply_to_id").is_empty();
            let to = text(arguments, "to");
            let mut detail = if to.is_empty() { "To: the sender of the email being answered".to_string() } else { format!("To: {to}") };
            if !text(arguments, "cc").is_empty() {
                detail.push_str(&format!("\nCc: {}", text(arguments, "cc")));
            }
            let subject = match (text(arguments, "subject"), reply) {
                ("", true) => "(reply in the same conversation)",
                ("", false) => "(no subject)",
                (subject, _) => subject,
            };
            detail.push_str(&format!("\nSubject: {subject}\n\n{}", shorten(text(arguments, "body"), 2_000)));
            let summary = if to.is_empty() { "Send a reply from Outlook".to_string() } else { format!("Send an Outlook email to {}", shorten(to, 80)) };
            (summary, detail)
        }
        "outlook_add_event" => {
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
            (format!("Add \"{}\" to the Outlook calendar", shorten(text(arguments, "title"), 80)), detail)
        }
        other => (format!("Use {}", other.replace('_', " ")), String::new()),
    }
}

/// The line added to the thread once a tool has run.
pub fn done_line(tool: &str, arguments: &Value) -> String {
    match tool {
        "outlook_search" if text(arguments, "query").is_empty() => "Checked the Outlook inbox".to_string(),
        "outlook_search" => format!("Searched Outlook for \"{}\"", shorten(text(arguments, "query"), 80)),
        "outlook_read" => "Read an Outlook email".to_string(),
        "outlook_send" if text(arguments, "to").is_empty() => "Sent a reply from Outlook".to_string(),
        "outlook_send" => format!("Sent an Outlook email to {}", shorten(text(arguments, "to"), 80)),
        "outlook_events" => "Checked the Outlook calendar".to_string(),
        "outlook_add_event" => format!("Added \"{}\" to the Outlook calendar", shorten(text(arguments, "title"), 80)),
        "onedrive_search" => format!("Searched OneDrive for \"{}\"", shorten(text(arguments, "query"), 80)),
        "onedrive_read" => "Read a OneDrive file".to_string(),
        other => format!("Used {}", other.replace('_', " ")),
    }
}

/// Runs one of the tools for the connected account.
pub async fn call(database: &DatabaseState, tool: &str, arguments: &Value) -> Result<String, String> {
    let token = access_token(database).await?;
    let http = client()?;
    match tool {
        "outlook_search" => outlook_search(&http, &token, arguments).await,
        "outlook_read" => outlook_read(&http, &token, arguments).await,
        "outlook_send" => outlook_send(&http, &token, arguments).await,
        "outlook_events" => outlook_events(&http, &token, arguments).await,
        "outlook_add_event" => outlook_add_event(&http, &token, arguments).await,
        "onedrive_search" => onedrive_search(&http, &token, arguments).await,
        "onedrive_read" => onedrive_read(&http, &token, arguments).await,
        other => Err(format!("There is no Microsoft tool named {other}.")),
    }
}

/// Graph ids are long and may hold `-`, `_`, `=` and `!`, never a slash.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() < 400
        && id.chars().all(|character| character.is_ascii_alphanumeric() || "-_=!.".contains(character))
}

/// `Name <address>` for a sender or recipient.
fn person(entry: &Value) -> String {
    let field = |key: &str| entry.pointer(&format!("/emailAddress/{key}")).and_then(Value::as_str).unwrap_or_default();
    match (field("name"), field("address")) {
        ("", address) => address.to_string(),
        (name, address) if name == address => address.to_string(),
        (name, address) => format!("{name} <{address}>"),
    }
}

fn recipients(list: &[String]) -> Value {
    list.iter().map(|address| json!({ "emailAddress": { "address": address } })).collect()
}

async fn outlook_search(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let limit = arguments.get("max_results").and_then(Value::as_u64).unwrap_or(10).clamp(1, 20);
    let mut query = vec![
        ("$top", limit.to_string()),
        ("$select", "id,subject,from,receivedDateTime,bodyPreview,isRead".to_string()),
    ];
    let words = text(arguments, "query");
    let url = if words.is_empty() {
        query.push(("$orderby", "receivedDateTime desc".to_string()));
        format!("{GRAPH}/mailFolders/inbox/messages")
    } else {
        // A search is ordered by Microsoft and takes the words in quotes.
        query.push(("$search", format!("\"{}\"", words.replace('"', " "))));
        format!("{GRAPH}/messages")
    };
    let found = read_json(http.get(url).bearer_auth(token).query(&query)).await?;
    let lines: Vec<String> = found
        .get("value")
        .and_then(Value::as_array)
        .map(|messages| {
            messages
                .iter()
                .map(|message| {
                    let field = |key: &str| message.get(key).and_then(Value::as_str).unwrap_or_default();
                    format!(
                        "- id {}{}\n  From: {}\n  Subject: {}\n  Date: {}\n  Preview: {}",
                        field("id"),
                        if message.get("isRead") == Some(&json!(false)) { " (unread)" } else { "" },
                        person(message.get("from").unwrap_or(&Value::Null)),
                        field("subject"),
                        field("receivedDateTime"),
                        shorten(&field("bodyPreview").split_whitespace().collect::<Vec<_>>().join(" "), 200)
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if lines.is_empty() {
        return Ok("No emails matched.".into());
    }
    Ok(lines.join("\n"))
}

async fn outlook_read(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let id = text(arguments, "id");
    if !valid_id(id) {
        return Err("Give the email's id from outlook_search.".into());
    }
    let message = read_json(
        http.get(format!("{GRAPH}/messages/{id}"))
            .bearer_auth(token)
            .header("Prefer", "outlook.body-content-type=\"text\"")
            .query(&[("$select", "subject,from,toRecipients,receivedDateTime,body")]),
    )
    .await?;
    let field = |pointer: &str| message.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
    let body = if field("/body/contentType").eq_ignore_ascii_case("html") {
        html_to_text(field("/body/content"))
    } else {
        field("/body/content").trim().to_string()
    };
    let to: Vec<String> = message
        .get("toRecipients")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(person).collect())
        .unwrap_or_default();
    Ok(format!(
        "From: {}\nTo: {}\nDate: {}\nSubject: {}\n\n{}",
        person(message.get("from").unwrap_or(&Value::Null)),
        to.join(", "),
        field("/receivedDateTime"),
        field("/subject"),
        if body.is_empty() { "(This email has no readable text.)".to_string() } else { shorten(&body, MAX_TEXT_CHARS) }
    ))
}

/// Sends a request whose success has no content to read.
async fn send_empty(request: RequestBuilder) -> Result<(), String> {
    let response = request
        .send()
        .await
        .map_err(|error| format!("Could not reach Microsoft: {error}"))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    Err(microsoft_error(status.as_u16(), &body))
}

async fn outlook_send(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let body = text(arguments, "body");
    if body.is_empty() {
        return Err("The email has no text.".into());
    }
    let (to, cc) = (addresses(arguments, "to"), addresses(arguments, "cc"));
    if to.iter().chain(&cc).any(|address| !address.contains('@')) {
        return Err("Every recipient must be an email address.".into());
    }
    let reply_to = text(arguments, "reply_to_id");
    if !reply_to.is_empty() {
        if !valid_id(reply_to) {
            return Err("reply_to_id must be an email id from outlook_search.".into());
        }
        // A reply goes to the sender; extra addresses are added to it.
        let mut request = json!({ "comment": body });
        if !to.is_empty() || !cc.is_empty() {
            request["message"] = json!({ "toRecipients": recipients(&to), "ccRecipients": recipients(&cc) });
        }
        send_empty(http.post(format!("{GRAPH}/messages/{reply_to}/reply")).bearer_auth(token).json(&request)).await?;
        return Ok("The reply was sent.".into());
    }
    if to.is_empty() {
        return Err("Give at least one recipient email address.".into());
    }
    let request = json!({ "message": {
        "subject": text(arguments, "subject"),
        "body": { "contentType": "Text", "content": body },
        "toRecipients": recipients(&to),
        "ccRecipients": recipients(&cc)
    }});
    send_empty(http.post(format!("{GRAPH}/sendMail")).bearer_auth(token).json(&request)).await?;
    Ok(format!("The email was sent to {}.", to.join(", ")))
}

/// A time as Graph wants it in a request body, in UTC.
fn graph_time(time: DateTime<Local>) -> Value {
    json!({ "dateTime": time.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC" })
}

/// A UTC time from a Graph answer, such as `2026-11-20T09:00:00.0000000`.
fn from_graph_time(value: &str) -> Option<DateTime<Local>> {
    let seconds = value.split('.').next()?;
    let naive = NaiveDateTime::parse_from_str(seconds, "%Y-%m-%dT%H:%M:%S").ok()?;
    Some(Utc.from_utc_datetime(&naive).with_timezone(&Local))
}

/// One calendar event as a line of text.
fn event_line(event: &Value) -> String {
    let field = |pointer: &str| event.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
    let all_day = event.get("isAllDay") == Some(&json!(true));
    let when = match (from_graph_time(field("/start/dateTime")), from_graph_time(field("/end/dateTime"))) {
        // An all-day event is stored as midnight to midnight in UTC.
        _ if all_day => format!("{} (all day)", field("/start/dateTime").split('T').next().unwrap_or_default()),
        (Some(start), Some(end)) if start.date_naive() == end.date_naive() => {
            format!("{} to {}", start.format("%a %-d %b %Y, %H:%M"), end.format("%H:%M"))
        }
        (Some(start), Some(end)) => format!("{} to {}", start.format("%a %-d %b %Y, %H:%M"), end.format("%a %-d %b, %H:%M")),
        _ => "(time unknown)".to_string(),
    };
    let mut line = format!("- {when}: {}", if field("/subject").is_empty() { "(no title)" } else { field("/subject") });
    if !field("/location/displayName").is_empty() {
        line.push_str(&format!(" at {}", field("/location/displayName")));
    }
    line
}

async fn outlook_events(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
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
    let found = read_json(
        http.get(format!("{GRAPH}/calendarView"))
            .bearer_auth(token)
            .header("Prefer", "outlook.timezone=\"UTC\"")
            .query(&[
                ("startDateTime", from.with_timezone(&Utc).to_rfc3339()),
                ("endDateTime", to.with_timezone(&Utc).to_rfc3339()),
                ("$orderby", "start/dateTime".to_string()),
                ("$top", "50".to_string()),
                ("$select", "subject,start,end,location,isAllDay".to_string()),
            ]),
    )
    .await?;
    let lines: Vec<String> = found
        .get("value")
        .and_then(Value::as_array)
        .map(|events| events.iter().map(event_line).collect())
        .unwrap_or_default();
    if lines.is_empty() {
        return Ok("There are no events in that period.".into());
    }
    Ok(lines.join("\n"))
}

/// The event to create, in Graph's shape.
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
        // Graph wants whole days as midnight to the midnight after the last day.
        let midnight = |day: DateTime<Local>| json!({ "dateTime": day.format("%Y-%m-%dT00:00:00").to_string(), "timeZone": "UTC" });
        json!({ "isAllDay": true, "start": midnight(start), "end": midnight(end + TimeSpan::days(1)) })
    } else {
        json!({ "start": graph_time(start), "end": graph_time(end) })
    };
    event["subject"] = json!(title);
    if !text(arguments, "description").is_empty() {
        event["body"] = json!({ "contentType": "Text", "content": text(arguments, "description") });
    }
    if !text(arguments, "location").is_empty() {
        event["location"] = json!({ "displayName": text(arguments, "location") });
    }
    let invited = addresses(arguments, "attendees");
    if !invited.is_empty() {
        event["attendees"] = invited
            .iter()
            .map(|address| json!({ "emailAddress": { "address": address }, "type": "required" }))
            .collect();
    }
    Ok(event)
}

async fn outlook_add_event(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let event = new_event(arguments)?;
    let created = read_json(
        http.post(format!("{GRAPH}/events"))
            .bearer_auth(token)
            .header("Prefer", "outlook.timezone=\"UTC\"")
            .json(&event),
    )
    .await?;
    Ok(format!("Added to the Outlook calendar:\n{}", event_line(&created)))
}

async fn onedrive_search(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let words = text(arguments, "query");
    if words.is_empty() {
        return Err("Say what to look for.".into());
    }
    let limit = arguments.get("max_results").and_then(Value::as_u64).unwrap_or(10).clamp(1, 25);
    // The words sit inside the address, in single quotes.
    let mut url = Url::parse(&format!("{GRAPH}/drive/root")).map_err(|error| error.to_string())?;
    url.path_segments_mut()
        .map_err(|_| "Could not build the search address.")?
        .push(&format!("search(q='{}')", words.replace('\'', "''")));
    let found = read_json(http.get(url).bearer_auth(token).query(&[
        ("$top", limit.to_string()),
        ("$select", "id,name,webUrl,lastModifiedDateTime,folder".to_string()),
    ]))
    .await?;
    let lines: Vec<String> = found
        .get("value")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .map(|file| {
                    let field = |key: &str| file.get(key).and_then(Value::as_str).unwrap_or_default();
                    format!(
                        "- id {}\n  Name: {}{}\n  Changed: {}\n  Link: {}",
                        field("id"),
                        field("name"),
                        if file.get("folder").is_some() { " (folder)" } else { "" },
                        field("lastModifiedDateTime"),
                        field("webUrl")
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if lines.is_empty() {
        return Ok("No files matched.".into());
    }
    Ok(lines.join("\n"))
}

/// Whether a file with this name holds plain text.
fn is_text_file(name: &str) -> bool {
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    ["txt", "md", "csv", "tsv", "json", "xml", "yaml", "yml", "html", "htm", "log", "ini", "py", "js", "ts", "rs", "css", "sql", "sh"]
        .contains(&extension.as_str())
}

async fn onedrive_read(http: &Client, token: &str, arguments: &Value) -> Result<String, String> {
    let id = text(arguments, "id");
    if !valid_id(id) {
        return Err("Give the file's id from onedrive_search.".into());
    }
    let file = read_json(http.get(format!("{GRAPH}/drive/items/{id}")).bearer_auth(token).query(&[("$select", "name,size,webUrl")])).await?;
    let field = |key: &str| file.get(key).and_then(Value::as_str).unwrap_or_default();
    let name = field("name");
    if !is_text_file(name) {
        return Ok(format!("\"{name}\" is not a plain text file and cannot be read here. Its link: {}", field("webUrl")));
    }
    if file.get("size").and_then(Value::as_u64).unwrap_or(0) > 2_000_000 {
        return Ok(format!("\"{name}\" is too large to read here. Its link: {}", field("webUrl")));
    }
    let response = http
        .get(format!("{GRAPH}/drive/items/{id}/content"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("Could not reach Microsoft: {error}"))?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        return Err(microsoft_error(status, &response.json::<Value>().await.unwrap_or(Value::Null)));
    }
    let content = response.text().await.map_err(|error| format!("Could not read the file: {error}"))?;
    Ok(format!("Name: {name}\n\n{}", shorten(content.trim_start_matches('\u{feff}').trim(), MAX_TEXT_CHARS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_page_asks_for_a_lasting_sign_in() {
        let url = Url::parse(&sign_in_url("1a2b3c4d-0000-0000-0000-123456789abc", "http://localhost:5000", "state-1", "challenge-1")).unwrap();
        assert!(url.as_str().starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"));
        let value = |key: &str| url.query_pairs().find(|(name, _)| name == key).map(|(_, value)| value.into_owned()).unwrap();
        assert_eq!(value("redirect_uri"), "http://localhost:5000");
        assert!(value("scope").contains("offline_access") && value("scope").contains("Mail.Send"));
        assert_eq!(value("code_challenge_method"), "S256");
    }

    #[test]
    fn checks_the_shape_of_ids() {
        assert!(looks_like_client_id("1a2b3c4d-0000-0000-0000-123456789abc"));
        assert!(!looks_like_client_id("my-app") && !looks_like_client_id("1a2b3c4d000000000000000123456789abcdefgh"));
        assert!(valid_id("AAMkAGI2T_-=") && valid_id("01ABC!123") && !valid_id("a/b") && !valid_id(""));
    }

    #[test]
    fn describes_people_and_microsoft_errors() {
        assert_eq!(person(&json!({ "emailAddress": { "name": "Nimal Perera", "address": "nimal@example.com" } })), "Nimal Perera <nimal@example.com>");
        assert_eq!(person(&json!({ "emailAddress": { "address": "nimal@example.com" } })), "nimal@example.com");
        assert_eq!(microsoft_error(401, &Value::Null), RECONNECT);
        let refused = json!({ "error": "invalid_grant", "error_description": "AADSTS70008: The code has expired.\r\nTrace ID: 1" });
        assert_eq!(microsoft_error(400, &refused), "Microsoft answered with an error (400): AADSTS70008: The code has expired.");
    }

    #[test]
    fn builds_timed_and_all_day_events() {
        let timed = new_event(&json!({ "title": "Staff meeting", "start": "2026-11-20T14:30", "location": "Library", "attendees": ["a@example.com"] })).unwrap();
        assert_eq!(timed["start"]["timeZone"], "UTC");
        let (start, end) = (from_graph_time(timed["start"]["dateTime"].as_str().unwrap()).unwrap(), from_graph_time(timed["end"]["dateTime"].as_str().unwrap()).unwrap());
        assert_eq!(start.format("%Y-%m-%d %H:%M").to_string(), "2026-11-20 14:30");
        assert_eq!((end - start).num_minutes(), 60);
        assert_eq!(timed["attendees"][0]["emailAddress"]["address"], "a@example.com");
        assert_eq!(timed["location"]["displayName"], "Library");
        let all_day = new_event(&json!({ "title": "Sports meet", "start": "2026-11-20" })).unwrap();
        assert_eq!(all_day["isAllDay"], true);
        assert_eq!((all_day["start"]["dateTime"].as_str(), all_day["end"]["dateTime"].as_str()), (Some("2026-11-20T00:00:00"), Some("2026-11-21T00:00:00")));
        assert!(new_event(&json!({ "title": "", "start": "2026-11-20" })).is_err());
    }

    #[test]
    fn lists_events_and_whole_days() {
        let timed = json!({ "subject": "Staff meeting", "location": { "displayName": "Library" }, "start": { "dateTime": "2026-11-20T09:00:00.0000000" }, "end": { "dateTime": "2026-11-20T10:00:00.0000000" } });
        let line = event_line(&timed);
        assert!(line.ends_with(": Staff meeting at Library") && line.contains(" to "));
        let all_day = json!({ "isAllDay": true, "start": { "dateTime": "2026-11-20T00:00:00.0000000" }, "end": { "dateTime": "2026-11-21T00:00:00.0000000" } });
        assert_eq!(event_line(&all_day), "- 2026-11-20 (all day): (no title)");
    }

    #[test]
    fn describes_what_needs_approval_and_what_was_done() {
        let email = json!({ "to": "principal@example.com", "subject": "Leave", "body": "I will be away on Friday." });
        let (summary, detail) = approval("outlook_send", &email);
        assert_eq!(summary, "Send an Outlook email to principal@example.com");
        assert_eq!(detail, "To: principal@example.com\nSubject: Leave\n\nI will be away on Friday.");
        let reply = json!({ "reply_to_id": "AAMk", "body": "Thank you." });
        assert_eq!(approval("outlook_send", &reply).0, "Send a reply from Outlook");
        assert_eq!(done_line("outlook_send", &reply), "Sent a reply from Outlook");
        let asking: Vec<&str> = TOOLS.iter().filter(|tool| tool.asks).map(|tool| tool.name).collect();
        assert_eq!(asking, ["outlook_send", "outlook_add_event"]);
        assert!(is_text_file("Notes.MD") && !is_text_file("Report.docx"));
    }
}
