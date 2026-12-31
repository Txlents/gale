use std::sync::Arc;

use eyre::{Context, OptionExt};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, command};
use tokio::sync::Mutex;

use super::{
    active_profile_id, args,
    config::ProfileServerSettings,
    ensure_no_pending_installs, local,
    runtime::{self, ServerStatus, SharedChild},
    secrets::{ServerSecret, ServerSecrets},
    settings_store::{SaveServerSettingsRequest, persist_settings, update_settings_for},
};
use crate::{
    profile::{server_sync::settings::SyncDialogPreferences, sync},
    state::ManagerExt,
    util::cmd::Result,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchDedicatedServerRequest {
    /// Settings to launch with. The local ones are saved to the profile.
    pub settings: ProfileServerSettings,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub remember_password: bool,
}

#[command]
pub fn get_dedicated_server_settings(app: AppHandle) -> Option<ProfileServerSettings> {
    app.lock_manager().active_profile().server_settings.clone()
}

/// Which of the profile's credentials have a stored value, so the UI can
/// show "saved" markers. Values are never returned.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedServerCredentials {
    pub game_password: bool,
    pub sftp_password: bool,
    pub ftp_password: bool,
    pub ssh_key_passphrase: bool,
    pub dat_host_password: bool,
}

#[command]
pub fn get_saved_server_credentials(app: AppHandle) -> Result<SavedServerCredentials> {
    let secrets = ServerSecrets::for_profile(active_profile_id(&app))?;
    Ok(SavedServerCredentials {
        game_password: secrets.has(ServerSecret::GamePassword)?,
        sftp_password: secrets.has(ServerSecret::SftpPassword)?,
        ftp_password: secrets.has(ServerSecret::FtpPassword)?,
        ssh_key_passphrase: secrets.has(ServerSecret::SshKeyPassphrase)?,
        dat_host_password: secrets.has(ServerSecret::DatHostPassword)?,
    })
}

#[command]
pub fn get_sync_dialog_preferences(app: AppHandle) -> SyncDialogPreferences {
    app.lock_manager()
        .active_profile()
        .server_settings
        .as_ref()
        .map(|settings| settings.sync_dialog.clone())
        .unwrap_or_default()
}

#[command]
pub fn set_sync_dialog_preferences(
    preferences: SyncDialogPreferences,
    app: AppHandle,
) -> Result<()> {
    Ok(update_settings_for(
        &app,
        active_profile_id(&app),
        |settings| settings.sync_dialog = preferences,
    )?)
}

#[command]
pub async fn set_dedicated_server_settings(
    request: SaveServerSettingsRequest,
    app: AppHandle,
) -> Result<()> {
    request.settings.validate()?;

    let profile_id = active_profile_id(&app);
    let secrets = ServerSecrets::for_profile(profile_id)?;
    persist_settings(
        &app,
        profile_id,
        &secrets,
        request.settings.clone(),
        &request,
    )?;

    Ok(())
}

#[command]
pub async fn launch_dedicated_server(
    request: LaunchDedicatedServerRequest,
    app: AppHandle,
) -> Result<ServerStatus> {
    let profile_id = active_profile_id(&app);

    if app.lock_server_runtime().is_running() {
        return Err(eyre::eyre!("a Gale-managed dedicated server is already running").into());
    }

    if app.lock_prefs().pull_before_launch {
        sync::pull_profile(false, profile_id, &app).await?;
    }

    ensure_no_pending_installs(&app)?;

    let secrets = ServerSecrets::for_profile(profile_id)?;
    let password = secrets.resolve(ServerSecret::GamePassword, &request.password)?;

    // Resolve by the captured id. The `pull_profile` call awaited, so the
    // active profile may have changed since then. Never combine profile
    // A's credentials with profile B's settings or launch context.
    let game = app.lock_manager().profile_by_id(profile_id)?.0;
    let settings = request.settings;
    args::validate_game_args(game, &settings.local, &password)?;
    // the page may hold unsaved remote edits, which launching must not save
    let saved = settings.local.clone();
    update_settings_for(&app, profile_id, |stored| stored.local = saved)?;
    secrets.persist(
        ServerSecret::GamePassword,
        &password,
        request.remember_password,
    )?;

    let (status, child, pid) = {
        let manager = app.lock_manager();
        let (game, profile) = manager.profile_by_id(profile_id)?;
        let managed = manager
            .games
            .get(&game)
            .ok_or_eyre("the profile's game is not installed")?;

        // Installs write under the manager lock held here and refuse a
        // locked profile, so one that has not started yet fails cleanly. A
        // batch already underway must finish first: refusing it midway
        // would roll back files the server is about to load.
        if app.install_queue().lock().has_any_for_profile(profile_id) {
            return Err(eyre::eyre!(
                "please wait for mod installations to finish before starting the server"
            )
            .into());
        }

        // Keep the runtime locked from the final check through registration
        // so concurrent launches cannot leave an untracked process running.
        let mut runtime = app.lock_server_runtime();
        if runtime.is_running() {
            return Err(eyre::eyre!("a Gale-managed dedicated server is already running").into());
        }
        let process = local::launch(
            managed,
            profile,
            &settings.local,
            &password,
            &app.lock_prefs(),
        )?;
        let pid = process
            .child
            .id()
            .ok_or_eyre("dedicated server process has no pid")?;
        let child: SharedChild = Arc::new(Mutex::new(process.child));
        let status = runtime.register(
            process.profile_id,
            process.game,
            process.server_dir,
            pid,
            child.clone(),
        )?;
        (status, child, pid)
    };

    runtime::emit_status(&app, &status);
    runtime::watch(app.clone(), child, pid);

    Ok(status)
}

#[command]
pub fn get_dedicated_server_status(app: AppHandle) -> Result<ServerStatus> {
    Ok(app.lock_server_runtime().status())
}

#[command]
pub fn open_dedicated_server_dir(app: AppHandle) -> Result<()> {
    let running_dir = { app.lock_server_runtime().server_dir() };

    let path = match running_dir {
        Some(path) => path,

        None => {
            let manager = app.lock_manager();
            let prefs = app.lock_prefs();
            let game = manager.active_game();

            local::locate_server_dir(game, &prefs)?.0
        }
    };

    open::that_detached(&path).wrap_err_with(|| {
        format!(
            "failed to open dedicated server directory {}",
            path.display()
        )
    })?;

    Ok(())
}

#[command]
pub async fn force_stop_dedicated_server(app: AppHandle) -> Result<()> {
    let (pid, child) = {
        let mut runtime = app.lock_server_runtime();
        match runtime.begin_stop() {
            Some(pair) => pair,
            // Already stopped, or a stop is already in flight. Still
            // report the status so the UI stays in sync.
            None => {
                runtime::emit_status(&app, &runtime.status());
                return Ok(());
            }
        }
    };

    runtime::kill(app, pid, child).await?;
    Ok(())
}
