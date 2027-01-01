use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use eyre::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{
    paths::{DeployPathBuf, RemotePath},
    remote::RemoteOps,
    spec::DeploymentSpec,
};
use crate::profile::{
    export::{ConfigPath, ContentHash, ModRevision},
    sync::{AppliedFile, ConfigUpdatePolicy},
};

pub const FILE_NAME: &str = ".gale-server-state.json";
pub const VERSION: u32 = 2;
/// Upper bound for the remote state file. Reads are refused past it so a
/// corrupt or hostile file cannot cause an unbounded download.
pub(crate) const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

/// A Gale-owned remote payload file recorded by a completed deployment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedFile {
    pub hash: ContentHash,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationStatus {
    Succeeded,
    /// The operation ran to completion, but part of the selected work
    /// failed, for example a config write that could not be applied.
    /// Per-file records describe exactly what succeeded; the remaining
    /// work stays retryable.
    Partial,
    /// The deployment did not finish cleanly; applied-file records still
    /// reflect exactly what succeeded.
    Failed,
}

/// What happened to the game server process after deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestartOutcome {
    /// No payload change, so no restart was needed.
    NotRequired,
    /// The configured policy leaves the restart to the user.
    AwaitingManual,
    /// Players were present or presence was unknown, so a WhenEmpty restart
    /// was deferred.
    AwaitingEmpty,
    /// A Gale-issued restart was observed, or the user acknowledged one outside Gale.
    Restarted,
    /// A restart was issued but its result could not be verified.
    StartupUnverified,
    /// The restart attempt itself failed.
    Failed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationSummary {
    pub uploaded_files: usize,
    pub uploaded_bytes: u64,
    pub removed_files: usize,
    pub config_writes: usize,
    pub unchanged_files: usize,
}

/// A completed deployment or restart acknowledgment recorded on the server.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationRecord {
    pub id: String,
    /// Gale 1.26 and older can't read a state file without `executor` and
    /// `kind`. Nothing else uses them.
    pub(super) executor: String,
    pub(super) kind: String,
    /// Publication timestamp (`updatedAt`) this operation applied.
    pub publication_revision: Option<DateTime<Utc>>,
    /// The published mod revision the operation targeted.
    pub mods_revision: Option<ModRevision>,
    pub status: OperationStatus,
    pub summary: OperationSummary,
    pub restart: RestartOutcome,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
}

impl OperationRecord {
    /// An operation finishing now, before operation-specific fields.
    pub fn finished(
        started_at: DateTime<Utc>,
        status: OperationStatus,
        restart: RestartOutcome,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            executor: "local".to_owned(),
            kind: "manual".to_owned(),
            publication_revision: None,
            mods_revision: None,
            status,
            summary: OperationSummary::default(),
            restart,
            error: None,
            started_at,
            finished_at: Utc::now(),
        }
    }
}

/// The authoritative record of what a dedicated server's managed content
/// looks like, stored on the server itself at [`FILE_NAME`].
///
/// It is deliberately not a single timestamp: mod and per-file config
/// revisions are tracked independently, as are declined decisions, ownership
/// of deployed payload files, and recent operation results.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerDeploymentState {
    pub version: u32,
    /// Bumped by every completed operation; part of the plan hash so a plan
    /// approved before another operation is detected as stale.
    #[serde(default)]
    pub operation_seq: u64,
    /// The published mod revision whose payload is fully deployed. Only
    /// advances once the whole payload phase succeeded.
    #[serde(default)]
    pub mods_revision: Option<ModRevision>,
    /// Payload files Gale deployed and therefore owns, keyed by deploy path.
    /// Together with mirrored extras these are the only paths a deployment
    /// may remove.
    #[serde(default)]
    pub files: BTreeMap<DeployPathBuf, OwnedFile>,
    /// Per-config application records mirroring the client-side
    /// [`AppliedFile`] semantics: the applied published revision, what Gale
    /// last wrote, the declined revision, and the file's persistent update
    /// policy.
    #[serde(default)]
    pub config: BTreeMap<ConfigPath, AppliedFile>,
    /// Whether deployed payload changes still need a server restart.
    #[serde(default)]
    pub restart_required: bool,
    #[serde(default)]
    pub last_operation: Option<OperationRecord>,
}

/// State plus warnings produced while reading it.
pub struct LoadedState {
    pub state: ServerDeploymentState,
    pub warnings: Vec<String>,
    /// Exact remote bytes, before validation removes out-of-scope entries.
    /// `None` means the state file does not exist.
    pub(super) bytes: Option<Vec<u8>>,
    /// The state came from the backup of an interrupted replacement.
    pub(super) from_backup: bool,
}

/// A transport failure while fetching an authoritative state file. The
/// engine may retry this on a fresh connection; parse and version failures
/// must fail closed instead.
#[derive(Debug, thiserror::Error)]
#[error("remote state read failed for {path}: {source}")]
pub struct StateReadError {
    path: String,
    #[source]
    source: eyre::Report,
}

impl ServerDeploymentState {
    /// Validates the state's authority scope against the deployment spec.
    ///
    /// Payload entries outside [`DeploymentSpec::valid_owned_path`] and
    /// config entries outside the config dirs are dropped rather than
    /// trusted: a tampered state file can narrow Gale's own records but must
    /// never widen deletion authority to arbitrary remote paths.
    fn validate(mut self, spec: &DeploymentSpec, warnings: &mut Vec<String>) -> Result<Self> {
        ensure!(
            self.version == VERSION,
            "unsupported remote deployment state version {}",
            self.version
        );

        self.files.retain(|path, _| {
            let valid = spec.valid_owned_path(path);
            if !valid {
                warnings.push(format!(
                    "remote state entry '{path}' is outside Gale's managed scope and was ignored"
                ));
            }
            valid
        });

        let before_config = self.config.len();
        self.config.retain(|path, _| spec.is_managed_config(path));
        let ignored = before_config - self.config.len();
        if ignored > 0 {
            warnings.push(format!(
                "ignored {ignored} out-of-scope server config record(s); their remote files were left untouched"
            ));
        }

        Ok(self)
    }

    /// Mirrors [`crate::profile::sync::apply`]'s `record_applied`: the file
    /// now holds the published revision on the server.
    pub fn record_applied(&mut self, path: &ConfigPath, hash: &ContentHash) {
        let record = self.config.entry(path.clone()).or_default();
        record.applied = Some(hash.clone());
        record.written = Some(hash.clone());
        record.declined = None;
        record.policy_set_at = None;
    }

    /// Records that the published `hash` of `path` was declined. Declines
    /// are revision-keyed, so a newer publication requires a fresh decision.
    pub fn record_declined(&mut self, path: &ConfigPath, hash: &ContentHash) {
        let record = self.config.entry(path.clone()).or_default();
        if record.declined.as_ref() != Some(hash) {
            record.declined = Some(hash.clone());
            record.policy_set_at = None;
        }
    }

    /// Records that `path`'s published `hash` conflicts with the remote
    /// file and awaits a decision. A persistent policy set while a
    /// conflict is undecided is pinned at the conflicting revision so it
    /// governs future updates rather than the current conflict, matching
    /// `preserve_pending_policy_boundaries` on the client.
    pub fn record_conflict(&mut self, path: &ConfigPath, hash: &ContentHash) {
        let record = self.config.entry(path.clone()).or_default();
        record.declined = None;
        if record.policy != ConfigUpdatePolicy::Ask && record.policy_set_at.is_none() {
            record.policy_set_at = Some(hash.clone());
        }
    }

    /// The published mods on the server, as far as this state tells.
    pub fn deployed_mods(&self) -> Option<DeployedMods> {
        match &self.mods_revision {
            Some(revision) => Some(DeployedMods::Revision {
                revision: revision.clone(),
            }),
            None if self.files.is_empty() => None,
            None => Some(DeployedMods::Incomplete),
        }
    }

    pub fn record_operation(&mut self, record: OperationRecord) {
        self.operation_seq += 1;
        self.last_operation = Some(record);
    }
}

/// Which published mods are on a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeployedMods {
    /// A deployment stopped partway, so the files match no publication.
    Incomplete,
    Revision {
        revision: ModRevision,
    },
}

/// Reads and validates the remote deployment state.
///
/// A malformed state file is an error. Deploying without knowing Gale's
/// ownership could delete foreign files.
pub fn read_state(
    ops: &mut dyn RemoteOps,
    spec: &DeploymentSpec,
    state_remote_path: &RemotePath,
) -> Result<LoadedState> {
    let mut warnings = Vec::new();
    let mut read = |path: &RemotePath| {
        ops.read(path, MAX_STATE_BYTES)
            .map_err(|source| StateReadError {
                path: path.to_string(),
                source,
            })
    };

    let bytes = read(state_remote_path)?;
    // Only a replacement that stopped halfway leaves a backup without the file
    // it belongs to. An empty state would forget which files Gale owns.
    let backup = match bytes {
        Some(_) => None,
        None => read(&state_remote_path.backup())?,
    };
    let from_backup = backup.is_some();

    let state = match bytes.as_ref().or(backup.as_ref()) {
        Some(bytes) => serde_json::from_slice::<ServerDeploymentState>(bytes)
            .context("remote Gale deployment state is invalid")?
            .validate(spec, &mut warnings)?,
        None => ServerDeploymentState {
            version: VERSION,
            ..Default::default()
        },
    };

    Ok(LoadedState {
        state,
        warnings,
        bytes,
        from_backup,
    })
}

/// Serializes the state for persistence. Kept separate from writing so the
/// engine controls the remote write path (atomic tmp+rename).
pub fn serialize(state: &ServerDeploymentState) -> Result<Vec<u8>> {
    serde_json::to_vec_pretty(state).context("failed to serialize deployment state")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::mod_loader::{ModLoader, ModLoaderKind},
        profile::server_sync::{paths::RemotePathBuf, remote::memory::MemoryRemote},
    };

    const STATE_PATH: &str = "/srv/.gale-server-state.json";

    fn spec() -> DeploymentSpec {
        DeploymentSpec::for_loader(&ModLoader {
            package_name: None,
            file_target: None,
            kind: ModLoaderKind::BepInEx {
                extra_subdirs: Vec::new(),
            },
        })
        .unwrap()
    }

    fn remote_path(value: &str) -> RemotePathBuf {
        RemotePathBuf::new(value).unwrap()
    }

    fn read(remote: &mut MemoryRemote) -> Result<LoadedState> {
        read_state(remote, &spec(), &remote_path(STATE_PATH))
    }

    fn deploy(value: &str) -> DeployPathBuf {
        DeployPathBuf::new(value).unwrap()
    }

    fn config_path(value: &str) -> ConfigPath {
        ConfigPath::try_from(value.to_owned()).unwrap()
    }

    fn hash_of(tag: &str) -> ContentHash {
        ContentHash::from_hash(blake3::hash(tag.as_bytes()))
    }

    #[test]
    fn malformed_state_is_an_error() {
        let mut remote = MemoryRemote::new();
        remote.put_file(STATE_PATH, b"{ not json");
        assert!(read(&mut remote).is_err());
    }

    #[test]
    fn oversized_state_is_refused() {
        let mut remote = MemoryRemote::new();
        // Just over the 4 MiB bound; the reader must refuse rather than truncate.
        let mut bytes = serialize(&ServerDeploymentState::default()).unwrap();
        bytes.resize(MAX_STATE_BYTES as usize + 1, b' ');
        serde_json::from_slice::<ServerDeploymentState>(&bytes).unwrap();
        remote.put_file(STATE_PATH, &bytes);
        assert!(
            read(&mut remote)
                .err()
                .unwrap()
                .to_string()
                .contains("read bound")
        );
    }

    #[test]
    fn wrong_version_state_is_an_error() {
        let mut remote = MemoryRemote::new();
        remote.put_file(STATE_PATH, br#"{"version": 3}"#);
        assert!(read(&mut remote).is_err());
    }

    #[test]
    fn out_of_scope_entries_are_dropped_with_warnings() {
        let mut state = ServerDeploymentState {
            version: VERSION,
            ..Default::default()
        };
        // A config-dir path can never be an owned payload file.
        state.files.insert(
            deploy("BepInEx/config/evil.cfg"),
            OwnedFile {
                hash: hash_of("x"),
                size: 1,
            },
        );
        // A payload path can never be a config record.
        state.config.insert(
            config_path("BepInEx/plugins/ModA.dll"),
            AppliedFile::default(),
        );
        state.config.insert(
            config_path("BepInEx/plugins/Mod/translations/en.json"),
            AppliedFile::default(),
        );
        state
            .config
            .insert(config_path("doorstop_config.ini"), AppliedFile::default());
        let supported = config_path("BepInEx/config/mod.cfg");
        state
            .config
            .insert(supported.clone(), AppliedFile::default());
        state.files.insert(
            deploy("BepInEx/plugins/Mod/translations/en.json"),
            OwnedFile {
                hash: hash_of("x"),
                size: 1,
            },
        );

        let mut remote = MemoryRemote::new();
        remote.put_file(STATE_PATH, &serialize(&state).unwrap());
        let loaded = read(&mut remote).unwrap();

        assert_eq!(loaded.state.files.len(), 1);
        assert_eq!(loaded.state.config.len(), 1);
        assert!(loaded.state.config.contains_key(&supported));
        assert_eq!(loaded.warnings.len(), 2);
        assert!(loaded.warnings[1].contains("ignored 3 out-of-scope"));
    }

    #[test]
    fn record_conflict_pins_policy_at_conflicting_revision() {
        let mut state = ServerDeploymentState::default();
        let path = config_path("BepInEx/config/mod.cfg");
        let v1 = hash_of("v1");
        let v2 = hash_of("v2");

        // Establish a persistent policy while a conflict is undecided:
        // the policy is pinned at v1 so it governs later updates, not
        // this one.
        let record = state.config.entry(path.clone()).or_default();
        record.policy = ConfigUpdatePolicy::AlwaysApply;
        state.record_conflict(&path, &v1);

        let record = &state.config[&path];
        assert_eq!(record.policy_set_at, Some(v1.clone()));

        // A new conflicting revision doesn't move the pin.
        state.record_conflict(&path, &v2);
        assert_eq!(state.config[&path].policy_set_at, Some(v1));

        // Resolving clears the pin.
        state.record_applied(&path, &v2);
        assert_eq!(state.config[&path].policy_set_at, None);
        assert_eq!(state.config[&path].declined, None);
    }

    /// Going back to 1.26 must not lock the user out of their server.
    #[test]
    fn operation_records_keep_the_fields_older_versions_require() {
        let record = OperationRecord::finished(
            Utc::now(),
            OperationStatus::Succeeded,
            RestartOutcome::NotRequired,
        );
        let value = serde_json::to_value(record).unwrap();
        assert_eq!(value["executor"], "local");
        assert_eq!(value["kind"], "manual");
    }

    #[test]
    fn operation_record_replaces_previous_and_advances_sequence() {
        let mut state = ServerDeploymentState::default();
        let record = |id: &str| OperationRecord {
            id: id.to_owned(),
            ..OperationRecord::finished(
                Utc::now(),
                OperationStatus::Succeeded,
                RestartOutcome::NotRequired,
            )
        };

        for i in 0..13 {
            state.record_operation(record(&format!("op-{i}")));
        }

        assert_eq!(state.last_operation.as_ref().unwrap().id, "op-12");
        assert_eq!(state.operation_seq, 13);
    }
}
