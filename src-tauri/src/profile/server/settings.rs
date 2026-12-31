use eyre::{Result, ensure};
use serde::{Deserialize, Serialize};

use super::paths::RemotePathBuf;
use crate::profile::export::ModRevision;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ServerLocation {
    #[default]
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RemoteAuthentication {
    #[default]
    Password,
    PrivateKey,
    Agent,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RemoteProtocol {
    #[default]
    Sftp,
    Ftp,
    Ftps,
}

/// What may happen to the game server process after files are deployed.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RestartPolicy {
    /// Deploy files only; a restart is reported as required but never done.
    #[default]
    Manual,
    /// Restart immediately after a successful deployment.
    Immediate,
    /// Restart only when the server reports zero players. Requires a host
    /// provider that can report player presence; otherwise blocked.
    WhenEmpty,
}

/// Choices made next to the Deploy button, remembered per profile.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncDialogPreferences {
    pub restart_policy: RestartPolicy,
}

/// Hosting provider integration used for restart and presence checks.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HostProvider {
    /// No provider integration: restarts stay manual.
    #[default]
    None,
    /// DatHost game-server API (https://dathost.net/api/0.1).
    DatHost,
}

/// Hosting-provider configuration used for restart/presence operations.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HostSettings {
    pub provider: HostProvider,
    /// DatHost game-server id.
    pub dat_host_server_id: String,
    /// DatHost API account name (email). The password is kept in the keyring.
    pub dat_host_username: String,
}

/// Server settings stored by a profile.
///
/// `local` and `remote` are kept separate because they describe unrelated
/// operations: local settings drive launching a server on this machine, while
/// remote settings drive deploying the profile over FTP/SFTP. Both are
/// remembered when switching `location` back and forth.
///
/// The local fields are flattened into this struct when serialized.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileServerSettings {
    #[serde(default)]
    pub location: ServerLocation,

    #[serde(flatten)]
    pub local: LocalServerSettings,

    #[serde(default)]
    pub remote: RemoteServerSettings,

    /// Saved only in this client's profile database; never in publications.
    #[serde(default)]
    pub sync_dialog: SyncDialogPreferences,

    /// The published mods the remote server was last seen running, from the
    /// last deployment or status check.
    #[serde(default)]
    pub deployed_mods: Option<ModRevision>,
}

/// Settings used when launching a dedicated server on this machine.
///
/// The game's launch-arg builder decides which fields it uses; not every
/// field is meaningful for every game. Defaults are intentionally neutral.
/// The frontend builds initial values with real game context, like the
/// default port and game name, instead of relying on a `Default` impl.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LocalServerSettings {
    /// Advertised server name. Valheim: `-name`.
    pub server_name: String,
    /// World save to load. Valheim-specific.
    pub world: String,
    /// UDP port the server listens on.
    pub port: u16,
    /// Whether the server is publicly listed. Valheim: `-public`.
    pub public_server: bool,
    /// Valheim-specific: enables crossplay backend.
    pub crossplay: bool,
    /// Extra raw arguments appended to the launch command.
    pub extra_args: String,
}

/// How Gale reaches a remote server's files.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct TransportSettings {
    pub protocol: RemoteProtocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Directory on the remote server the profile is deployed into. Kept as a
    /// string since it is user-facing input; parse into a [`RemotePathBuf`]
    /// with [`Self::server_directory`] before use.
    pub server_directory: String,
    pub authentication: RemoteAuthentication,
    /// Local filesystem path to the SSH private key.
    pub private_key_path: String,
    /// SHA-256 fingerprint of an SFTP host key the user has trusted.
    pub trusted_host_key: Option<String>,
    /// SHA-256 fingerprint of an FTPS certificate the user has pinned. Unlike
    /// hostname-wide trust this only accepts the exact certificate seen at
    /// trust time, so subsequent arbitrary certificates are rejected.
    pub trusted_certificate: Option<String>,
}

/// Settings for deploying a profile to a remote server.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "RemoteSettingsRepr", rename_all = "camelCase")]
pub struct RemoteServerSettings {
    pub transport: TransportSettings,
    /// Hosting provider used for restarts and player-presence checks.
    pub host_control: HostSettings,
}

/// Every shape `RemoteServerSettings` has been stored in. Settings saved
/// before the fields were grouped are flat.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RemoteSettingsRepr {
    transport: Option<TransportSettings>,
    host_control: HostSettings,
    #[serde(flatten)]
    flat_transport: TransportSettings,
}

impl From<RemoteSettingsRepr> for RemoteServerSettings {
    fn from(repr: RemoteSettingsRepr) -> Self {
        Self {
            transport: repr.transport.unwrap_or(repr.flat_transport),
            host_control: repr.host_control,
        }
    }
}

impl ProfileServerSettings {
    /// The kind of validation that matters for the next operation, based on
    /// `location`.
    pub fn validate(&self) -> Result<()> {
        match self.location {
            ServerLocation::Local => self.local.validate(),
            ServerLocation::Remote => self.remote.validate(),
        }
    }
}

impl LocalServerSettings {
    /// Game-independent checks. Game-specific rules (e.g. Valheim's password
    /// policy) are enforced by the launch-arg builder.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.server_name.trim().is_empty(),
            "server name cannot be empty"
        );
        ensure!(self.port != 0, "server port cannot be 0");

        if !self.extra_args.is_empty() {
            ensure!(
                !self.extra_args.trim().is_empty(),
                "additional launch arguments cannot be only whitespace"
            );
        }

        Ok(())
    }
}

impl TransportSettings {
    /// The checks a file-transfer connection needs: reachable host,
    /// credentials to authenticate with, and a valid remote directory.
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.host.trim().is_empty(), "remote host cannot be empty");
        ensure!(self.port != 0, "remote port cannot be 0");
        ensure!(
            !self.username.trim().is_empty(),
            "remote username cannot be empty"
        );

        self.server_directory()?;

        if self.protocol == RemoteProtocol::Sftp
            && self.authentication == RemoteAuthentication::PrivateKey
        {
            ensure!(
                !self.private_key_path.trim().is_empty(),
                "SSH private key file is required"
            );
        }

        Ok(())
    }

    /// Parses `server_directory` into a validated remote path.
    pub fn server_directory(&self) -> Result<RemotePathBuf> {
        RemotePathBuf::new(self.server_directory.trim())
            .map_err(|_| eyre::eyre!("remote server directory is not a valid remote path"))
    }

    /// A normalized "protocol://host:port/directory" identity string.
    /// The plan hash binds an approval to it, so a settings change that
    /// retargets the server invalidates pending approvals.
    pub fn describe_target(&self) -> String {
        let protocol = match self.protocol {
            RemoteProtocol::Sftp => "sftp",
            RemoteProtocol::Ftp => "ftp",
            RemoteProtocol::Ftps => "ftps",
        };
        format!(
            "{protocol}://{}:{}{}",
            self.host.trim().to_lowercase(),
            self.port,
            self.server_directory.trim()
        )
    }
}

impl HostSettings {
    /// Validates the hosting-provider settings that restarts and presence
    /// checks use.
    pub fn validate(&self) -> Result<()> {
        if self.provider == HostProvider::DatHost {
            ensure!(
                !self.dat_host_server_id.trim().is_empty(),
                "DatHost server id is required"
            );
            ensure!(
                !self.dat_host_username.trim().is_empty(),
                "DatHost account email is required"
            );
        }

        Ok(())
    }
}

impl RemoteServerSettings {
    /// Validates the whole configuration. Connection tests validate
    /// [`Self::transport`] alone, so file transfer can be tested before the
    /// host provider is set up.
    pub fn validate(&self) -> Result<()> {
        self.transport.validate()?;
        self.host_control.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LocalServerSettings, ProfileServerSettings, RemoteAuthentication, RemoteProtocol,
        RemoteServerSettings, ServerLocation, TransportSettings,
    };

    #[test]
    fn broken_transport_settings_are_rejected() {
        let base = TransportSettings {
            host: "ftp.example.com".into(),
            port: 21,
            username: "u".into(),
            server_directory: "/".into(),
            ..Default::default()
        };
        assert!(base.validate().is_ok());

        for broken in [
            TransportSettings {
                host: "  ".into(),
                ..base.clone()
            },
            TransportSettings {
                port: 0,
                ..base.clone()
            },
            TransportSettings {
                username: String::new(),
                ..base.clone()
            },
            TransportSettings {
                server_directory: "/srv/../escape".into(),
                ..base.clone()
            },
            TransportSettings {
                protocol: RemoteProtocol::Sftp,
                authentication: RemoteAuthentication::PrivateKey,
                private_key_path: String::new(),
                ..base.clone()
            },
        ] {
            assert!(broken.validate().is_err());
        }
    }

    #[test]
    fn deserializes_flat_settings() {
        let value = serde_json::json!({
            "location": "remote",
            "serverName": "My Server",
            "world": "Dedicated",
            "port": 2456,
            "publicServer": true,
            "crossplay": false,
            "extraArgs": "-savedir /data",
            "remote": {
                "protocol": "sftp",
                "host": "example.com",
                "port": 22,
                "username": "u",
                "serverDirectory": "/srv/valheim"
            }
        });

        let settings: ProfileServerSettings = serde_json::from_value(value).unwrap();

        assert_eq!(settings.location, ServerLocation::Remote);
        assert_eq!(settings.local.server_name, "My Server");
        assert_eq!(settings.local.port, 2456);
        assert_eq!(settings.remote.transport.host, "example.com");
        assert_eq!(settings.sync_dialog, Default::default());
    }

    /// `"ftps"` is a distinct protocol on the wire: it must not collapse
    /// into `ftp` when settings round-trip, or a strict-TLS selection
    /// would silently gain plaintext fallback.
    #[test]
    fn ftps_round_trips_as_a_distinct_protocol() {
        let settings = RemoteServerSettings {
            transport: TransportSettings {
                protocol: RemoteProtocol::Ftps,
                ..Default::default()
            },
            ..Default::default()
        };

        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["transport"]["protocol"], "ftps");

        let parsed: RemoteServerSettings = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.transport.protocol, RemoteProtocol::Ftps);
    }

    #[test]
    fn tolerates_partial_payloads() {
        let settings: ProfileServerSettings =
            serde_json::from_str(r#"{"location":"remote","remote":{"host":"h"}}"#).unwrap();

        assert_eq!(settings.location, ServerLocation::Remote);
        assert_eq!(settings.local.port, 0);
        assert_eq!(settings.remote.transport.protocol, RemoteProtocol::Sftp);
    }

    /// Settings saved for the Worker, in either shape it was stored in, keep
    /// the connection and the host provider and drop the rest.
    #[test]
    fn settings_saved_for_the_worker_stay_readable() {
        let connection = serde_json::json!({
            "protocol": "ftp",
            "host": "example.com",
            "port": 21,
            "username": "u",
            "serverDirectory": "/srv",
        });
        let host_control = serde_json::json!({ "provider": "datHost", "datHostServerId": "s" });

        let mut flat = connection.clone();
        flat["syncMode"] = "worker".into();
        flat["worker"] = serde_json::json!({
            "address": "http://127.0.0.1:8472",
            "hosted": true,
            "autoDeployMods": true
        });
        flat["restartPolicy"] = "whenEmpty".into();
        flat["hostControl"] = host_control.clone();

        let grouped = serde_json::json!({
            "transport": connection,
            "executor": { "mode": "hostedWorker", "workerAddress": "http://127.0.0.1:8472" },
            "automation": { "autoDeployMods": true, "restartPolicy": "whenEmpty" },
            "hostControl": host_control,
        });

        for stored in [flat, grouped] {
            let settings: RemoteServerSettings = serde_json::from_value(stored).unwrap();
            assert_eq!(settings.transport.protocol, RemoteProtocol::Ftp);
            assert_eq!(settings.transport.host, "example.com");
            assert_eq!(settings.transport.server_directory, "/srv");
            assert_eq!(settings.host_control.dat_host_server_id, "s");
        }
    }

    #[test]
    fn serializes_to_flat_shape() {
        let settings = ProfileServerSettings {
            location: ServerLocation::Local,
            local: LocalServerSettings {
                server_name: "Name".into(),
                port: 2456,
                ..Default::default()
            },
            remote: RemoteServerSettings::default(),
            ..Default::default()
        };

        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["serverName"], "Name");
        assert_eq!(value["port"], 2456);
        assert!(value.get("local").is_none());
    }
}
