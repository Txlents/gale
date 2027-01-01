//! The deployment engine.
//!
//! One deployment is three phases:
//!
//! 1. **Plan.** Snapshot the remote and run the pure planner ([`preview_with_progress`],
//!    or the re-plan inside [`deploy_with_progress`]). The plan hash binds user approval
//!    to exactly the actions that will run.
//! 2. **Files.** Apply removals, uploads, and config writes; record every
//!    success in the deployment state and persist it before touching the
//!    game process.
//! 3. **Restart.** The async [`apply_restart_policy_reporting`] consults the host
//!    provider, then [`finish`] records the operation.
//!
//! Only one operation changes a server at a time, which
//! [`ServerOperations`](super::operation::ServerOperations) ensures within
//! Gale. The state's sequence number catches changes from anywhere else.

mod execute;
mod layout;
mod restart;
mod session;
mod snapshot;
#[cfg(test)]
mod tests;

use chrono::{DateTime, Utc};
use eyre::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tracing::warn;

pub(super) use self::restart::apply_restart_policy_reporting;
pub use self::session::{Session, connect_session, open_session};
use self::{
    execute::execute,
    session::{persist_state, refresh_state},
    snapshot::take_snapshot,
};
use super::{
    host::HostControl,
    paths::RemotePathBuf,
    plan::{self, DeploySelection, DeploymentPlan, DesiredDeployment, PlanContext},
    progress::{ProgressReporter, SyncOperation, SyncPhase},
    remote::RemoteOps,
    settings::RestartPolicy,
    spec::DeploymentSpec,
    state::{
        OperationRecord, OperationStatus, OperationSummary, RestartOutcome, ServerDeploymentState,
    },
};
use crate::profile::{
    export::{ConfigPath, ContentHash},
    sync::{ConfigUpdatePolicy, FetchedPublication},
};

/// A preview: the plan plus the context the UI needs to explain it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub plan: DeploymentPlan,
    pub warnings: Vec<String>,
}

/// Snapshots the remote and computes the plan without writing to the
/// server. A preview is advisory: Deploy snapshots again and refuses an
/// approval whose plan no longer matches.
pub fn preview_with_progress(
    session: &mut Session,
    publication: &FetchedPublication,
    desired: &DesiredDeployment,
    selection: &DeploySelection,
    context: &PlanContext,
    progress: &mut ProgressReporter,
) -> Result<Preview> {
    let snapshot = take_snapshot(session, publication, desired, selection, progress)?;
    progress.phase(SyncPhase::BuildingPlan);
    let plan = plan::build_plan(
        publication,
        desired,
        &snapshot,
        selection,
        context,
        &session.mapper.spec,
    )?;

    progress.phase(SyncPhase::FinalizingPreview);
    Ok(Preview {
        plan,
        warnings: session.warnings.clone(),
    })
}

/// The file phase of a deployment. The caller decides the restart, then calls [`complete_with_progress`].
pub struct Deployment {
    pub plan: DeploymentPlan,
    pub summary: OperationSummary,
    pub warnings: Vec<String>,
    /// Selected config files whose write failed; their records were not
    /// advanced.
    pub failed_config_writes: Vec<ConfigPath>,
    started_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentResult {
    pub plan: DeploymentPlan,
    pub summary: OperationSummary,
    pub warnings: Vec<String>,
    pub failed_config_writes: Vec<ConfigPath>,
    pub restart: RestartOutcome,
    pub state: ServerDeploymentState,
}

/// Runs the blocking remote preview behind the async process boundary.
#[allow(clippy::too_many_arguments)]
pub async fn preview(
    connect: impl FnOnce() -> Result<Box<dyn RemoteOps>> + Send + 'static,
    spec: DeploymentSpec,
    base: RemotePathBuf,
    publication: FetchedPublication,
    desired: DesiredDeployment,
    selection: DeploySelection,
    context: PlanContext,
    progress: &mut ProgressReporter,
) -> Result<Preview> {
    with_blocking_session(
        connect,
        spec,
        base,
        progress,
        move |mut session, progress| {
            preview_with_progress(
                &mut session,
                &publication,
                &desired,
                &selection,
                &context,
                progress,
            )
        },
    )
    .await
}

/// Opens a session and runs blocking remote work on it behind the async
/// boundary. The caller's reporter moves into the blocking task and comes
/// back afterwards, so progress keeps flowing to the same sink.
async fn with_blocking_session<T: Send + 'static>(
    connect: impl FnOnce() -> Result<Box<dyn RemoteOps>> + Send + 'static,
    spec: DeploymentSpec,
    base: RemotePathBuf,
    progress: &mut ProgressReporter,
    work: impl FnOnce(Session, &mut ProgressReporter) -> Result<T> + Send + 'static,
) -> Result<T> {
    let placeholder = ProgressReporter::silent(SyncOperation::Preview, &DeploySelection::default());
    let mut moved = std::mem::replace(progress, placeholder);
    let (result, returned) = tokio::task::spawn_blocking(move || {
        let result = (|| {
            moved.phase(SyncPhase::Connecting);
            let ops = connect()?;
            moved.phase(SyncPhase::ReadingState);
            work(connect_session(ops, &spec, base)?, &mut moved)
        })();
        (result, moved)
    })
    .await
    .context("remote operation task failed")?;
    *progress = returned;
    result
}

/// Runs the blocking file phase, then the async restart.
#[allow(clippy::too_many_arguments)]
pub async fn deploy(
    connect: impl FnOnce() -> Result<Box<dyn RemoteOps>> + Send + 'static,
    spec: DeploymentSpec,
    base: RemotePathBuf,
    publication: FetchedPublication,
    desired: DesiredDeployment,
    selection: DeploySelection,
    context: PlanContext,
    expected_plan_hash: Option<String>,
    host: &dyn HostControl,
    policy: RestartPolicy,
    progress: &mut ProgressReporter,
) -> Result<DeploymentResult> {
    let restart_may_follow = host.can_restart() && policy != RestartPolicy::Manual;
    let (session, deployment) = with_blocking_session(
        connect,
        spec,
        base,
        progress,
        move |mut session, progress| {
            let deployment = deploy_with_progress(
                &mut session,
                &publication,
                &desired,
                &selection,
                &context,
                expected_plan_hash.as_deref(),
                restart_may_follow,
                progress,
            )?;
            Ok((session, deployment))
        },
    )
    .await?;
    complete_with_progress(session, deployment, host, policy, progress).await
}

/// Completes the restart and records the result.
pub async fn complete_with_progress(
    mut session: Session,
    deployment: Deployment,
    host: &dyn HostControl,
    policy: RestartPolicy,
    progress: &mut ProgressReporter,
) -> Result<DeploymentResult> {
    progress.phase(SyncPhase::ApplyingRestart);
    let report =
        apply_restart_policy_reporting(host, policy, session.state.restart_required, progress)
            .await;
    let restart = report.outcome;
    let plan = deployment.plan.clone();
    let summary = deployment.summary.clone();
    let mut warnings = deployment.warnings.clone();
    warnings.extend(report.warning);
    let failed_config_writes = deployment.failed_config_writes.clone();
    let state = tokio::task::spawn_blocking(move || finish(&mut session, deployment, restart))
        .await
        .context("deployment finalization task failed")??;

    progress.succeeded();

    Ok(DeploymentResult {
        plan,
        summary,
        warnings,
        failed_config_writes,
        restart,
        state,
    })
}

/// What a restart the user asked for did.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestartResult {
    pub restart: RestartOutcome,
    pub warning: Option<String>,
}

/// Performs a restart an earlier deployment left owed, without deploying
/// anything. Refuses unless the host says nobody is playing.
pub async fn restart_owed(
    session: Session,
    host: &dyn HostControl,
    progress: &mut ProgressReporter,
) -> Result<RestartResult> {
    let started_at = Utc::now();
    let mut session = tokio::task::spawn_blocking(move || {
        let mut session = session;
        refresh_state(&mut session)?;
        ensure!(
            session.state.restart_required,
            "the server doesn't need a restart"
        );
        eyre::Ok(session)
    })
    .await
    .context("restart preparation task failed")??;

    ensure!(
        host.can_restart(),
        "no hosting provider is set up, so Gale can't restart the server"
    );
    let status = host
        .status()
        .await
        .context("could not check whether anyone is playing")?;
    match status.players {
        Some(0) => {}
        Some(1) => {
            bail!("1 player is on the server");
        }
        Some(players) => {
            bail!("{players} players are on the server");
        }
        None => {
            bail!("the host didn't say how many players are on the server");
        }
    }

    let report = restart::do_restart(host, Some(status), progress).await;
    let result = RestartResult {
        restart: report.outcome,
        warning: report.warning.clone(),
    };
    tokio::task::spawn_blocking(move || {
        let mut record = session.state.last_operation.take().unwrap_or_else(|| {
            OperationRecord::finished(started_at, OperationStatus::Succeeded, report.outcome)
        });
        record.restart = report.outcome;
        session.state.restart_required = report.outcome != RestartOutcome::Restarted;
        session.state.record_operation(record);
        persist_state(&mut session)
    })
    .await
    .context("restart finalization task failed")??;
    Ok(result)
}

/// Executes an approved plan.
///
/// The plan is computed again from a fresh snapshot and must hash
/// identically to `expected_plan_hash`. An approval for a different plan is
/// never reused. If the deployment fails partway through, the state still
/// describes exactly which files succeeded, and the operation is recorded
/// as failed.
///
/// `restart_may_follow` says whether the caller's restart policy and host
/// can restart the server after the file phase.
#[allow(clippy::too_many_arguments)]
pub fn deploy_with_progress(
    session: &mut Session,
    publication: &FetchedPublication,
    desired: &DesiredDeployment,
    selection: &DeploySelection,
    context: &PlanContext,
    expected_plan_hash: Option<&str>,
    restart_may_follow: bool,
    progress: &mut ProgressReporter,
) -> Result<Deployment> {
    let started_at = Utc::now();
    let snapshot = take_snapshot(session, publication, desired, selection, progress)?;
    progress.phase(SyncPhase::BuildingPlan);
    let plan = plan::build_plan(
        publication,
        desired,
        &snapshot,
        selection,
        context,
        &session.mapper.spec,
    )?;
    if let Some(expected) = expected_plan_hash
        && plan.hash != expected
    {
        return Err(plan::StalePlan.into());
    }

    let (summary, warnings, failed_config_writes) =
        match execute(session, &plan, desired, publication, progress) {
            Ok(outcome) => outcome,
            Err(error) => {
                warn!(%error, "deployment failed; recording accurate state");
                return Err(abort(
                    session,
                    started_at,
                    &plan,
                    error,
                    "deployment failed during the file phase",
                ));
            }
        };

    // Persist the deployment state after the file phase, before the caller
    // restarts the server. A crash during the restart still leaves correct
    // ownership and revision records, and seeing a newer remote state aborts
    // before the restart. When no restart can follow, `finish` persists the
    // same records next, so writing them here first would repeat the work.
    if restart_may_follow && session.state.restart_required {
        progress.phase(SyncPhase::PersistingState);
        if let Err(error) = persist_state(session) {
            return Err(abort(
                session,
                started_at,
                &plan,
                error,
                "failed to persist remote deployment state after file changes",
            ));
        }
    }

    Ok(Deployment {
        plan,
        summary,
        warnings,
        failed_config_writes,
        started_at,
    })
}

/// Records the failed operation with whatever state is accurate and returns
/// `error` annotated with the recording outcome.
fn abort(
    session: &mut Session,
    started_at: DateTime<Utc>,
    plan: &DeploymentPlan,
    error: eyre::Report,
    context: &str,
) -> eyre::Report {
    session.state.record_operation(OperationRecord {
        publication_revision: Some(plan.publication_revision),
        mods_revision: plan.mods_phase.then(|| plan.mods_revision.clone()),
        error: Some(error.to_string()),
        ..OperationRecord::finished(
            started_at,
            OperationStatus::Failed,
            RestartOutcome::NotRequired,
        )
    });
    let unrecorded = persist_state(session)
        .err()
        .map(|err| format!("; failure record could not be persisted: {err:#}"))
        .unwrap_or_default();
    error.wrap_err(format!(
        "{context}; remote filesystem may need reconciliation{unrecorded}"
    ))
}

/// Records the operation and persists the final state.
/// Returns the state so callers can refresh status without reconnecting.
pub fn finish(
    session: &mut Session,
    deployment: Deployment,
    restart: RestartOutcome,
) -> Result<ServerDeploymentState> {
    session.state.restart_required = match restart {
        RestartOutcome::Restarted => false,
        RestartOutcome::NotRequired => session.state.restart_required,
        _ => true,
    };

    // A deployment with failed writes is not a success: it is Partial, with
    // the per-file records describing exactly what landed.
    let failed_writes = deployment.failed_config_writes.len();
    let status = if failed_writes == 0 {
        OperationStatus::Succeeded
    } else {
        OperationStatus::Partial
    };
    session.state.record_operation(OperationRecord {
        publication_revision: Some(deployment.plan.publication_revision),
        mods_revision: deployment
            .plan
            .mods_phase
            .then(|| deployment.plan.mods_revision.clone()),
        summary: deployment.summary.clone(),
        error: (failed_writes > 0)
            .then(|| format!("{failed_writes} selected config file(s) could not be written")),
        ..OperationRecord::finished(deployment.started_at, status, restart)
    });

    persist_state(session)?;

    Ok(session.state.clone())
}

/// Records the user's explicit confirmation that the server was restarted
/// outside Gale. A running status alone cannot prove a restart occurred.
pub fn acknowledge_external_restart(session: &mut Session) -> Result<()> {
    refresh_state(session)?;
    ensure!(
        session.state.restart_required,
        "there is no outstanding restart to acknowledge"
    );
    session.state.restart_required = false;
    session.state.record_operation(OperationRecord {
        mods_revision: session.state.mods_revision.clone(),
        ..OperationRecord::finished(
            Utc::now(),
            OperationStatus::Succeeded,
            RestartOutcome::Restarted,
        )
    });
    persist_state(session)
}

/// Sets a persistent per-file update policy in the remote deployment
/// state. `pinned_at` is the published hash the policy was set against,
/// matching the client's `policy_set_at` behavior.
pub fn set_config_policy(
    session: &mut Session,
    path: &ConfigPath,
    policy: ConfigUpdatePolicy,
    pinned_at: Option<&ContentHash>,
) -> Result<()> {
    ensure!(
        session.mapper.spec.is_managed_config(path),
        "unsupported server config path: {path}"
    );
    refresh_state(session)?;
    let record = session.state.config.entry(path.clone()).or_default();
    record.policy = policy;
    record.policy_set_at = pinned_at.cloned();
    persist_state(session)
}
