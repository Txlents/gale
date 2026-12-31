//! Dedicated-server commands.
//!
//! Two concerns are deliberately separate:
//!
//! - **Setup** saves settings and credentials explicitly. Connection tests
//!   only verify the supplied connection details.
//! - **Routine synchronization** (`get_server_sync_status`,
//!   `preview_server_sync`, `deploy_server_sync`, `restart_owed_server`,
//!   `set_server_config_policy`) uses the stored settings plus stored
//!   credentials.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use eyre::{Context, OptionExt, ensure};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, command};
use tokio::sync::Mutex;

use super::settings_store::SaveServerSettingsRequest;
use crate::{
    profile::{
        server::{
            args,
            engine::{DeploymentResult, Preview, RestartResult},
            local, operation,
            remote::{self, ConnectionTestResult},
            remote_sync::{
                DeployRequest, PolicyRequest, PreviewRequest, RemoteSync, ServerStateSummary,
                remote_credential,
            },
            runtime::{self, ServerStatus, SharedChild},
            secrets::{ServerSecret, ServerSecrets},
            settings::{
                ProfileServerSettings, RemoteServerSettings, SyncDialogPreferences,
                TransportSettings,
            },
            settings_store::{persist_settings, update_settings_for},
            state::RestartOutcome,
        },
        sync,
    },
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServerRequest {
    pub settings: RemoteServerSettings,
    #[serde(default)]
    pub password: String,
}

/// A routine request against the stored settings. A typed `password`
/// overrides the stored one.
#[derive(Debug, Deserialize)]
pub struct ServerSyncRequest<T> {
    #[serde(flatten)]
    pub operation: T,
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCredentialRequest {
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSyncStatus {
    /// The deployment state on the server, when it could be read.
    pub server: Option<ServerStateSummary>,
    /// When the profile was last published.
    pub publication_revision: Option<DateTime<Utc>>,
    /// Stored credentials were insufficient to read the server.
    pub credential_required: bool,
    pub warnings: Vec<String>,
}

// ---------- settings ----------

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

// ---------- local launch ----------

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

// ---------- connection tests (setup) ----------

#[command]
pub async fn test_remote_server_connection(
    request: RemoteServerRequest,
    app: AppHandle,
) -> Result<ConnectionTestResult> {
    let profile_id = active_profile_id(&app);
    // Only the file transfer is exercised, so host-provider fields must not
    // gate it.
    request.settings.transport.validate()?;

    let secrets = ServerSecrets::for_profile(profile_id)?;
    let credential = remote_credential(&secrets, &request.settings.transport, &request.password)?;

    let result = tokio::task::spawn_blocking(move || {
        remote::test_connection(&request.settings.transport, &credential)
    })
    .await
    .map_err(|err| eyre::eyre!("remote connection task failed: {err}"))??;

    Ok(result)
}

// ---------- routine synchronization ----------

#[command]
pub async fn get_server_sync_status(
    request: ServerCredentialRequest,
    app: AppHandle,
) -> Result<ServerSyncStatus> {
    let sync = RemoteSync::for_active_profile(&app, &request.password)?;
    let transport = sync.transport().clone();
    let secrets = ServerSecrets::for_profile(active_profile_id(&app))?;

    let (publication, server) = tokio::join!(sync.publication_revision(), sync.status());

    let mut warnings = Vec::new();
    let publication_revision = publication.unwrap_or_else(|err| {
        warnings.push(format!("could not check for a new publication: {err:#}"));
        None
    });
    let mut credential_required = false;
    let server = match server {
        Ok((server, server_warnings)) => {
            warnings.extend(server_warnings);
            Some(server)
        }
        Err(err) => {
            credential_required = credential_missing(&secrets, &transport, &request.password);
            warnings.push(format!("could not read server status: {err:#}"));
            None
        }
    };

    Ok(ServerSyncStatus {
        server,
        publication_revision,
        credential_required,
        warnings,
    })
}

/// Whether the credential the connection needs is absent from both the
/// request and the credential store. The only failure that entering a
/// credential can fix. Other failures appear as plain warnings.
fn credential_missing(
    secrets: &ServerSecrets,
    transport: &TransportSettings,
    password: &str,
) -> bool {
    // SSH agent auth has no storable credential.
    let Some(secret) = ServerSecret::required_by(transport) else {
        return false;
    };
    password.is_empty() && secrets.has(secret).is_ok_and(|saved| !saved)
}

#[command]
pub async fn preview_server_sync(
    request: ServerSyncRequest<PreviewRequest>,
    app: AppHandle,
) -> Result<Preview> {
    ensure_no_pending_installs(&app)?;
    let sync = RemoteSync::for_active_profile(&app, &request.password)?;
    Ok(sync.preview(request.operation).await?)
}

#[command]
pub async fn deploy_server_sync(
    request: ServerSyncRequest<DeployRequest>,
    app: AppHandle,
) -> Result<DeploymentResult> {
    ensure_no_pending_installs(&app)?;
    let sync = RemoteSync::for_active_profile(&app, &request.password)?;
    let needs_attention = |deployed: &DeploymentResult| {
        !deployed.failed_config_writes.is_empty() || restart_needs_attention(deployed.restart)
    };
    Ok(operation::run(&app, needs_attention, sync.deploy(request.operation)).await?)
}

/// Performs the restart an earlier deployment left owed. Refuses unless the
/// hosting provider says nobody is playing.
#[command]
pub async fn restart_owed_server(
    request: ServerCredentialRequest,
    app: AppHandle,
) -> Result<RestartResult> {
    let sync = RemoteSync::for_active_profile(&app, &request.password)?;
    let needs_attention = |result: &RestartResult| restart_needs_attention(result.restart);
    Ok(operation::run(&app, needs_attention, sync.restart_owed()).await?)
}

/// Whether a restart Gale attempted may have left the server down.
fn restart_needs_attention(restart: RestartOutcome) -> bool {
    matches!(
        restart,
        RestartOutcome::Failed | RestartOutcome::StartupUnverified
    )
}

#[command]
pub async fn set_server_config_policy(
    request: ServerSyncRequest<PolicyRequest>,
    app: AppHandle,
) -> Result<()> {
    let sync = RemoteSync::for_active_profile(&app, &request.password)?;
    Ok(operation::run(&app, |()| false, sync.set_policy(request.operation)).await?)
}

/// Explicitly records that the user verified a restart outside Gale.
/// Reading a running status cannot establish that a restart happened.
#[command]
pub async fn acknowledge_external_server_restart(
    request: ServerCredentialRequest,
    app: AppHandle,
) -> Result<()> {
    let sync = RemoteSync::for_active_profile(&app, &request.password)?;
    Ok(operation::run(&app, |()| false, sync.acknowledge_external_restart()).await?)
}

// ---------- misc ----------

fn ensure_no_pending_installs(app: &AppHandle) -> eyre::Result<()> {
    ensure!(
        app.install_queue().lock().is_idle(),
        "please wait for mod installations to finish before syncing the server"
    );

    Ok(())
}

fn active_profile_id(app: &AppHandle) -> i64 {
    app.lock_manager().active_profile().id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{
        export::ConfigPath,
        server::{
            plan::ConfigDecision,
            settings::{RemoteAuthentication, RestartPolicy},
        },
        sync::ConfigUpdatePolicy,
    };

    #[test]
    fn credential_missing_only_when_the_required_secret_is_absent() {
        use super::super::secrets::in_memory_secrets;

        let secrets = in_memory_secrets();

        // Password auth needs the SFTP credential.
        let mut transport = TransportSettings::default();
        assert!(credential_missing(&secrets, &transport, ""));

        // A provided value or a stored credential both cover it.
        assert!(!credential_missing(&secrets, &transport, "typed"));
        secrets.set(ServerSecret::SftpPassword, "saved").unwrap();
        assert!(!credential_missing(&secrets, &transport, ""));

        // Agent auth needs no credential at all.
        transport.authentication = RemoteAuthentication::Agent;
        secrets.remove(ServerSecret::SftpPassword).unwrap();
        assert!(!credential_missing(&secrets, &transport, ""));
    }

    /// The page sends each routine request as one flat object, the shape
    /// `src/lib/api/profile/server.ts` builds. Typed credentials must reach
    /// the operation rather than silently fall back to the stored ones.
    #[test]
    fn sync_requests_accept_the_flat_payloads_the_page_sends() {
        let config = ConfigPath::try_from("BepInEx/config/a.cfg".to_owned()).unwrap();
        let deploy: ServerSyncRequest<DeployRequest> = serde_json::from_value(serde_json::json!({
            "selection": {
                "includeMods": false, "includeConfigs": true,
                "applyConfigs": [config.as_str()], "restoreConfigs": [], "declineConfigs": [],
            },
            "planHash": "approved-hash", "restartPolicy": "whenEmpty",
            "password": "typed-password", "runId": "run-1",
        }))
        .unwrap();
        assert_eq!(deploy.operation.plan_hash, "approved-hash");
        assert_eq!(
            deploy.operation.selection.configs,
            Some([(config.clone(), ConfigDecision::Apply)].into())
        );
        assert_eq!(deploy.operation.restart_policy, RestartPolicy::WhenEmpty);
        assert_eq!(deploy.operation.run_id, "run-1");
        assert_eq!(deploy.password, "typed-password");

        let policy: ServerSyncRequest<PolicyRequest> = serde_json::from_value(serde_json::json!({
            "path": config.as_str(), "policy": "alwaysKeep", "password": "typed-password",
        }))
        .unwrap();
        assert_eq!(policy.operation.path, config);
        assert_eq!(policy.operation.policy, ConfigUpdatePolicy::AlwaysKeep);
        assert_eq!(policy.password, "typed-password");

        let status: ServerCredentialRequest =
            serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(status.password, "");
    }
}
