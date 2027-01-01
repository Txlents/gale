use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use eyre::{Context, Result};
use http_cache_reqwest::{CACacheManager, CacheMode, HttpCache, HttpCacheOptions};
use serde::Serialize;
use tauri::{AppHandle, Manager, command};
use tokio_util::task::TaskTracker;
use tracing::{error, info};

use crate::{
    db::{self, Db},
    events::EventBuffer,
    logger,
    prefs::Prefs,
    profile::{
        self, ModManager,
        install::queue::InstallQueue,
        server::{operation::ServerOperations, runtime::ServerRuntime},
        sync,
    },
    thunderstore::{self, Thunderstore},
};

/// Shared application state.
///
/// Code that holds more than one of the locks below must take them in this
/// order, or two threads can wait on each other forever:
///
/// 1. `manager`
/// 2. `thunderstore`
/// 3. `install_queue`
/// 4. `server_runtime`
/// 5. `prefs`
///
/// Skipping a lock is fine; taking an earlier one afterwards is not.
pub struct AppState {
    http: reqwest_middleware::ClientWithMiddleware,
    prefs: Mutex<Prefs>,
    manager: Mutex<ModManager>,
    thunderstore: Mutex<Thunderstore>,
    db: Db,
    install_queue: Arc<InstallQueue>,
    imports: TaskTracker,
    sync_auth: sync::auth::State,
    sync_socket: sync::socket::State,
    event_buffer: EventBuffer,
    is_first_run: bool,
    server_runtime: Mutex<ServerRuntime>,
    server_operations: ServerOperations,
}

impl AppState {
    pub fn lock_prefs(&self) -> MutexGuard<'_, Prefs> {
        self.prefs.lock().unwrap()
    }

    pub fn lock_manager(&self) -> MutexGuard<'_, ModManager> {
        self.manager.lock().unwrap()
    }

    pub fn lock_thunderstore(&self) -> MutexGuard<'_, Thunderstore> {
        self.thunderstore.lock().unwrap()
    }

    pub fn lock_server_runtime(&self) -> MutexGuard<'_, ServerRuntime> {
        self.server_runtime.lock().unwrap()
    }
}

pub fn setup(app: &AppHandle) -> Result<()> {
    let http = create_http_client().context("failed to init http client")?;

    let (db, db_existed) = db::init().context("failed to init database")?;

    let (data, mut prefs, migrated) = db.read()?;

    // a broken credential store must not take the mod manager down with it;
    // the stored session is left alone so a later start can still use it
    let (creds, auth_error) = match db.read_auth() {
        Ok(creds) => (creds, None),
        Err(err) => (None, Some(err)),
    };

    prefs.init(&db, app).context("failed to init prefs")?;

    let manager = profile::setup(data, &prefs, &db, app).context("failed to init profiles")?;
    let thunderstore = Thunderstore::new();

    let state = AppState {
        db,
        http,
        prefs: Mutex::new(prefs),
        manager: Mutex::new(manager),
        thunderstore: Mutex::new(thunderstore),
        sync_auth: sync::auth::State::new(creds),
        sync_socket: sync::socket::State::new(app.to_owned()),
        install_queue: InstallQueue::new(app.to_owned()),
        imports: TaskTracker::new(),
        event_buffer: EventBuffer::new(app.to_owned()),
        is_first_run: !db_existed && !migrated,
        server_runtime: Mutex::new(ServerRuntime::default()),
        server_operations: ServerOperations::default(),
    };

    app.manage(state);

    if let Some(err) = auth_error {
        logger::log_webview_err("Failed to restore your profile sync sign-in", err, app);
    }

    thunderstore::start(app);

    let manager = app.lock_manager();
    manager.active_game().update_window_title(app).ok();
    app.sync_socket().subscribe(manager.active_profile());

    Ok(())
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Gale's HTTP client without the response cache.
pub(crate) fn base_http_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("Kesomannen-Gale/", env!("CARGO_PKG_VERSION")))
        // without these, a stalled connection would hang the request (and thus the
        // install queue) indefinitely, instead of failing so that we can retry it
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
}

fn create_http_client() -> Result<reqwest_middleware::ClientWithMiddleware> {
    let base = base_http_client()?;

    let http = reqwest_middleware::ClientBuilder::new(base)
        .with(create_http_cache())
        .build();

    Ok(http)
}

const MAX_HTTP_CACHE_SIZE: u64 = 1024 * 1024 * 100; // 100 MB

fn create_http_cache() -> http_cache_reqwest::Cache<CACacheManager> {
    let cache_path = crate::util::path::default_app_cache_dir().join("http");

    let size = crate::util::fs::directory_size(&cache_path);

    if size > MAX_HTTP_CACHE_SIZE {
        info!(
            size,
            max_size = MAX_HTTP_CACHE_SIZE,
            path = %cache_path.display(),
            "removing http cache because it exceeds the maximum size"
        );
        if let Err(err) = cacache::clear_sync(&cache_path) {
            error!(?err, "failed to clear http cache");
        }
    }

    http_cache_reqwest::Cache(HttpCache {
        mode: CacheMode::NoStore,
        manager: CACacheManager::new(cache_path, true),
        options: HttpCacheOptions::default(),
    })
}

pub trait ManagerExt<R> {
    fn app_state(&self) -> &AppState;

    fn http(&self) -> &reqwest_middleware::ClientWithMiddleware {
        &self.app_state().http
    }

    fn lock_prefs(&self) -> MutexGuard<'_, Prefs> {
        self.app_state().lock_prefs()
    }

    fn lock_manager(&self) -> MutexGuard<'_, ModManager> {
        self.app_state().lock_manager()
    }

    fn lock_thunderstore(&self) -> MutexGuard<'_, Thunderstore> {
        self.app_state().lock_thunderstore()
    }
    fn lock_server_runtime(&self) -> MutexGuard<'_, ServerRuntime> {
        self.app_state().lock_server_runtime()
    }

    fn db(&self) -> &Db {
        &self.app_state().db
    }

    fn install_queue(&self) -> &InstallQueue {
        &self.app_state().install_queue
    }

    /// Tracks imports that have changed a profile but not yet committed or
    /// rolled back, so exiting can wait for them.
    fn imports(&self) -> &TaskTracker {
        &self.app_state().imports
    }

    fn server_operations(&self) -> &ServerOperations {
        &self.app_state().server_operations
    }

    fn sync_auth(&self) -> &sync::auth::State {
        &self.app_state().sync_auth
    }

    fn sync_socket(&self) -> &sync::socket::State {
        &self.app_state().sync_socket
    }

    fn event_buffer(&self) -> &EventBuffer {
        &self.app_state().event_buffer
    }

    fn emit_buffered(&self, event: impl Into<String>, content: &impl Serialize) {
        self.event_buffer().emit(event, content);
    }
}

impl<T, R> ManagerExt<R> for T
where
    T: tauri::Manager<R>,
    R: tauri::Runtime,
{
    fn app_state(&self) -> &AppState {
        self.state::<AppState>().inner()
    }
}

#[cfg(all(test, windows))]
mod security_tests;

#[command]
pub fn is_first_run(app: AppHandle) -> bool {
    app.app_state().is_first_run
}
