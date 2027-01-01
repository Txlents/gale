//! Preview, deploy, and restart for a profile's remote server, using its
//! stored settings and credentials.

use chrono::{DateTime, Utc};
use eyre::{Context, OptionExt, Result, ensure};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use super::{
    client_only::{self, ClientModChoices, ClientOnlyMod},
    engine::{DeploymentResult, Preview, RestartResult, Session},
    host::{self, HostControl},
    plan::DeploySelection,
    progress::{ProgressReporter, SyncOperation},
    service::{Connector, DeployService},
    settings::{HostSettings, RestartPolicy, TransportSettings},
    spec::DeploymentSpec,
    state::{DeployedMods, OperationRecord},
};
use crate::{
    game::Game,
    profile::{
        export::{ConfigPath, R2Mod},
        server::{
            secrets::{ServerSecret, ServerSecrets},
            settings_store,
        },
        sync::{self, ConfigUpdatePolicy},
    },
    state::ManagerExt,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRequest {
    pub run_id: String,
    pub selection: DeploySelection,
    /// The restart policy the subsequent deploy will use. Bound into the
    /// plan hash so a policy change after preview invalidates the approval.
    pub restart_policy: RestartPolicy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployRequest {
    pub run_id: String,
    pub selection: DeploySelection,
    /// Binds the deployment to the approved preview.
    pub plan_hash: String,
    pub restart_policy: RestartPolicy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRequest {
    pub path: ConfigPath,
    pub policy: ConfigUpdatePolicy,
}

/// A preview with the client-only mods it found in the publication.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreview {
    #[serde(flatten)]
    preview: Preview,
    client_only_mods: Vec<ClientOnlyMod>,
}

/// The deployment state stored on the server, as the status panel shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStateSummary {
    pub deployed_mods: Option<DeployedMods>,
    pub restart_required: bool,
    pub last_operation: Option<OperationRecord>,
}

impl From<Session> for ServerStateSummary {
    fn from(session: Session) -> Self {
        Self {
            deployed_mods: session.state.deployed_mods(),
            restart_required: session.state.restart_required,
            last_operation: session.state.last_operation,
        }
    }
}

/// Everything one operation needs, captured before any await so switching the
/// active profile can't redirect it.
pub(crate) struct RemoteSync {
    app: AppHandle,
    profile_id: i64,
    game: Game,
    sync_id: Option<String>,
    client_mods: ClientModChoices,
    host_control: HostSettings,
    service: DeployService,
}

impl RemoteSync {
    /// The active profile's server. An empty `password` uses the stored one.
    pub(crate) fn for_active_profile(app: &AppHandle, password: &str) -> Result<Self> {
        let manager = app.lock_manager();
        let profile = manager.active_profile();
        let stored = profile
            .server_settings
            .as_ref()
            .ok_or_eyre("the dedicated server has not been configured yet")?;
        let client_mods = stored.client_mods.clone();
        let settings = stored.remote.clone();
        let mod_loader = manager.active_mod_loader();
        let profile_id = profile.id;

        Ok(Self {
            app: app.clone(),
            profile_id,
            game: manager.active_game,
            client_mods,
            sync_id: profile.sync.as_ref().map(|sync| sync.id().to_owned()),
            host_control: settings.host_control,
            service: DeployService {
                connector: Connector {
                    password: remote_credential(
                        &ServerSecrets::for_profile(profile_id)?,
                        &settings.transport,
                        password,
                    )?,
                    settings: settings.transport,
                },
                spec: DeploymentSpec::for_loader(mod_loader)?,
                profile_id: profile_id.to_string(),
                game: manager.active_game().game.slug.to_string(),
                mod_loader,
                cache_dir: app.lock_prefs().cache_dir(),
                http: app.http().clone(),
            },
        })
    }

    pub(crate) fn transport(&self) -> &TransportSettings {
        &self.service.connector.settings
    }

    /// Reads the deployment state from the server, with any warnings.
    pub(crate) async fn status(&self) -> Result<(ServerStateSummary, Vec<String>)> {
        let mut session = self.service.read_session().await?;
        let warnings = std::mem::take(&mut session.warnings);
        let summary = ServerStateSummary::from(session);
        self.remember_deployed_mods(summary.deployed_mods.clone())?;
        Ok((summary, warnings))
    }

    pub(crate) async fn preview(&self, request: PreviewRequest) -> Result<SyncPreview> {
        let mut progress =
            self.reporter(request.run_id, SyncOperation::Preview, &request.selection);
        let result = async {
            let (publication, client_only_mods) =
                self.server_publication(&request.selection).await?;
            let preview = self
                .service
                .preview(
                    publication,
                    request.selection,
                    request.restart_policy,
                    &mut progress,
                )
                .await?;
            Ok(SyncPreview {
                preview,
                client_only_mods,
            })
        }
        .await;
        if result.is_err() {
            progress.failed();
        } else {
            progress.succeeded();
        }
        result
    }

    pub(crate) async fn deploy(&self, request: DeployRequest) -> Result<DeploymentResult> {
        let mut progress = self.reporter(request.run_id, SyncOperation::Deploy, &request.selection);
        let result = async {
            let (publication, _) = self.server_publication(&request.selection).await?;
            let host = self.host()?;
            self.service
                .deploy(
                    publication,
                    request.selection,
                    Some(request.plan_hash),
                    request.restart_policy,
                    host.as_ref(),
                    &mut progress,
                )
                .await
        }
        .await;
        match &result {
            Ok(deployed) => self.remember_deployed_mods(deployed.state.deployed_mods())?,
            Err(_) => progress.failed(),
        }
        result
    }

    /// Performs a restart an earlier deployment left owed, if nobody is playing.
    pub(crate) async fn restart_owed(&self) -> Result<RestartResult> {
        let mut progress =
            ProgressReporter::silent(SyncOperation::Deploy, &DeploySelection::default());
        self.service
            .restart_owed(self.host()?.as_ref(), &mut progress)
            .await
    }

    pub(crate) async fn set_policy(&self, request: PolicyRequest) -> Result<()> {
        // The policy pin comes from the canonical publication, because a
        // client-supplied value could pin the policy at the wrong revision.
        let pinned_at = match &self.sync_id {
            Some(id) => sync::fetch_publication(id, &self.app)
                .await
                .context("failed to fetch the canonical publication for the policy pin")?
                .config
                .get(&request.path)
                .map(|file| file.hash.clone()),
            None => None,
        };
        self.service
            .set_config_policy(request.path, request.policy, pinned_at)
            .await
    }

    /// Records that the user verified a restart outside Gale.
    pub(crate) async fn acknowledge_external_restart(&self) -> Result<()> {
        self.service.acknowledge_external_restart().await
    }

    /// When the profile was last published. `None` when it never was.
    pub(crate) async fn publication_revision(&self) -> Result<Option<DateTime<Utc>>> {
        let Some(id) = &self.sync_id else {
            return Ok(None);
        };
        let metadata = sync::get_profile_meta(id, &self.app).await?;
        Ok(metadata.map(|metadata| metadata.updated_at))
    }

    async fn publication(&self) -> Result<sync::FetchedPublication> {
        let sync_id = self
            .sync_id
            .as_deref()
            .ok_or_eyre("this profile is not published; publish it before syncing the server")?;

        sync::fetch_publication(sync_id, &self.app)
            .await
            .context("failed to fetch the canonical publication")
    }

    /// The publication without the client-only mods that stay off the server,
    /// and every client-only mod it has. Deploy decides again after Preview;
    /// the plan hash refuses an approval that no longer matches.
    async fn server_publication(
        &self,
        selection: &DeploySelection,
    ) -> Result<(sync::FetchedPublication, Vec<ClientOnlyMod>)> {
        let mut publication = self.publication().await?;
        let client_only = if selection.include_mods {
            self.client_only_mods(&publication.manifest.mods)?
        } else {
            Vec::new()
        };
        publication.manifest.mods.retain(|r2mod| {
            !client_only
                .iter()
                .any(|entry| !entry.deploy && entry.name == r2mod.ident.as_str())
        });
        Ok((publication, client_only))
    }

    fn client_only_mods(&self, mods: &[R2Mod]) -> Result<Vec<ClientOnlyMod>> {
        let Some(server) = &self.game.dedicated_server else {
            return Ok(Vec::new());
        };
        let thunderstore = self.app.lock_thunderstore();
        // the catalog only covers the active game
        thunderstore.game_context(self.game)?;

        let mods: Vec<_> = mods
            .iter()
            .filter(|r2mod| r2mod.enabled)
            .map(|r2mod| (r2mod, client_only::find_listing(&thunderstore, r2mod)))
            .collect();
        // A mod missing from a loaded catalog was delisted. Before that, it may
        // just not be there yet, and would be deployed by mistake.
        ensure!(
            mods.iter().all(|(_, listing)| listing.is_some())
                || thunderstore.packages_fetched(&self.app, self.game),
            "the mod list is still loading, so Gale can't tell which mods are client-only; try again in a moment"
        );

        Ok(client_only::review(&mods, server, &self.client_mods))
    }

    fn host(&self) -> Result<Box<dyn HostControl>> {
        let password =
            ServerSecrets::for_profile(self.profile_id)?.get(ServerSecret::DatHostPassword)?;
        Ok(host::from_settings(&self.host_control, password.as_deref()))
    }

    /// Emits progress to the page, which matches the run id before showing it.
    fn reporter(
        &self,
        run_id: String,
        operation: SyncOperation,
        selection: &DeploySelection,
    ) -> ProgressReporter {
        let app = self.app.clone();
        ProgressReporter::new(run_id, operation, selection, move |snapshot| {
            let _ = app.emit("server_sync_operation_progress", snapshot);
        })
    }

    /// Keeps the mods the server is known to have, so the sidebar can tell
    /// whether a deployment is due without connecting to the server.
    fn remember_deployed_mods(&self, deployed: Option<DeployedMods>) -> Result<()> {
        settings_store::remember_deployed_mods(
            &self.app,
            self.profile_id,
            &self.service.connector.settings,
            deployed,
        )
    }
}

pub(crate) fn remote_credential(
    secrets: &ServerSecrets,
    settings: &TransportSettings,
    provided: &str,
) -> Result<String> {
    match ServerSecret::required_by(settings) {
        Some(secret) => secrets.resolve(secret, provided),
        None => Ok(String::new()),
    }
}
