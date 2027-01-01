use std::{
    collections::VecDeque,
    sync::atomic::{AtomicUsize, Ordering},
};

use futures_util::future::BoxFuture;

use super::*;

struct TestHost {
    statuses: Mutex<VecDeque<Result<HostStatus>>>,
    restarts: AtomicUsize,
    fail_restart: bool,
}

impl TestHost {
    fn new(statuses: Vec<Result<HostStatus>>) -> Self {
        Self {
            statuses: Mutex::new(statuses.into()),
            restarts: AtomicUsize::new(0),
            fail_restart: false,
        }
    }
}

impl HostControl for TestHost {
    fn can_restart(&self) -> bool {
        true
    }

    fn restart<'a>(&'a self) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.restarts.fetch_add(1, Ordering::SeqCst);
            if self.fail_restart {
                bail!("restart rejected");
            }
            Ok(())
        })
    }

    fn status<'a>(&'a self) -> BoxFuture<'a, Result<HostStatus>> {
        Box::pin(async move {
            self.statuses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(status(Some(0), false)))
        })
    }

    fn name(&self) -> &'static str {
        "restart fixture"
    }
}

fn status(players: Option<u32>, booting: bool) -> HostStatus {
    HostStatus {
        running: Some(true),
        booting: Some(booting),
        players,
    }
}

/// A server whose last deployment deferred its restart because of players.
fn remote_owing_restart() -> Shared {
    let memory = remote();
    let mut record = OperationRecord::finished(
        Utc::now(),
        OperationStatus::Succeeded,
        RestartOutcome::AwaitingEmpty,
    );
    record.summary.uploaded_files = 1;
    let state = ServerDeploymentState {
        version: state::VERSION,
        operation_seq: 1,
        restart_required: true,
        last_operation: Some(record),
        ..Default::default()
    };
    {
        let mut remote = memory.lock().unwrap();
        remote.put_file(STATE_REMOTE, &state::serialize(&state).unwrap());
        remote.put_file(MOD_DLL_REMOTE, b"deployed mod");
    }
    memory
}

async fn restart(memory: &Shared, host: &dyn HostControl) -> Result<RestartResult> {
    restart_owed(
        open(memory.clone())?,
        host,
        &mut ProgressReporter::silent(SyncOperation::Deploy, &selection(false, false)),
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn an_owed_restart_runs_once_on_an_empty_server() {
    let memory = remote_owing_restart();
    let host = TestHost::new(vec![
        Ok(status(Some(0), false)),
        Ok(status(Some(0), true)),
        Ok(status(Some(0), false)),
    ]);

    let result = restart(&memory, &host).await.unwrap();

    assert_eq!(result.restart, RestartOutcome::Restarted);
    let state = remote_state(&memory);
    assert!(!state.restart_required);
    let record = state.last_operation.unwrap();
    assert_eq!(record.restart, RestartOutcome::Restarted);
    // still the deployment's record, with what it uploaded
    assert_eq!(record.summary.uploaded_files, 1);
    assert_eq!(
        remote_contents(&memory, MOD_DLL_REMOTE),
        Some(b"deployed mod".to_vec())
    );

    assert!(restart(&memory, &host).await.is_err());
    assert_eq!(host.restarts.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn an_owed_restart_is_refused_unless_the_server_is_known_to_be_empty() {
    for (presence, reason) in [
        (Ok(status(Some(1), false)), "1 player is on the server"),
        (Ok(status(Some(3), false)), "3 players are on the server"),
        (Ok(status(None, false)), "didn't say how many players"),
        (
            Err(eyre::eyre!("probe unavailable")),
            "could not check whether anyone is playing",
        ),
    ] {
        let memory = remote_owing_restart();
        let before = memory.lock().unwrap().files.clone();
        let host = TestHost::new(vec![presence]);

        let error = restart(&memory, &host).await.unwrap_err();

        assert!(format!("{error:#}").contains(reason), "{error:#}");
        assert_eq!(host.restarts.load(Ordering::SeqCst), 0);
        assert_eq!(memory.lock().unwrap().files, before);
    }
}

#[tokio::test(start_paused = true)]
async fn an_owed_restart_needs_a_hosting_provider() {
    let memory = remote_owing_restart();
    let host = host::from_settings(&Default::default(), None);

    assert!(restart(&memory, host.as_ref()).await.is_err());
    assert!(remote_state(&memory).restart_required);
}

#[tokio::test(start_paused = true)]
async fn a_restart_that_failed_or_was_not_confirmed_stays_owed() {
    for (fail_restart, expected) in [
        (true, RestartOutcome::Failed),
        (false, RestartOutcome::StartupUnverified),
    ] {
        let memory = remote_owing_restart();
        let mut host = TestHost::new(vec![]);
        host.fail_restart = fail_restart;

        let result = restart(&memory, &host).await.unwrap();

        assert_eq!(result.restart, expected);
        let state = remote_state(&memory);
        assert!(state.restart_required);
        assert_eq!(state.last_operation.unwrap().restart, expected);
    }
}
