//! One change to a dedicated server at a time, and closing Gale during it.

use std::sync::{Mutex, MutexGuard};

use eyre::{Result, bail};
use tauri::{AppHandle, Manager, Window};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tracing::info;

use crate::state::ManagerExt;

const MAIN_WINDOW: &str = "main";

/// Tracks the operation that is changing a server, if any. Two at once would
/// overwrite each other's files and ownership records.
#[derive(Default)]
pub struct ServerOperations(Mutex<Activity>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Activity {
    #[default]
    Idle,
    Running,
    /// The user closed the window. Gale quits when the operation is done.
    RunningInBackground,
}

/// Marks an operation as running until dropped, also when its task is
/// cancelled or panics.
struct Running<'a>(&'a ServerOperations);

impl Running<'_> {
    /// Ends the operation. Returns whether it was running in the background.
    fn end(self) -> bool {
        let in_background = self.0.finish();
        // it already ended, and another operation may have begun since
        std::mem::forget(self);
        in_background
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

impl ServerOperations {
    fn activity(&self) -> MutexGuard<'_, Activity> {
        self.0.lock().unwrap()
    }

    fn begin(&self) -> Result<Running<'_>> {
        let mut activity = self.activity();
        if *activity != Activity::Idle {
            bail!("Gale is already changing a server; wait for it to finish");
        }
        *activity = Activity::Running;
        Ok(Running(self))
    }

    /// Ends the operation. Returns whether it was running in the background.
    fn finish(&self) -> bool {
        std::mem::take(&mut *self.activity()) == Activity::RunningInBackground
    }

    fn is_running(&self) -> bool {
        *self.activity() == Activity::Running
    }
}

/// Runs an operation that changes a server, refusing to start while another
/// one runs. `needs_attention` says whether a completed operation left
/// something the user should see before Gale quits in the background.
pub(crate) async fn run<T>(
    app: &AppHandle,
    needs_attention: impl FnOnce(&T) -> bool,
    operation: impl Future<Output = Result<T>>,
) -> Result<T> {
    let running = app.server_operations().begin()?;
    let result = operation.await;

    if running.end() {
        if result.as_ref().is_ok_and(|value| !needs_attention(value)) {
            info!("server operation finished in the background, exiting");
            app.exit(0);
        } else {
            info!("server operation needs attention, reopening the window");
            show_window(app);
        }
    }
    result
}

/// Asks what to do when the window closes during an operation. Returns whether
/// the window has to stay open for now.
pub(crate) fn intercept_close(window: &Window) -> bool {
    let app = window.app_handle();
    if window.label() != MAIN_WINDOW || !app.server_operations().is_running() {
        return false;
    }

    let handle = app.clone();
    app.dialog()
        .message("Gale is still working on your server.")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Finish in background".to_owned(),
            "Keep open".to_owned(),
        ))
        .show(move |finish_in_background| {
            if finish_in_background {
                continue_in_background(&handle);
            }
        });
    true
}

/// Hides the window until the operation is done. Does nothing if it finished
/// while the dialog was open, so its result stays visible.
fn continue_in_background(app: &AppHandle) {
    // held while hiding, so an operation that finishes now shows the window
    // after this hides it and not before
    let mut activity = app.server_operations().activity();
    if *activity == Activity::Running
        && let Some(window) = app.get_webview_window(MAIN_WINDOW)
        && window.hide().is_ok()
    {
        *activity = Activity::RunningInBackground;
    }
}

/// Brings Gale back when the user opens it again during a background operation.
pub(crate) fn bring_back(app: &AppHandle) {
    let mut activity = app.server_operations().activity();
    if *activity == Activity::RunningInBackground {
        *activity = Activity::Running;
        show_window(app);
    }
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        window.show().ok();
        window.set_focus().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_operation_runs_at_a_time() {
        let operations = ServerOperations::default();
        let first = operations.begin().unwrap();
        assert!(operations.begin().is_err());

        drop(first);
        assert!(operations.begin().is_ok());
    }

    #[test]
    fn finishing_reports_whether_the_window_was_closed() {
        let operations = ServerOperations::default();
        assert!(!operations.begin().unwrap().end());

        let running = operations.begin().unwrap();
        *operations.activity() = Activity::RunningInBackground;
        assert!(running.end());
        assert!(!operations.is_running());
    }
}
