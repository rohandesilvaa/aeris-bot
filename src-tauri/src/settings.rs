//! The few settings the backend needs when nobody is at the keyboard (a
//! routine running on schedule). The interface keeps them up to date.

use crate::database::DatabaseState;
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub claude_binary_path: String,
    /// The default model: a Claude Code model or a provider's.
    pub claude_model: String,
    /// Aeris's instructions.
    pub persona_prompt: String,
    pub workspace_dir: String,
    /// What teammates call the user. Empty means the Mac account's first name.
    pub user_name: String,
}

const KEY: &str = "app";

/// The first name on this Mac's user account, such as "Rohan".
fn account_first_name() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/id").arg("-F").output().ok()?;
    let full_name = String::from_utf8(output.stdout).ok()?;
    full_name.split_whitespace().next().map(str::to_string)
}

/// The name teammates use for the user: the one from Settings, else the Mac
/// account's first name, else "the user".
pub fn user_name(settings: &AppSettings) -> String {
    let chosen: String = settings.user_name.trim().chars().take(40).collect();
    if !chosen.is_empty() {
        return chosen;
    }
    account_first_name().unwrap_or_else(|| "the user".to_string())
}

/// The name used when Settings leaves it empty.
#[tauri::command]
pub fn default_user_name() -> String {
    user_name(&AppSettings::default())
}

/// The saved settings, or the defaults if nothing was saved yet.
pub fn load(state: &DatabaseState) -> AppSettings {
    let Ok(connection) = state.0.lock() else {
        return AppSettings::default();
    };
    connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn sync_settings(settings: AppSettings, state: State<'_, DatabaseState>) -> Result<(), String> {
    let value = serde_json::to_string(&settings).map_err(|error| error.to_string())?;
    let connection = state.0.lock().map_err(|_| "Could not lock the database")?;
    connection
        .execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            [KEY, &value],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_from_settings_wins_and_is_kept_short() {
        let named = AppSettings { user_name: "  Rohan  ".into(), ..AppSettings::default() };
        assert_eq!(user_name(&named), "Rohan");
        let long = AppSettings { user_name: "x".repeat(90), ..AppSettings::default() };
        assert_eq!(user_name(&long).len(), 40);
        assert!(!user_name(&AppSettings::default()).is_empty());
    }
}
