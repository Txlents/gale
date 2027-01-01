//! Commands for deploying the active profile to its remote server.
//!
//! Connection tests only verify the supplied connection details. The routine
//! requests use the stored settings and stored credentials.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, command};

use super::{
    engine::{DeploymentResult, RestartResult},
    operation,
    remote::{self, ConnectionTestResult},
    remote_sync::{
        DeployRequest, PolicyRequest, PreviewRequest, RemoteSync, ServerStateSummary, SyncPreview,
        remote_credential,
    },
    settings::{RemoteServerSettings, TransportSettings},
    state::RestartOutcome,
};
use crate::{
    profile::server::{
        active_profile_id, ensure_no_pending_installs,
        secrets::{ServerSecret, ServerSecrets},
    },
    util::cmd::Result,
};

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
) -> Result<SyncPreview> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{
        export::ConfigPath,
        server::secrets::in_memory_secrets,
        server_sync::{
            plan::ConfigDecision,
            settings::{RemoteAuthentication, RestartPolicy},
        },
        sync::ConfigUpdatePolicy,
    };

    #[test]
    fn credential_missing_only_when_the_required_secret_is_absent() {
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
