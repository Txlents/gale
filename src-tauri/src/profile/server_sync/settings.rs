use eyre::{Result, ensure};
use serde::{Deserialize, Serialize};

use super::paths::RemotePathBuf;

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
    #[serde(flatten)]
    pub transport: TransportSettings,
    /// Hosting provider used for restarts and player-presence checks.
    pub host_control: HostSettings,
}

/// Every shape `RemoteServerSettings` has been stored in. Up to 1.26.2 the
/// transport was a group of its own.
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
    use super::{RemoteAuthentication, RemoteProtocol, RemoteServerSettings, TransportSettings};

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
        assert_eq!(value["protocol"], "ftps");

        let parsed: RemoteServerSettings = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.transport.protocol, RemoteProtocol::Ftps);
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
}
