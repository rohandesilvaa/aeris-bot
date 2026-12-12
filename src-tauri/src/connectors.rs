//! Built-in connectors: services that run their own tool server (MCP), set
//! up here so connecting takes a sign-in or one access token instead of a
//! command line. Once connected, a connector behaves like a plugin.

use crate::{
    claude_code,
    database::{now_ms, DatabaseState},
    plugins::PluginSet,
    settings,
    signin::SignIn,
    toolkit::{self, client},
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use tauri::{AppHandle, Manager, State};

/// How a connector is connected.
#[derive(Clone, Copy, PartialEq)]
enum SignInKind {
    /// The user signs in on the service's own page in the browser.
    Browser,
    /// The user pastes an access token they created on the service's site.
    Token,
}

struct Preset {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    /// The service's tool server.
    url: &'static str,
    sign_in: SignInKind,
    /// Anything to know before connecting.
    note: &'static str,
    /// Where an access token is created, for `SignInKind::Token`.
    token_page: &'static str,
}

const CATALOG: [Preset; 4] = [
    Preset {
        id: "github",
        name: "GitHub",
        about: "Repositories, issues, pull requests and code.",
        url: "https://api.githubcopilot.com/mcp/",
        sign_in: SignInKind::Token,
        note: "Create a fine-grained personal access token on GitHub, limited to the repositories and permissions you want teammates to have, and paste it here.",
        token_page: "https://github.com/settings/personal-access-tokens/new",
    },
    Preset {
        id: "canva",
        name: "Canva",
        about: "Find, create and export designs and presentations.",
        url: "https://mcp.canva.com/mcp",
        sign_in: SignInKind::Browser,
        note: "",
        token_page: "",
    },
    Preset {
        id: "vercel",
        name: "Vercel",
        about: "Projects, deployments, logs and Vercel's documentation.",
        url: "https://mcp.vercel.com",
        sign_in: SignInKind::Browser,
        note: "",
        token_page: "",
    },
    Preset {
        id: "spglobal",
        name: "S&P Global",
        about: "Company financials, market data and earnings transcripts.",
        url: "https://kfinance.kensho.com/integrations/mcp",
        sign_in: SignInKind::Browser,
        note: "Needs a paid S&P Global (Kensho) data subscription. Without one the sign-in will not go through.",
        token_page: "",
    },
];

const KEY: &str = "connectors";
/// Renew a sign-in this long before it runs out, so it lasts a whole reply.
const RENEW_BEFORE_MS: i64 = 10 * 60 * 1_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// `ask`, `allow`, or `off`.
    access: String,
    /// The token sent to the service: pasted, or obtained by signing in.
    access_token: String,
    refresh_token: String,
    /// When the access token stops working, in milliseconds. 0 if unknown.
    expires_at: i64,
    client_id: String,
    client_secret: String,
    token_endpoint: String,
    /// The name the service's tool server goes by in the sign-in.
    resource: String,
}

/// One connector as the Plugins dialog shows it. Tokens never leave Rust.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorView {
    pub id: String,
    pub name: String,
    pub about: String,
    pub note: String,
    /// `browser` or `token`.
    pub sign_in: String,
    pub token_page: String,
    pub connected: bool,
    pub access: String,
}

pub fn is_reserved(name: &str) -> bool {
    CATALOG.iter().any(|preset| preset.id == name)
}

fn load(database: &DatabaseState) -> HashMap<String, Saved> {
    let Ok(connection) = database.0.lock() else {
        return HashMap::new();
    };
    connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |row| row.get::<_, String>(0))
        .ok()
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default()
}

fn save(database: &DatabaseState, saved: &HashMap<String, Saved>) -> Result<(), String> {
    let value = serde_json::to_string(saved).map_err(|error| error.to_string())?;
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    connection
        .execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            [KEY, &value],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn preset(id: &str) -> Result<&'static Preset, String> {
    CATALOG
        .iter()
        .find(|preset| preset.id == id)
        .ok_or_else(|| "There is no connector with that name.".to_string())
}

fn views(saved: &HashMap<String, Saved>) -> Vec<ConnectorView> {
    CATALOG
        .iter()
        .map(|preset| {
            let state = saved.get(preset.id);
            ConnectorView {
                id: preset.id.into(),
                name: preset.name.into(),
                about: preset.about.into(),
                note: preset.note.into(),
                sign_in: if preset.sign_in == SignInKind::Token { "token" } else { "browser" }.into(),
                token_page: preset.token_page.into(),
                connected: state.is_some_and(|state| !state.access_token.is_empty()),
                access: state
                    .map(|state| state.access.clone())
                    .filter(|access| !access.is_empty())
                    .unwrap_or_else(|| "ask".into()),
            }
        })
        .collect()
}

#[tauri::command]
pub fn list_connectors(database: State<'_, DatabaseState>) -> Vec<ConnectorView> {
    views(&load(&database))
}

/// Opens the page where a connector's access token is created.
#[tauri::command]
pub fn open_connector_token_page(connector_id: String) -> Result<(), String> {
    let preset = preset(&connector_id)?;
    if preset.token_page.is_empty() {
        return Err("This connector signs in in the browser.".into());
    }
    crate::signin::open_in_browser(preset.token_page)
}

/// The value of `key="value"` in a `WWW-Authenticate` header.
fn header_value(header: &str, key: &str) -> Option<String> {
    let start = header.find(&format!("{key}=\""))? + key.len() + 2;
    let length = header[start..].find('"')?;
    Some(header[start..start + length].to_string())
}

/// Where a service's own description of itself may be published, most
/// specific first: `prefix` is put before the address's path.
fn well_known(address: &Url, prefix: &str) -> Vec<String> {
    let origin = address.origin().ascii_serialization();
    let path = address.path().trim_end_matches('/');
    let mut places = vec![format!("{origin}/.well-known/{prefix}{path}")];
    if !path.is_empty() {
        places.push(format!("{origin}/.well-known/{prefix}"));
    }
    places
}

async fn first_json(http: &Client, places: &[String]) -> Option<Value> {
    for place in places {
        if let Ok(found) = toolkit::send(http.get(place)).await {
            if found.is_object() {
                return Some(found);
            }
        }
    }
    None
}

/// What is needed to sign in to a tool server, read from what it publishes.
#[derive(Debug, PartialEq)]
struct SignInPlan {
    authorize: String,
    token: String,
    register: String,
    resource: String,
    scope: String,
}

/// Combines the tool server's and the sign-in server's descriptions.
fn plan_from(server: &Value, sign_in: &Value, asked_scope: Option<String>, url: &str) -> Result<SignInPlan, String> {
    let field = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let list = |value: &Value, key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let (authorize, token, register) = (
        field(sign_in, "authorization_endpoint"),
        field(sign_in, "token_endpoint"),
        field(sign_in, "registration_endpoint"),
    );
    if authorize.is_empty() || token.is_empty() {
        return Err("The service did not say how to sign in.".into());
    }
    if register.is_empty() {
        return Err("The service does not let a new app sign in on its own.".into());
    }
    // The server says which permissions it wants; staying signed in is
    // asked for whenever the sign-in server offers it.
    let mut scopes: Vec<String> = match asked_scope {
        Some(asked) => asked.split_whitespace().map(str::to_string).collect(),
        None => list(server, "scopes_supported"),
    };
    if list(sign_in, "scopes_supported").iter().any(|scope| scope == "offline_access") && !scopes.iter().any(|scope| scope == "offline_access") {
        scopes.push("offline_access".into());
    }
    let resource = match field(server, "resource") {
        named if !named.is_empty() => named,
        _ => url.to_string(),
    };
    Ok(SignInPlan { authorize, token, register, resource, scope: scopes.join(" ") })
}

/// Asks a tool server how to sign in to it.
async fn discover(http: &Client, url: &str) -> Result<SignInPlan, String> {
    let address = Url::parse(url).map_err(|error| error.to_string())?;
    // Knocking without a sign-in makes the server say where its details are.
    let knock = http
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Aeris Bot", "version": env!("CARGO_PKG_VERSION") }
        }}))
        .send()
        .await
        .map_err(|error| format!("Could not reach the service: {error}"))?;
    let challenge = knock
        .headers()
        .get("www-authenticate")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let mut places: Vec<String> = header_value(&challenge, "resource_metadata").into_iter().collect();
    places.extend(well_known(&address, "oauth-protected-resource"));
    let server = first_json(http, &places).await.unwrap_or(Value::Null);
    let issuer = server
        .pointer("/authorization_servers/0")
        .and_then(Value::as_str)
        .and_then(|issuer| Url::parse(issuer).ok())
        .unwrap_or_else(|| address.clone());
    let mut places = well_known(&issuer, "oauth-authorization-server");
    places.extend(well_known(&issuer, "openid-configuration"));
    places.push(format!("{}/.well-known/openid-configuration", issuer.as_str().trim_end_matches('/')));
    let sign_in = first_json(http, &places)
        .await
        .ok_or("The service did not say how to sign in.")?;
    plan_from(&server, &sign_in, header_value(&challenge, "scope"), url)
}

/// What a failed sign-in step said, in a sentence.
fn refused(step: &str, status: u16, body: &Value) -> String {
    let detail = body
        .get("error_description")
        .or_else(|| body.get("error"))
        .or_else(|| body.pointer("/error/message"))
        .and_then(Value::as_str)
        .or_else(|| body.as_str())
        .unwrap_or("no details given");
    match status {
        0 => format!("Could not reach the service: {detail}"),
        _ => format!("{step} was refused ({status}): {detail}"),
    }
}

fn apply_tokens(state: &mut Saved, answer: &Value) {
    let field = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    state.access_token = field("access_token");
    // Some services keep the same refresh token and do not repeat it.
    if !field("refresh_token").is_empty() {
        state.refresh_token = field("refresh_token");
    }
    state.expires_at = answer
        .get("expires_in")
        .and_then(Value::as_i64)
        .map(|seconds| now_ms() + seconds * 1_000)
        .unwrap_or(0);
}

/// Signs in on the service's page in the browser.
async fn browser_sign_in(preset: &Preset) -> Result<Saved, String> {
    let http = client()?;
    let plan = discover(&http, preset.url).await?;
    let sign_in = SignIn::begin("127.0.0.1", "/callback").await?;
    let registered = toolkit::send(http.post(&plan.register).json(&json!({
        "client_name": "Aeris Bot",
        "redirect_uris": [sign_in.redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    })))
    .await
    .map_err(|(status, body)| refused("Introducing Aeris Bot to the service", status, &body))?;
    let field = |key: &str| registered.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let (client_id, client_secret) = (field("client_id"), field("client_secret"));
    if client_id.is_empty() {
        return Err("The service did not accept Aeris Bot as an app.".into());
    }

    let mut query = vec![
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", sign_in.redirect.as_str()),
        ("state", sign_in.state.as_str()),
        ("code_challenge", sign_in.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("resource", plan.resource.as_str()),
    ];
    if !plan.scope.is_empty() {
        query.push(("scope", plan.scope.as_str()));
    }
    let page = Url::parse_with_params(&plan.authorize, query).map_err(|error| error.to_string())?;
    let (redirect, verifier) = (sign_in.redirect.clone(), sign_in.verifier.clone());
    let code = sign_in.finish(page.as_str(), preset.name).await?;

    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier.as_str()),
        ("resource", plan.resource.as_str()),
    ];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret.as_str()));
    }
    let answer = toolkit::send(http.post(&plan.token).form(&form))
        .await
        .map_err(|(status, body)| refused("The sign-in", status, &body))?;
    let mut state = Saved {
        client_id: client_id.clone(),
        client_secret: client_secret.clone(),
        token_endpoint: plan.token.clone(),
        resource: plan.resource.clone(),
        ..Saved::default()
    };
    apply_tokens(&mut state, &answer);
    if state.access_token.is_empty() {
        return Err(format!("{} did not complete the sign-in. Try again.", preset.name));
    }
    Ok(state)
}

/// Connects a connector: with the pasted token, or by signing in.
#[tauri::command]
pub async fn connect_connector(
    connector_id: String,
    token: Option<String>,
    database: State<'_, DatabaseState>,
) -> Result<Vec<ConnectorView>, String> {
    let preset = preset(&connector_id)?;
    let mut state = match preset.sign_in {
        SignInKind::Token => {
            let token = token.unwrap_or_default().trim().to_string();
            if token.len() < 20 || token.contains(char::is_whitespace) {
                return Err("Paste the whole access token.".into());
            }
            Saved { access_token: token, ..Saved::default() }
        }
        SignInKind::Browser => browser_sign_in(preset).await?,
    };
    let mut saved = load(&database);
    // Keep the access rule chosen before, if any.
    state.access = saved
        .get(preset.id)
        .map(|earlier| earlier.access.clone())
        .filter(|access| !access.is_empty())
        .unwrap_or_else(|| "ask".into());
    saved.insert(preset.id.to_string(), state);
    save(&database, &saved)?;
    Ok(views(&saved))
}

#[tauri::command]
pub fn disconnect_connector(connector_id: String, database: State<'_, DatabaseState>) -> Result<Vec<ConnectorView>, String> {
    let mut saved = load(&database);
    saved.remove(&connector_id);
    save(&database, &saved)?;
    Ok(views(&saved))
}

#[tauri::command]
pub fn set_connector_access(
    connector_id: String,
    access: String,
    database: State<'_, DatabaseState>,
) -> Result<Vec<ConnectorView>, String> {
    if !["off", "ask", "allow"].contains(&access.as_str()) {
        return Err("Choose ask, allow, or off.".into());
    }
    let mut saved = load(&database);
    let state = saved.get_mut(&connector_id).ok_or("Connect it first.")?;
    state.access = access;
    save(&database, &saved)?;
    Ok(views(&saved))
}

/// Renews a browser sign-in that is about to run out. `Ok(false)` when
/// nothing needed doing.
async fn renew(state: &mut Saved) -> Result<bool, String> {
    if state.expires_at == 0 || state.expires_at > now_ms() + RENEW_BEFORE_MS {
        return Ok(false);
    }
    if state.refresh_token.is_empty() || state.token_endpoint.is_empty() {
        return Err("The sign-in has run out. Connect again in Plugins.".into());
    }
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", state.refresh_token.as_str()),
        ("client_id", state.client_id.as_str()),
        ("resource", state.resource.as_str()),
    ];
    if !state.client_secret.is_empty() {
        form.push(("client_secret", state.client_secret.as_str()));
    }
    let answer = toolkit::send(client()?.post(&state.token_endpoint).form(&form))
        .await
        .map_err(|(status, body)| refused("Renewing the sign-in", status, &body))?;
    apply_tokens(state, &answer);
    if state.access_token.is_empty() {
        return Err("The sign-in has run out. Connect again in Plugins.".into());
    }
    Ok(true)
}

fn server_definition(preset: &Preset, state: &Saved) -> Value {
    json!({ "type": "http", "url": preset.url, "headers": { "Authorization": format!("Bearer {}", state.access_token) } })
}

/// A connected connector with a sign-in that will last the next reply.
async fn ready(database: &DatabaseState, preset: &Preset) -> Result<Saved, String> {
    let mut state = load(database)
        .remove(preset.id)
        .filter(|state| !state.access_token.is_empty())
        .ok_or_else(|| format!("{} is not connected.", preset.name))?;
    if renew(&mut state).await? {
        // Read again before saving: another connector may have changed.
        let mut saved = load(database);
        saved.insert(preset.id.to_string(), state.clone());
        save(database, &saved)?;
    }
    Ok(state)
}

/// Adds every connected connector that is switched on to the plugins of a
/// reply. One whose sign-in cannot be renewed is left out.
pub async fn add_to(set: &mut PluginSet, database: &DatabaseState) {
    for preset in &CATALOG {
        let Ok(state) = ready(database, preset).await else {
            continue;
        };
        if state.access == "off" {
            continue;
        }
        let prefix = format!("mcp__{}__", preset.id);
        if state.access == "allow" {
            set.allow.push(prefix.trim_end_matches('_').to_string());
        } else {
            set.ask.push(prefix);
        }
        set.servers.insert(preset.id.to_string(), server_definition(preset, &state));
        if !set.names.iter().any(|name| name == preset.id) {
            set.names.push(preset.id.to_string());
        }
    }
}

/// Starts Claude Code with only this connector to see whether it connects
/// and which tools it offers. No message is sent to the model.
#[tauri::command]
pub async fn test_connector(connector_id: String, app: AppHandle) -> Result<crate::plugins::PluginCheck, String> {
    let preset = preset(&connector_id)?;
    let database = app.state::<DatabaseState>();
    let state = ready(&database, preset).await?;
    let neutral_dir = app
        .path()
        .app_data_dir()
        .map(|path| path.join("claude-workspace"))
        .map_err(|error| error.to_string())?;
    let binary = settings::load(&database).claude_binary_path;
    let (status, tools) = claude_code::probe_server(&binary, &neutral_dir, preset.id, server_definition(preset, &state)).await?;
    Ok(crate::plugins::PluginCheck { status, tools })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values_from_the_sign_in_challenge() {
        let header = r#"Bearer scope="kensho:app:kfinance", resource_metadata="https://kfinance.kensho.com/.well-known/oauth-protected-resource/integrations/mcp""#;
        assert_eq!(header_value(header, "scope").as_deref(), Some("kensho:app:kfinance"));
        assert_eq!(header_value(header, "resource_metadata").as_deref(), Some("https://kfinance.kensho.com/.well-known/oauth-protected-resource/integrations/mcp"));
        assert_eq!(header_value("Bearer", "scope"), None);
    }

    #[test]
    fn looks_for_a_services_details_with_and_without_its_path() {
        let nested = Url::parse("https://kfinance.kensho.com/integrations").unwrap();
        assert_eq!(
            well_known(&nested, "oauth-authorization-server"),
            ["https://kfinance.kensho.com/.well-known/oauth-authorization-server/integrations", "https://kfinance.kensho.com/.well-known/oauth-authorization-server"]
        );
        let root = Url::parse("https://mcp.vercel.com").unwrap();
        assert_eq!(well_known(&root, "oauth-protected-resource"), ["https://mcp.vercel.com/.well-known/oauth-protected-resource"]);
    }

    #[test]
    fn plans_a_sign_in_from_what_the_service_publishes() {
        let server = json!({ "resource": "https://mcp.vercel.com/", "authorization_servers": ["https://vercel.com"], "scopes_supported": ["openid"] });
        let sign_in = json!({
            "authorization_endpoint": "https://vercel.com/oauth/authorize", "token_endpoint": "https://vercel.com/api/login/oauth/token",
            "registration_endpoint": "https://vercel.com/api/login/oauth/register", "scopes_supported": ["openid", "email", "offline_access", "profile"]
        });
        let plan = plan_from(&server, &sign_in, None, "https://mcp.vercel.com").unwrap();
        assert_eq!(plan.scope, "openid offline_access");
        assert_eq!(plan.resource, "https://mcp.vercel.com/");
        // What the server asks for in its challenge wins over its list.
        let asked = plan_from(&server, &sign_in, Some("deployments".into()), "https://mcp.vercel.com").unwrap();
        assert_eq!(asked.scope, "deployments offline_access");
        let closed = json!({ "authorization_endpoint": "https://github.com/login/oauth/authorize", "token_endpoint": "https://github.com/login/oauth/access_token" });
        assert!(plan_from(&Value::Null, &closed, None, "https://x.test/mcp").unwrap_err().contains("does not let a new app sign in"));
        assert!(plan_from(&Value::Null, &json!({}), None, "https://x.test/mcp").is_err());
    }

    #[test]
    fn keeps_the_refresh_token_when_a_renewal_does_not_repeat_it() {
        let mut state = Saved { refresh_token: "r1".into(), ..Saved::default() };
        apply_tokens(&mut state, &json!({ "access_token": "a2", "expires_in": 3600 }));
        assert_eq!((state.access_token.as_str(), state.refresh_token.as_str()), ("a2", "r1"));
        assert!(state.expires_at > now_ms());
        apply_tokens(&mut state, &json!({ "access_token": "a3", "refresh_token": "r2" }));
        assert_eq!((state.refresh_token.as_str(), state.expires_at), ("r2", 0));
    }

    #[test]
    fn a_sign_in_is_renewed_only_when_it_is_about_to_run_out() {
        let renewing = |mut state: Saved| tauri::async_runtime::block_on(renew(&mut state));
        assert_eq!(renewing(Saved { access_token: "pasted".into(), ..Saved::default() }), Ok(false));
        assert_eq!(renewing(Saved { expires_at: now_ms() + 3_600_000, ..Saved::default() }), Ok(false));
        assert!(renewing(Saved { expires_at: now_ms() + 1_000, ..Saved::default() }).is_err());
    }

    #[test]
    fn lists_every_connector_with_its_state() {
        let mut saved = HashMap::new();
        saved.insert("github".to_string(), Saved { access_token: "t".repeat(40), access: "allow".into(), ..Saved::default() });
        let listed = views(&saved);
        let ids: Vec<&str> = listed.iter().map(|view| view.id.as_str()).collect();
        assert_eq!(ids, ["github", "canva", "vercel", "spglobal"]);
        assert!(listed[0].connected && listed[0].access == "allow" && listed[0].sign_in == "token");
        assert!(!listed[1].connected && listed[1].access == "ask" && listed[1].sign_in == "browser");
        assert!(is_reserved("canva") && !is_reserved("notes"));
        let definition = server_definition(&CATALOG[0], &saved["github"]);
        assert_eq!(definition["url"], "https://api.githubcopilot.com/mcp/");
        assert!(definition["headers"]["Authorization"].as_str().unwrap().starts_with("Bearer tttt"));
    }
}
