use eyre::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::profile::server_sync::{
    client_only::ClientModChoices,
    settings::{RemoteServerSettings, SyncDialogPreferences},
    state::DeployedMods,
};

const MIN_PASSWORD_LENGTH: usize = 5;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ServerLocation {
    #[default]
    Local,
    Remote,
}

/// Server settings stored by a profile.
///
/// `local` and `remote` are kept separate because they describe unrelated
/// operations: local settings drive launching a server on this machine, while
/// remote settings drive deploying the profile over FTP/SFTP. Both are
/// remembered when switching `location` back and forth.
///
/// `location`, `local` and `remote` are stored the way upstream Gale stores
/// them, because both apps open the same database.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "ProfileServerSettingsRepr", rename_all = "camelCase")]
pub struct ProfileServerSettings {
    pub location: ServerLocation,
    pub local: LocalServerSettings,
    pub remote: RemoteServerSettings,

    /// Saved only in this client's profile database; never in publications.
    pub sync_dialog: SyncDialogPreferences,

    /// The published mods the remote server was last seen running, from the
    /// last deployment or status check.
    pub deployed_mods: Option<DeployedMods>,

    /// Whether to deploy a client-only mod, for the mods the user chose
    /// differently. Like `sync_dialog`, never published.
    pub client_mods: ClientModChoices,
}

/// Every shape `ProfileServerSettings` has been stored in. Up to 1.26.2 the
/// local settings were top-level fields.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ProfileServerSettingsRepr {
    location: ServerLocation,
    local: Option<LocalServerSettings>,
    remote: RemoteServerSettings,
    sync_dialog: SyncDialogPreferences,
    deployed_mods: Option<DeployedMods>,
    client_mods: ClientModChoices,
    #[serde(flatten)]
    flat_local: FlatLocalSettings,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FlatLocalSettings {
    server_name: String,
    world: String,
    port: u16,
    public_server: bool,
    crossplay: bool,
    extra_args: String,
}

impl From<ProfileServerSettingsRepr> for ProfileServerSettings {
    fn from(repr: ProfileServerSettingsRepr) -> Self {
        Self {
            location: repr.location,
            local: repr.local.unwrap_or_else(|| repr.flat_local.into()),
            remote: repr.remote,
            sync_dialog: repr.sync_dialog,
            deployed_mods: repr.deployed_mods,
            client_mods: repr.client_mods,
        }
    }
}

impl From<FlatLocalSettings> for LocalServerSettings {
    fn from(flat: FlatLocalSettings) -> Self {
        Self {
            game: GameServerSettings::Valheim {
                server_name: flat.server_name,
                world: flat.world,
                port: flat.port,
                public_server: flat.public_server,
                crossplay: flat.crossplay,
            },
            extra_args: flat.extra_args,
        }
    }
}

/// Settings used when launching a dedicated server on this machine.
///
/// The defaults are empty on purpose. The frontend builds initial values
/// with real game context, like the default port and game name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerSettings {
    pub game: GameServerSettings,
    /// Extra raw arguments appended to the launch command.
    pub extra_args: String,
}

impl Default for LocalServerSettings {
    fn default() -> Self {
        FlatLocalSettings::default().into()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GameServerSettings {
    Valheim {
        server_name: String,
        world: String,
        port: u16,
        public_server: bool,
        crossplay: bool,
    },
}

impl ProfileServerSettings {
    /// Checks the settings that the next operation uses, based on `location`.
    pub fn validate(&self) -> Result<()> {
        match self.location {
            ServerLocation::Local => self.local.validate_fields(),
            ServerLocation::Remote => self.remote.validate(),
        }
    }
}

impl LocalServerSettings {
    pub fn game_slug(&self) -> &'static str {
        match self.game {
            GameServerSettings::Valheim { .. } => "valheim",
        }
    }

    /// Everything that can be checked without the server password, which the
    /// user may choose to type for each launch instead of saving it.
    fn validate_fields(&self) -> Result<()> {
        match &self.game {
            GameServerSettings::Valheim {
                server_name,
                world,
                port,
                ..
            } => {
                ensure!(
                    !server_name.trim().is_empty(),
                    "server name cannot be empty"
                );
                ensure!(!world.trim().is_empty(), "world name cannot be empty");
                ensure!(*port != 0, "server port cannot be 0");
            }
        }

        Ok(())
    }

    pub fn validate(&self, password: Option<&str>) -> Result<()> {
        self.validate_fields()?;

        match &self.game {
            GameServerSettings::Valheim {
                world,
                public_server: true,
                ..
            } => {
                let password = password.unwrap_or_default();
                ensure!(
                    password.encode_utf16().count() >= MIN_PASSWORD_LENGTH,
                    "server password must contain at least {MIN_PASSWORD_LENGTH} characters"
                );
                ensure!(
                    !world.contains(password),
                    "server password cannot be contained in the world name"
                );
            }
            GameServerSettings::Valheim { .. } => (),
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::profile::{
        ModKey,
        server_sync::settings::{HostProvider, RemoteProtocol, RestartPolicy},
    };

    /// What 1.26.2 wrote: local fields at the top level, transport grouped,
    /// and settings for the Worker.
    fn stored_by_1_26_2() -> serde_json::Value {
        json!({
            "location": "remote",
            "serverName": "My Server",
            "world": "Dedicated",
            "port": 2456,
            "publicServer": true,
            "crossplay": false,
            "extraArgs": "-savedir /data",
            "remote": {
                "transport": {
                    "protocol": "ftps",
                    "host": "example.com",
                    "port": 21,
                    "username": "u",
                    "serverDirectory": "/srv/valheim",
                    "authentication": "password",
                    "privateKeyPath": "",
                    "trustedHostKey": null,
                    "trustedCertificate": "abc"
                },
                "hostControl": {
                    "provider": "datHost",
                    "datHostServerId": "id",
                    "datHostUsername": "user@example.com"
                },
                "worker": { "enabled": true }
            },
            "syncDialog": { "syncMode": "automatic", "restartPolicy": "whenEmpty" }
        })
    }

    #[test]
    fn keeps_settings_saved_before_local_settings_were_grouped() {
        let settings: ProfileServerSettings = serde_json::from_value(stored_by_1_26_2()).unwrap();

        assert_eq!(settings.location, ServerLocation::Remote);
        let GameServerSettings::Valheim {
            server_name,
            world,
            port,
            public_server,
            crossplay,
        } = settings.local.game;
        assert_eq!((&*server_name, &*world), ("My Server", "Dedicated"));
        assert_eq!((port, public_server, crossplay), (2456, true, false));
        assert_eq!(settings.local.extra_args, "-savedir /data");

        let transport = settings.remote.transport;
        assert_eq!(transport.protocol, RemoteProtocol::Ftps);
        assert_eq!(transport.host, "example.com");
        assert_eq!(transport.trusted_certificate.as_deref(), Some("abc"));
        assert_eq!(settings.remote.host_control.provider, HostProvider::DatHost);
        assert_eq!(
            settings.sync_dialog.restart_policy,
            RestartPolicy::WhenEmpty
        );
    }

    #[test]
    fn deserializes_flat_settings() {
        let value = json!({
            "location": "remote",
            "serverName": "My Server",
            "port": 2456,
            "remote": {
                "protocol": "sftp",
                "host": "example.com",
                "port": 22,
                "username": "u",
                "serverDirectory": "/srv/valheim"
            }
        });

        let settings: ProfileServerSettings = serde_json::from_value(value).unwrap();

        assert_eq!(settings.remote.transport.host, "example.com");
        assert_eq!(settings.sync_dialog, Default::default());
    }

    #[test]
    fn tolerates_partial_payloads() {
        let settings: ProfileServerSettings =
            serde_json::from_str(r#"{"location":"remote","remote":{"host":"h"}}"#).unwrap();

        assert_eq!(settings.location, ServerLocation::Remote);
        assert_eq!(settings.remote.transport.protocol, RemoteProtocol::Sftp);
    }

    #[test]
    fn stores_settings_the_way_upstream_reads_them() {
        let upstream = json!({
            "location": "local",
            "local": {
                "game": {
                    "type": "valheim",
                    "serverName": "Test Server",
                    "world": "Test World",
                    "port": 2456,
                    "publicServer": true,
                    "crossplay": false
                },
                "extraArgs": ""
            },
            "remote": {
                "protocol": "sftp",
                "host": "example.com",
                "port": 22,
                "username": "user",
                "serverDirectory": "/",
                "authentication": "password",
                "privateKeyPath": "",
                "trustedHostKey": null
            }
        });

        let settings: ProfileServerSettings = serde_json::from_value(upstream.clone()).unwrap();
        let stored = serde_json::to_value(settings).unwrap();

        assert_eq!(stored["location"], upstream["location"]);
        assert_eq!(stored["local"], upstream["local"]);
        for (key, value) in upstream["remote"].as_object().unwrap() {
            assert_eq!(&stored["remote"][key], value, "{key}");
        }
    }

    #[test]
    fn client_mod_choices_can_be_read_back() {
        let settings = ProfileServerSettings {
            client_mods: [(ModKey::new("Author-Hud"), true)].into(),
            ..Default::default()
        };
        let stored = serde_json::to_string(&settings).unwrap();

        let read: ProfileServerSettings = serde_json::from_str(&stored).unwrap();
        assert_eq!(read.client_mods, settings.client_mods);
    }

    #[test]
    fn default_settings_can_be_read_back() {
        let stored = serde_json::to_value(ProfileServerSettings::default()).unwrap();

        assert_eq!(stored["local"]["game"]["type"], "valheim");
        assert!(serde_json::from_value::<ProfileServerSettings>(stored).is_ok());
    }

    #[test]
    fn validates_valheim_public_server_password() {
        let settings = LocalServerSettings {
            game: GameServerSettings::Valheim {
                server_name: "Test Server".to_owned(),
                world: "GaleTestingWorld".to_owned(),
                port: 2456,
                public_server: true,
                crossplay: false,
            },
            extra_args: String::new(),
        };

        assert!(settings.validate(None).is_err());
        assert!(settings.validate(Some("Testing")).is_err());
        assert!(settings.validate(Some("valid password")).is_ok());
    }

    #[test]
    fn allows_valheim_private_server_without_password() {
        let settings = LocalServerSettings {
            game: GameServerSettings::Valheim {
                server_name: "Test Server".to_owned(),
                world: "Test World".to_owned(),
                port: 2456,
                public_server: false,
                crossplay: false,
            },
            extra_args: String::new(),
        };

        assert!(settings.validate(None).is_ok());
    }
}
