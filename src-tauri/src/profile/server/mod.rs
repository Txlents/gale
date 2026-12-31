use eyre::{Result, ensure};
use tauri::AppHandle;

use crate::state::ManagerExt;

pub mod commands;

pub(crate) mod args;
pub(crate) mod config;
pub(crate) mod dedicated;
pub(crate) mod local;
pub(crate) mod runtime;
pub(crate) mod secrets;
pub(crate) mod settings_store;

/// Refuses to change a profile that a running dedicated server loads its
/// mods from.
///
/// Call this while holding the manager lock, and keep holding it through the
/// change. `launch_dedicated_server` registers the server under that same
/// lock, so a launch cannot slip in between the check and the write.
pub(crate) fn ensure_profile_unlocked(app: &AppHandle, profile_id: i64) -> Result<()> {
    let runtime = app.lock_server_runtime();

    ensure!(
        !runtime.is_profile_locked(profile_id),
        "this profile is currently in use by a dedicated server"
    );

    Ok(())
}

pub(crate) fn ensure_no_pending_installs(app: &AppHandle) -> Result<()> {
    ensure!(
        app.install_queue().lock().is_idle(),
        "please wait for mod installations to finish before using the server"
    );

    Ok(())
}

pub(crate) fn active_profile_id(app: &AppHandle) -> i64 {
    app.lock_manager().active_profile().id
}
