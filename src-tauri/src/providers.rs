//! Model providers the user added next to Claude Code, and which model each
//! teammate thinks with. Keys are kept in the Keychain and never go back to
//! the interface.

use crate::{
    agents::{Backend, Engine},
    database::{now_ms, DatabaseState},
    llm::{self, Endpoint, Kind},
    models::Bot,
    secrets, web,
};
use reqwest::Url;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// `anthropic`, `openai` or `compatible`.
    pub kind: String,
    pub base_url: String,
    /// The models offered in the app's lists.
    pub models: Vec<String>,
    pub has_key: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    /// Left empty, the saved key stays.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub models: Vec<String>,
}

/// A model as it is stored: `p:<provider>:<model>` for a provider's, anything
/// else for a model name Claude Code knows, where empty is its default.
#[derive(Debug, PartialEq)]
enum Choice<'a> {
    ClaudeCode(&'a str),
    Provider { id: &'a str, model: &'a str },
}

/// Stored for a teammate that uses Claude Code's default whatever the app's
/// own default is.
const CLAUDE_DEFAULT: &str = "claude:";

fn read_choice(stored: &str) -> Choice<'_> {
    let stored = stored.trim();
    match stored.strip_prefix("p:").and_then(|rest| rest.split_once(':')) {
        Some((id, model)) => Choice::Provider { id, model },
        None => Choice::ClaudeCode(stored.strip_prefix(CLAUDE_DEFAULT).unwrap_or(stored)),
    }
}

fn secret_name(id: &str) -> String {
    format!("provider:{id}")
}

fn row_to_provider(row: &rusqlite::Row<'_>) -> rusqlite::Result<Provider> {
    Ok(Provider {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        base_url: row.get(3)?,
        models: row.get::<_, String>(4)?.lines().map(str::to_string).collect(),
        has_key: row.get(5)?,
    })
}

const COLUMNS: &str = "id, name, kind, base_url, models, has_key";

fn find(database: &DatabaseState, id: &str) -> Result<Option<Provider>, String> {
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    connection
        .query_row(&format!("SELECT {COLUMNS} FROM providers WHERE id = ?1"), [id], row_to_provider)
        .optional()
        .map_err(|error| error.to_string())
}

fn endpoint(provider: &Provider, key: String, model: &str) -> Result<Endpoint, String> {
    Ok(Endpoint {
        kind: Kind::parse(&provider.kind).ok_or("That kind of provider is not known.")?,
        provider: provider.name.clone(),
        base_url: provider.base_url.clone(),
        key,
        model: model.to_string(),
    })
}

/// What a stored model stands for, ready to use.
pub fn backend(database: &DatabaseState, binary_path: &str, stored: &str, neutral_dir: &Path) -> Result<Backend, String> {
    let engine = match read_choice(stored) {
        Choice::ClaudeCode(model) => Engine::ClaudeCode { binary_path: binary_path.to_string(), model: model.to_string() },
        Choice::Provider { id, model } => {
            let provider = find(database, id)?
                .ok_or("The model this teammate uses was removed. Choose another one in Settings or in the teammate's profile.")?;
            let key = if provider.has_key {
                secrets::load(&secret_name(id))?
                    .ok_or_else(|| format!("The key for {} is not on this Mac. Enter it again in Settings, under Models.", provider.name))?
            } else {
                String::new()
            };
            Engine::Api(endpoint(&provider, key, model)?)
        }
    };
    Ok(Backend { engine, neutral_dir: neutral_dir.to_path_buf() })
}

/// The model a teammate thinks with: its own, or else the app's default.
pub fn model_of<'a>(bot: &'a Bot, default: &'a str) -> &'a str {
    if bot.model.trim().is_empty() {
        default
    } else {
        &bot.model
    }
}

#[tauri::command]
pub fn list_providers(state: State<'_, DatabaseState>) -> Result<Vec<Provider>, String> {
    all(&state)
}

fn all(database: &DatabaseState) -> Result<Vec<Provider>, String> {
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    let mut statement = connection
        .prepare(&format!("SELECT {COLUMNS} FROM providers ORDER BY created_at"))
        .map_err(|error| error.to_string())?;
    let rows = statement.query_map([], row_to_provider).map_err(|error| error.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|error| error.to_string())
}

/// Checks what was typed and settles which key to use: the new one, or the
/// saved one as long as it still goes to the same place.
fn prepare(database: &DatabaseState, input: &ProviderInput) -> Result<(Provider, String), String> {
    let name: String = input.name.trim().chars().take(40).collect();
    if name.is_empty() {
        return Err("Give the provider a name.".into());
    }
    if Kind::parse(&input.kind).is_none() {
        return Err("Choose what kind of provider this is.".into());
    }
    let url = web::server_url(&input.base_url)?;
    let base_url = input.base_url.trim().trim_end_matches('/').to_string();
    let saved = match &input.id {
        Some(id) => find(database, id)?,
        None => None,
    };
    let mut key = input.key.trim().to_string();
    if key.is_empty() {
        if let Some(saved) = saved.as_ref().filter(|saved| saved.has_key) {
            let same_place = Url::parse(&saved.base_url).is_ok_and(|known| known.origin() == url.origin());
            if !same_place {
                return Err("The address changed, so enter the key again.".into());
            }
            key = secrets::load(&secret_name(&saved.id))?.unwrap_or_default();
        }
    }
    let mut models: Vec<String> = Vec::new();
    for model in input.models.iter().map(|model| model.trim()).filter(|model| !model.is_empty() && model.len() <= 200) {
        if !models.iter().any(|known| known == model) && !model.contains('\n') {
            models.push(model.to_string());
        }
    }
    let provider = Provider {
        id: saved.map(|saved| saved.id).unwrap_or_else(|| Uuid::new_v4().to_string()),
        name,
        kind: input.kind.clone(),
        base_url,
        models,
        has_key: !key.is_empty(),
    };
    Ok((provider, key))
}

/// Asks the provider which models this key can use. Nothing is saved.
#[tauri::command]
pub async fn find_models(input: ProviderInput, state: State<'_, DatabaseState>) -> Result<Vec<String>, String> {
    let (provider, key) = prepare(&state, &input)?;
    llm::list_models(&endpoint(&provider, key, "")?).await
}

#[tauri::command]
pub fn save_provider(input: ProviderInput, state: State<'_, DatabaseState>) -> Result<Provider, String> {
    save(&state, &input)
}

fn save(database: &DatabaseState, input: &ProviderInput) -> Result<Provider, String> {
    let (provider, key) = prepare(database, input)?;
    if provider.models.is_empty() {
        return Err("Choose at least one model.".into());
    }
    if !input.key.trim().is_empty() {
        secrets::save(&secret_name(&provider.id), &key)?;
    }
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    connection
        .execute(
            "INSERT INTO providers (id, name, kind, base_url, models, has_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET name = ?2, kind = ?3, base_url = ?4, models = ?5, has_key = ?6",
            params![
                provider.id,
                provider.name,
                provider.kind,
                provider.base_url,
                provider.models.join("\n"),
                provider.has_key,
                now_ms()
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(provider)
}

/// Removes a provider and its key. Teammates that used it go back to the
/// app's default model.
#[tauri::command]
pub fn delete_provider(provider_id: String, state: State<'_, DatabaseState>) -> Result<(), String> {
    delete(&state, &provider_id)
}

fn delete(database: &DatabaseState, id: &str) -> Result<(), String> {
    secrets::delete(&secret_name(id))?;
    let connection = database.0.lock().map_err(|_| "Could not lock the database")?;
    let prefix = format!("p:{id}:");
    connection
        .execute("UPDATE bots SET model = '' WHERE substr(model, 1, ?1) = ?2", params![prefix.len() as i64, prefix])
        .and_then(|_| connection.execute("DELETE FROM providers WHERE id = ?1", [id]))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::initialize;
    use rusqlite::Connection;
    use std::sync::Mutex;

    fn database() -> DatabaseState {
        let connection = Connection::open_in_memory().unwrap();
        initialize(&connection).unwrap();
        DatabaseState(Mutex::new(connection))
    }

    fn input(id: Option<String>, url: &str, key: &str) -> ProviderInput {
        ProviderInput {
            id,
            name: "Router".into(),
            kind: "compatible".into(),
            base_url: url.into(),
            key: key.into(),
            models: vec!["a/b:free".into(), " a/b:free ".into(), String::new()],
        }
    }

    #[test]
    fn reads_every_way_a_model_is_stored() {
        assert_eq!(read_choice(""), Choice::ClaudeCode(""));
        assert_eq!(read_choice("opus"), Choice::ClaudeCode("opus"));
        assert_eq!(read_choice("claude:"), Choice::ClaudeCode(""));
        assert_eq!(read_choice("claude:haiku"), Choice::ClaudeCode("haiku"));
        assert_eq!(read_choice("p:1:vendor/model:free"), Choice::Provider { id: "1", model: "vendor/model:free" });
    }

    #[test]
    fn the_key_stays_out_of_the_database_and_goes_with_the_provider() {
        let database = database();
        let saved = save(&database, &input(None, "https://router.example/v1/", "sk-1")).unwrap();
        assert_eq!((saved.base_url.as_str(), saved.models.len(), saved.has_key), ("https://router.example/v1", 1, true));
        let stored = format!("p:{}:a/b:free", saved.id);
        let chosen = backend(&database, "", &stored, Path::new("/tmp")).unwrap();
        let Engine::Api(endpoint) = chosen.engine else { panic!("expected a provider") };
        assert_eq!((endpoint.key.as_str(), endpoint.model.as_str()), ("sk-1", "a/b:free"));

        database.0.lock().unwrap().execute("UPDATE bots SET model = ?1", [&stored]).unwrap();
        delete(&database, &saved.id).unwrap();
        assert!(secrets::load(&secret_name(&saved.id)).unwrap().is_none());
        assert!(backend(&database, "", &stored, Path::new("/tmp")).is_err());
        let left: String = database.0.lock().unwrap().query_row("SELECT model FROM bots", [], |row| row.get(0)).unwrap();
        assert_eq!(left, "");
    }

    #[test]
    fn a_saved_key_never_follows_a_changed_address() {
        let database = database();
        let saved = save(&database, &input(None, "https://router.example/v1", "sk-1")).unwrap();
        let id = Some(saved.id.clone());
        assert!(save(&database, &input(id.clone(), "https://router.example/v2", "")).unwrap().has_key);
        assert!(save(&database, &input(id.clone(), "https://other.example/v1", "")).unwrap_err().contains("key again"));
        assert!(save(&database, &input(id, "http://router.example/v1", "sk-2")).is_err());
        delete(&database, &saved.id).unwrap();
    }
}
