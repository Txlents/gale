//! An open remote session and the authoritative deployment state it
//! reads and persists.

use std::collections::BTreeSet;

use eyre::{Context, Result, bail, ensure};
use tracing::{info, warn};

use super::{
    execute::{ensure_remote_parents, replace_remote, with_retry},
    layout::{RemoteMapper, detect_host_managed, detect_layout},
};
use crate::profile::server_sync::{
    paths::RemotePathBuf,
    plan::RemoteLayout,
    remote::RemoteOps,
    spec::DeploymentSpec,
    state::{self, LoadedState, ServerDeploymentState},
};

/// An open remote session: connection, path mapping, layout, and the
/// authoritative deployment state.
pub struct Session {
    pub ops: Box<dyn RemoteOps>,
    pub(super) mapper: RemoteMapper,
    pub layout: RemoteLayout,
    pub host_managed: bool,
    pub state: ServerDeploymentState,
    /// The `operation_seq` the in-memory `state` was loaded with. Writing
    /// is refused when the remote sequence has moved past it, because a
    /// stale writer must never overwrite newer deployment state.
    pub(super) base_seq: u64,
    pub warnings: Vec<String>,
}

/// Opens a session and reads the deployment state, for callers that report
/// the server's status.
pub fn open_session(
    ops: Box<dyn RemoteOps>,
    spec: &DeploymentSpec,
    base: RemotePathBuf,
) -> Result<Session> {
    let mut session = connect_session(ops, spec, base)?;
    refresh_state(&mut session)?;

    info!(
        layout = ?session.layout,
        host_managed = session.host_managed,
        state_files = session.state.files.len(),
        "opened remote deployment session"
    );
    Ok(session)
}

/// Opens a session without reading the deployment state, for operations that
/// call [`refresh_state`] themselves.
pub fn connect_session(
    mut ops: Box<dyn RemoteOps>,
    spec: &DeploymentSpec,
    base: RemotePathBuf,
) -> Result<Session> {
    ensure!(
        ops.is_dir(&base)
            .context("failed to check remote directory")?,
        "remote server directory '{base}' does not exist or is not a directory"
    );

    let layout = detect_layout(ops.as_mut(), spec, &base)?;
    Ok(Session {
        ops,
        mapper: RemoteMapper {
            spec: spec.clone(),
            base,
            layout,
        },
        layout,
        host_managed: layout == RemoteLayout::MirrorRoot,
        state: ServerDeploymentState::default(),
        base_seq: 0,
        warnings: Vec::new(),
    })
}

/// Reads the authoritative deployment state from the remote and the
/// loader ownership that depends on it. Operations call this first, so
/// planning, policy updates, and the persistence sequence guard all work on
/// fresh state.
pub(super) fn refresh_state(session: &mut Session) -> Result<()> {
    let LoadedState {
        state, warnings, ..
    } = read_authoritative_state(session.ops.as_mut(), &session.mapper)?;
    // The probe follows the state read on the same connection, which a
    // host may close after that transfer. It is read-only, so retry it.
    session.host_managed = with_retry(session, |session| {
        detect_host_managed(session.ops.as_mut(), &session.mapper, &state)
    })?;
    session.base_seq = state.operation_seq;
    session.state = state;
    for warning in warnings {
        if !session.warnings.contains(&warning) {
            session.warnings.push(warning);
        }
    }
    Ok(())
}

/// A state read is read-only, so an interrupted MLST/RETR can be repeated
/// on a new control connection. The sequence guard still runs on the bytes
/// returned by the successful read before any state write.
fn read_authoritative_state(ops: &mut dyn RemoteOps, mapper: &RemoteMapper) -> Result<LoadedState> {
    let read = |ops: &mut dyn RemoteOps| {
        state::read_state(
            ops,
            &mapper.spec,
            &mapper.remote_path(&mapper.spec.state_path),
        )
    };
    match read(ops) {
        Ok(loaded) => Ok(loaded),
        Err(error) if error.downcast_ref::<state::StateReadError>().is_none() => Err(error),
        Err(first) => {
            warn!(error = %first, "authoritative state read failed; reconnecting before retry");
            ops.reconnect().with_context(|| {
                format!("failed to reconnect after authoritative state read: {first}")
            })?;
            read(ops).with_context(|| {
                format!("authoritative state read failed after reconnect; first error: {first}")
            })
        }
    }
}

/// Writes the deployment state through a temporary file + rename.
///
/// Before writing, this re-reads the remote state's `operation_seq`: it
/// must still equal the sequence this session loaded. A diverged sequence
/// means something else deployed in the meantime. This session's stale view
/// must never overwrite it, so the write fails closed instead.
///
/// The temporary file is verified byte-for-byte on a fresh connection
/// before it may replace the target, and the target is verified again
/// on a fresh connection after replacement. A truncated or refused
/// transfer can never silently become the authoritative state.
pub(super) fn persist_state(session: &mut Session) -> Result<()> {
    let target = session.mapper.remote_path(&session.mapper.spec.state_path);
    let remote = read_authoritative_state(session.ops.as_mut(), &session.mapper)
        .context("failed to verify remote deployment state before writing")?;
    ensure!(
        remote.state.operation_seq == session.base_seq,
        "the remote deployment state changed during this operation; refusing to overwrite newer state"
    );

    let bytes = state::serialize(&session.state)?;
    // Keep the sequence check above even when there is nothing to write.
    // Compare raw bytes so validation cannot conceal records needing cleanup.
    if remote.bytes.as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }

    let state_path = session.mapper.spec.state_path.clone();
    ensure_remote_parents(session, &state_path, &mut BTreeSet::new())
        .context("failed to create remote state directory")?;

    let temporary = target.with_suffix(".tmp");
    with_retry(session, |session| {
        session.ops.write(&temporary, &bytes)?;
        session
            .ops
            .reconnect()
            .context("failed to reconnect before verifying temporary deployment state")?;
        match session.ops.read(&temporary, state::MAX_STATE_BYTES)? {
            Some(actual) if actual == bytes => {}
            Some(_) => {
                bail!(
                    "temporary remote deployment state at {temporary} does not read back as written"
                );
            }
            None => {
                bail!(
                    "temporary remote deployment state was written to {temporary} but cannot be read back"
                );
            }
        }
        Ok(())
    })
    .context("failed to write remote deployment state")?;
    replace_remote(session.ops.as_mut(), &temporary, &target).context(
        "failed to replace remote deployment state; remote filesystem may need reconciliation",
    )?;

    // The state file is authoritative for every later operation, so a
    // deployment only succeeds once its persistence is verified: the
    // temporary file must read back byte-identical on a fresh connection
    // before it may replace the target, and the target is verified again
    // on a fresh connection after replacement. A host that cannot return
    // it would silently lose ownership records, config policies, and the
    // operation sequence on the next session. Report that failure
    // here, not after a subsequent deploy has already trusted it.
    session
        .ops
        .reconnect()
        .context("failed to reconnect before verifying remote deployment state")?;
    let verified = with_retry(session, |session| {
        session.ops.read(&target, state::MAX_STATE_BYTES)
    })
    .context("could not verify the written deployment state")?;
    match verified {
        Some(actual) if actual == bytes => {}
        Some(_) => {
            bail!(
                "remote deployment state at {target} does not read back as written; \
             refusing to treat the deployment state as durable"
            );
        }
        None => {
            bail!(
                "remote deployment state was written to {target} but cannot be read back; \
             refusing to treat the deployment state as durable"
            );
        }
    }

    if remote.from_backup {
        session
            .ops
            .delete_file(&target.backup())
            .context("failed to remove the backup of the remote deployment state")?;
    }

    session.base_seq = session.state.operation_seq;
    Ok(())
}
