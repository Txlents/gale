//! Connecting, staging, plan binding, and every remote operation for one
//! profile's server. Free of application state, so tests and benchmarks can
//! run it against local fixtures.

use std::path::PathBuf;

use eyre::{Context, Result, bail};
use reqwest_middleware::ClientWithMiddleware;

use super::{
    engine::{self, DeploymentResult, Preview, RestartResult, Session},
    host::HostControl,
    paths::RemotePathBuf,
    plan::{DeploySelection, DesiredDeployment, PlanContext},
    progress::ProgressReporter,
    remote::{self, ConnectionAttempt, RemoteOps},
    settings::{RestartPolicy, TransportSettings},
    spec::DeploymentSpec,
    stage,
};
use crate::{
    game::mod_loader::ModLoader,
    profile::{
        export::{ConfigPath, ContentHash},
        sync::{ConfigUpdatePolicy, FetchedPublication},
    },
};

/// Opens authenticated connections to one remote server.
#[derive(Clone)]
pub(crate) struct Connector {
    pub(crate) settings: TransportSettings,
    pub(crate) password: String,
}

impl Connector {
    /// Connects to the remote server, failing on untrusted keys rather than
    /// silently sending credentials.
    pub(crate) fn connect(&self) -> Result<Box<dyn RemoteOps>> {
        match remote::connect(&self.settings, &self.password)? {
            ConnectionAttempt::Connected(connection) => Ok(connection),
            ConnectionAttempt::HostKeyUntrusted { fingerprint } => {
                bail!(
                    "SFTP host key is not trusted ({fingerprint}); trust it from the server settings first"
                );
            }
            ConnectionAttempt::CertificateUntrusted { fingerprint } => {
                bail!(
                    "FTPS certificate is not trusted ({fingerprint}); pin it from the server settings first"
                );
            }
        }
    }
}

/// A profile's binding to its game and its remote server.
pub(crate) struct DeployService {
    pub(crate) connector: Connector,
    pub(crate) spec: DeploymentSpec,
    /// The profile identity a plan approval is bound to.
    pub(crate) profile_id: String,
    /// The game slug a plan approval is bound to.
    pub(crate) game: String,
    pub(crate) mod_loader: &'static ModLoader<'static>,
    pub(crate) cache_dir: PathBuf,
    /// Downloads mod packages for staging.
    pub(crate) http: ClientWithMiddleware,
}

impl DeployService {
    /// The context the plan hash binds an approval to: the profile, game,
    /// remote identity, and the restart policy the operation will apply.
    pub(crate) fn plan_context(&self, restart_policy: RestartPolicy) -> PlanContext {
        PlanContext {
            profile_id: self.profile_id.clone(),
            game: self.game.clone(),
            target: self.connector.settings.describe_target(),
            restart_policy,
        }
    }

    /// Opens a session and runs blocking work on it behind the async
    /// boundary. The work reads deployment state itself.
    pub(crate) async fn with_session<T: Send + 'static>(
        &self,
        work: impl FnOnce(Session) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.spawn_session(engine::connect_session, work).await
    }

    /// A live read of the remote deployment state.
    pub(crate) async fn read_session(&self) -> Result<Session> {
        self.spawn_session(engine::open_session, Ok).await
    }

    async fn spawn_session<T: Send + 'static>(
        &self,
        open: fn(Box<dyn RemoteOps>, &DeploymentSpec, RemotePathBuf) -> Result<Session>,
        work: impl FnOnce(Session) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let connector = self.connector.clone();
        let spec = self.spec.clone();
        let base = self.connector.settings.server_directory()?;
        tokio::task::spawn_blocking(move || work(open(connector.connect()?, &spec, base)?))
            .await
            .context("remote operation task failed")?
    }

    /// Stages the publication's payload when the selection includes mods.
    async fn stage(
        &self,
        publication: &FetchedPublication,
        include_mods: bool,
        progress: &mut ProgressReporter,
    ) -> Result<DesiredDeployment> {
        stage::stage_fetched(
            publication,
            self.cache_dir.clone(),
            self.http.clone(),
            self.mod_loader,
            &self.spec,
            include_mods,
            progress,
        )
        .await
        .context("failed to stage the published mod set")
    }

    /// Stages `publication` and plans `selection` against the live remote.
    pub(crate) async fn preview(
        &self,
        publication: FetchedPublication,
        selection: DeploySelection,
        restart_policy: RestartPolicy,
        progress: &mut ProgressReporter,
    ) -> Result<Preview> {
        let desired = self
            .stage(&publication, selection.include_mods, progress)
            .await?;
        let connector = self.connector.clone();
        engine::preview(
            move || connector.connect(),
            self.spec.clone(),
            self.connector.settings.server_directory()?,
            publication,
            desired,
            selection,
            self.plan_context(restart_policy),
            progress,
        )
        .await
    }

    /// Stages `publication` and deploys `selection`, then applies
    /// `restart_policy` through `host`. A `plan_hash` binds the deployment
    /// to an approved preview.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn deploy(
        &self,
        publication: FetchedPublication,
        selection: DeploySelection,
        plan_hash: Option<String>,
        restart_policy: RestartPolicy,
        host: &dyn HostControl,
        progress: &mut ProgressReporter,
    ) -> Result<DeploymentResult> {
        let desired = self
            .stage(&publication, selection.include_mods, progress)
            .await?;
        let connector = self.connector.clone();
        engine::deploy(
            move || connector.connect(),
            self.spec.clone(),
            self.connector.settings.server_directory()?,
            publication,
            desired,
            selection,
            self.plan_context(restart_policy),
            plan_hash,
            host,
            restart_policy,
            progress,
        )
        .await
    }

    /// Performs a restart an earlier deployment left owed, if nobody is playing.
    pub(crate) async fn restart_owed(
        &self,
        host: &dyn HostControl,
        progress: &mut ProgressReporter,
    ) -> Result<RestartResult> {
        let session = self.with_session(Ok).await?;
        engine::restart_owed(session, host, progress).await
    }

    /// Sets a persistent per-file update policy, pinned at the canonical
    /// publication's hash for that file.
    pub(crate) async fn set_config_policy(
        &self,
        path: ConfigPath,
        policy: ConfigUpdatePolicy,
        pinned_at: Option<ContentHash>,
    ) -> Result<()> {
        self.with_session(move |mut session| {
            engine::set_config_policy(&mut session, &path, policy, pinned_at.as_ref())
        })
        .await
    }

    /// Records the user's confirmation that the server was restarted
    /// outside Gale.
    pub(crate) async fn acknowledge_external_restart(&self) -> Result<()> {
        self.with_session(|mut session| engine::acknowledge_external_restart(&mut session))
            .await
    }
}
