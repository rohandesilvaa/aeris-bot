mod agents;
mod claude_code;
mod connectors;
mod core_link;
mod database;
mod files;
mod google;
mod inference;
mod llm;
mod mcp;
mod memory;
mod microsoft;
mod models;
mod plugins;
mod providers;
mod routines;
mod secrets;
mod settings;
mod signin;
mod skills;
mod speech;
mod toolkit;
mod voice;
mod web;

use database::{initialize, DatabaseState};
use inference::GenerationState;
use rusqlite::Connection;
use std::{fs, sync::Mutex};
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(voice::VoiceServerState::default())
        .manage(speech::SpeechState::default())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            fs::create_dir_all(&data_dir)?;
            let connection = Connection::open(data_dir.join("aeris.sqlite3"))?;
            initialize(&connection)?;
            app.manage(DatabaseState(Mutex::new(connection)));
            app.manage(GenerationState::default());
            app.manage(inference::ApprovalState::default());
            app.manage(routines::RunningRoutines::default());
            app.manage(core_link::CoreState::default());
            routines::start_scheduler(app.handle().clone());
            core_link::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            claude_code::check_claude_code,
            inference::default_persona,
            inference::stream_chat,
            inference::cancel_generation,
            inference::answer_approval,
            inference::workspace_path,
            inference::open_workspace,
            database::list_chats,
            database::create_chat,
            database::create_group,
            database::get_chat_messages,
            database::rename_chat,
            database::delete_chat,
            database::get_agent_steps,
            database::list_bots,
            database::create_bot,
            database::update_bot,
            database::delete_bot,
            plugins::list_plugins,
            plugins::save_plugin,
            plugins::delete_plugin,
            plugins::test_plugin,
            providers::list_providers,
            providers::find_models,
            providers::save_provider,
            providers::delete_provider,
            core_link::core_status,
            core_link::core_connect,
            core_link::core_run_here,
            core_link::core_own_token,
            core_link::core_disconnect,
            core_link::core_sync_now,
            core_link::core_request,
            skills::list_skills,
            skills::save_skill,
            skills::delete_skill,
            skills::draft_skill,
            routines::list_routines,
            routines::save_routine,
            routines::delete_routine,
            routines::run_routine_now,
            settings::sync_settings,
            settings::default_user_name,
            google::google_status,
            google::google_connect,
            google::google_disconnect,
            google::open_google_setup,
            microsoft::microsoft_status,
            microsoft::microsoft_connect,
            microsoft::microsoft_disconnect,
            microsoft::open_microsoft_setup,
            connectors::list_connectors,
            connectors::connect_connector,
            connectors::disconnect_connector,
            connectors::set_connector_access,
            connectors::test_connector,
            connectors::open_connector_token_page,
            speech::list_voices,
            speech::speak,
            speech::stop_speaking,
            voice::prepare_voice_server,
            voice::transcribe_audio,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Aeris Bot")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                voice::stop_managed_server(&app.state::<voice::VoiceServerState>());
            }
        });
}
