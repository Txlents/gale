use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use eyre::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    profile::{
        Profile, ProfileMod,
        install::{ModInstall, restore_package_state},
    },
    state::ManagerExt,
    thunderstore::ModId,
    util,
};

/// Everything needed to undo an import that changes an existing profile.
///
/// Removed mods' files are moved aside into [`revert_dir`] rather than deleted,
/// so restoring them needs no network. The record is written to
/// [`journal_path`] before any file moves, so an import that Gale never got to
/// finish can still be undone by [`recover_interrupted_import`].
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportRevert {
    pub(super) removed: Vec<RemovedModBackup>,
    /// Kept mods the import toggles, with the state they had before.
    pub(super) toggled: Vec<(Uuid, bool)>,
    /// The versions the import installs. Set only once every removal is done, so
    /// a profile entry with one of these ids was always put there by the import.
    pub(super) installs: Vec<ModId>,
    /// Profile-relative paths claimed by the mods being installed.
    /// A file or dir under one of these that appears while the originals are moved aside
    /// is a remnant of the failed install and may be removed during restore.
    pub(super) replacement_paths: HashSet<PathBuf>,
    /// The profile settings the import overwrites.
    settings: Option<ProfileSettings>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileSettings {
    ignored_version_updates: HashSet<Uuid>,
    ignored_package_updates: HashSet<Uuid>,
    excluded_export_files: HashSet<PathBuf>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RemovedModBackup {
    pub(super) profile_mod: ProfileMod,
    index: usize,
    /// Profile-relative paths moved into `<revert dir>/<uuid>/`.
    paths: Vec<PathBuf>,
    /// `_state/<full_name>.json` was copied into the revert dir.
    has_pkg_state: bool,
}

impl ImportRevert {
    pub(super) fn new(profile: &Profile) -> Self {
        Self {
            settings: Some(ProfileSettings {
                ignored_version_updates: profile.ignored_version_updates.clone(),
                ignored_package_updates: profile.ignored_package_updates.clone(),
                excluded_export_files: profile.excluded_export_files.clone(),
            }),
            ..Self::default()
        }
    }

    pub(super) fn save(&self, profile_path: &Path) -> Result<()> {
        let path = journal_path(profile_path);
        fs::create_dir_all(path.parent().unwrap())?;
        util::fs::write_json_atomic(&path, self).context("failed to record the import")
    }
}

/// Where removed mods' files wait until the import is committed. The files only
/// matter while [`journal_path`] exists.
pub(crate) fn revert_dir(profile_path: &Path) -> PathBuf {
    profile_path.join("_state").join("import-revert")
}

fn journal_path(profile_path: &Path) -> PathBuf {
    profile_path.join("_state").join("import-revert.json")
}

/// Where versions without a journal moved files. They can't be put back
/// automatically.
fn legacy_revert_dir(profile_path: &Path) -> PathBuf {
    profile_path.join("_state").join("revert")
}

/// Keeps the imported state for good: from here on the import can't be undone.
pub(crate) fn commit_import(profile_path: &Path) -> Result<()> {
    match fs::remove_file(journal_path(profile_path)) {
        Ok(()) => (),
        Err(err) if err.kind() == io::ErrorKind::NotFound => (),
        Err(err) => return Err(err).context("failed to finish the import"),
    }
    remove_revert_dir(profile_path);
    Ok(())
}

fn remove_revert_dir(profile_path: &Path) {
    let dir = revert_dir(profile_path);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap_or_else(|err| {
            warn!("failed to remove revert dir {}: {err}", dir.display());
        });
    }
}

/// Undoes an import that was neither committed nor rolled back, because Gale
/// was closed or crashed in the middle of it, or because a file could not be
/// put back at the time. Returns whether the profile changed.
pub(crate) fn recover_interrupted_import(profile: &mut Profile) -> Result<bool> {
    let legacy_dir = legacy_revert_dir(&profile.path);
    if legacy_dir.exists() {
        if legacy_dir.read_dir()?.next().is_none() {
            fs::remove_dir(&legacy_dir)?;
        } else {
            bail!(
                "a previous sync import left backed-up mod files at {}; \
                 inspect or remove it manually before retrying",
                legacy_dir.display()
            );
        }
    }

    let journal = journal_path(&profile.path);
    if !journal.exists() {
        // left by an import that was committed but not cleaned up
        remove_revert_dir(&profile.path);
        return Ok(false);
    }

    info!(profile = %profile.name, "undoing an interrupted import");
    let revert = util::fs::read_json(&journal)
        .with_context(|| format!("failed to read import record: {}", journal.display()))?;
    restore_revert(profile, revert)?;
    Ok(true)
}

fn package_state_path(full_name: &str, profile: &Profile) -> PathBuf {
    profile
        .path
        .join("_state")
        .join(format!("{full_name}.json"))
}

/// Moves a removed mod's files into the revert dir, then removes the mod.
///
/// The uninstall afterwards still runs its bookkeeping (Track-mode state
/// cleanup) on the now-missing files.
///
/// The [`RemovedModBackup`] is recorded before anything moves, so the caller can
/// restore whatever was moved when this fails part-way.
pub(super) fn backup_removed_mod(
    profile: &mut Profile,
    package_uuid: Uuid,
    revert: &mut ImportRevert,
) -> Result<()> {
    let index = profile.index_of(package_uuid)?;
    let profile_mod = profile.mods[index].clone();
    let full_name = profile_mod.full_name().into_owned();

    let installer = profile.game.mod_loader.installer_for(&full_name);
    let mod_revert_dir = revert_dir(&profile.path).join(package_uuid.to_string());

    let mut paths = Vec::new();
    for path in installer.installed_paths(&full_name, profile)? {
        // disabled files live under a `.old` suffix; move both variants if present
        for candidate in [path.clone(), with_old_extension(&path)] {
            if fs::symlink_metadata(&candidate).is_err() {
                continue;
            }

            let rel = candidate.strip_prefix(&profile.path).with_context(|| {
                format!(
                    "mod file {} is outside the profile directory",
                    candidate.display()
                )
            })?;
            paths.push(rel.to_path_buf());
        }
    }

    let state_file = package_state_path(&full_name, profile);
    let has_pkg_state = state_file.is_file();

    revert.removed.push(RemovedModBackup {
        profile_mod,
        index,
        paths: paths.clone(),
        has_pkg_state,
    });
    revert.save(&profile.path)?;

    // copy, don't move: `uninstall` still needs the original for Track-mode cleanup
    if has_pkg_state {
        fs::create_dir_all(&mod_revert_dir)?;
        fs::copy(&state_file, mod_revert_dir.join("pkg_state.json"))?;
    }

    for rel in paths {
        let src = profile.path.join(&rel);
        // already moved along with a parent directory
        if fs::symlink_metadata(&src).is_err() {
            continue;
        }

        let dest = mod_revert_dir.join(&rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::rename(&src, &dest)
            .with_context(|| format!("failed to back up mod file {}", src.display()))?;
    }

    profile.force_remove_mod(package_uuid)
}

fn with_old_extension(path: &Path) -> PathBuf {
    let mut path = path.to_path_buf();
    path.add_extension("old");
    path
}

/// Replays an [`ImportRevert`] on a profile: removes what the import installed,
/// then puts the previous files, mod records and settings back.
///
/// Mods whose files can't be moved back stay removed (a degraded but
/// consistent state) and are reported in the returned error. They stay in the
/// journal, so the next import tries them again.
fn restore_revert(profile: &mut Profile, revert: ImportRevert) -> Result<()> {
    let ImportRevert {
        removed,
        toggled,
        installs,
        replacement_paths,
        settings,
    } = revert;

    for id in installs {
        let installed = profile
            .thunderstore_mods()
            .any(|(ts_mod, _)| ts_mod.id == id);
        if installed && let Err(err) = profile.force_remove_mod(id.package_uuid) {
            warn!(uuid = %id.package_uuid, "failed to remove imported mod: {err:#}");
        }
    }

    let revert_dir = revert_dir(&profile.path);
    let mut unrestored = Vec::new();

    // undo removals in reverse order: each backup's index is the mod's position
    // in the list *after* the mods removed before it were taken out, so
    // reinserting last-removed-first reconstructs the original order
    for backup in removed.into_iter().rev() {
        let uuid = backup.profile_mod.uuid();
        let full_name = backup.profile_mod.full_name().into_owned();
        let mod_revert_dir = revert_dir.join(uuid.to_string());

        let mut failed = false;
        for rel in &backup.paths {
            let src = mod_revert_dir.join(rel);
            let dest = profile.path.join(rel);

            if let Err(err) = restore_path(&src, &dest, rel, &replacement_paths) {
                warn!(
                    %full_name,
                    path = %rel.display(),
                    "failed to restore backed-up mod file: {err}"
                );
                failed = true;
            }
        }

        if failed {
            // whatever is listed under this package no longer matches the files
            profile.mods.retain(|other| other.uuid() != uuid);
            unrestored.push(backup);
            continue;
        }

        let state_backup = mod_revert_dir.join("pkg_state.json");
        if backup.has_pkg_state && state_backup.exists() {
            restore_package_state(profile, &full_name, &state_backup).unwrap_or_else(|err| {
                warn!(%full_name, "failed to restore tracked mod files: {err:#}");
            });
        }

        // the record is still there when the removal was interrupted, or when
        // the version that replaced it could not be removed
        match profile.index_of(uuid) {
            Ok(index) => profile.mods[index] = backup.profile_mod,
            Err(_) => profile
                .mods
                .insert(backup.index.min(profile.mods.len()), backup.profile_mod),
        }
    }

    for (uuid, enabled) in toggled {
        if profile
            .get_mod_ok(uuid)
            .is_some_and(|profile_mod| profile_mod.enabled != enabled)
        {
            profile
                .force_toggle_mod(uuid)
                .unwrap_or_else(|err| warn!(%uuid, "failed to restore mod state: {err}"));
        }
    }

    if let Some(settings) = settings {
        profile.ignored_version_updates = settings.ignored_version_updates;
        profile.ignored_package_updates = settings.ignored_package_updates;
        profile.excluded_export_files = settings.excluded_export_files;
    }

    if unrestored.is_empty() {
        return commit_import(&profile.path);
    }

    unrestored.reverse();
    let names = unrestored
        .iter()
        .map(|backup| backup.profile_mod.full_name())
        .collect::<Vec<_>>()
        .join(", ");
    ImportRevert {
        removed: unrestored,
        replacement_paths,
        ..Default::default()
    }
    .save(&profile.path)?;

    bail!(
        "failed to restore mod(s): {names}; backed-up files were left in {}",
        revert_dir.display()
    );
}

/// Moves one backed-up path back into the profile.
///
/// If the destination is occupied, the occupant is only removed when the
/// failed install claimed that path (a leftover remnant); an identical file
/// already in place counts as restored. Anything else is left alone and
/// reported, since it can't be told apart from an unrelated user file.
fn restore_path(
    src: &Path,
    dest: &Path,
    rel: &Path,
    replacement_paths: &HashSet<PathBuf>,
) -> Result<()> {
    if fs::symlink_metadata(src).is_err() {
        // never moved, or already moved back
        return Ok(());
    }

    if fs::symlink_metadata(dest).is_ok() {
        if src.is_file() && dest.is_file() && util::fs::checksum(src)? == util::fs::checksum(dest)?
        {
            // an identical file is already in place
            fs::remove_file(src)?;
            return Ok(());
        }

        let claimed = replacement_paths
            .iter()
            .any(|path| rel.starts_with(path) || path.starts_with(rel));

        ensure!(
            claimed,
            "destination {} already exists and is not part of the failed install",
            dest.display()
        );

        if dest.is_dir() {
            fs::remove_dir_all(dest)?;
        } else {
            fs::remove_file(dest)?;
        }
    }

    fs::create_dir_all(dest.parent().unwrap())?;
    fs::rename(src, dest)?;
    Ok(())
}

/// The profile-relative paths the pending installs claim ownership of, used to
/// tell failed-install remnants apart from unrelated files during restore.
pub(super) fn replacement_paths(installs: &[ModInstall], profile: &Profile) -> HashSet<PathBuf> {
    let mut paths = HashSet::new();
    for install in installs {
        let profile_mod = install.profile_mod();
        let full_name = profile_mod.full_name().into_owned();
        let installer = profile.game.mod_loader.installer_for(&full_name);

        let installed = installer
            .installed_paths(&profile_mod.full_name(), profile)
            .unwrap_or_else(|err| {
                warn!(%full_name, "failed to enumerate replacement mod paths: {err:#}");
                Vec::new()
            });

        for path in installed
            .into_iter()
            .chain(installer.mod_dir(&full_name, profile))
        {
            if let Ok(rel) = path.strip_prefix(&profile.path) {
                paths.insert(rel.to_path_buf());
            }
        }
    }
    paths
}

pub(crate) fn restore_imported_profile(
    profile_id: i64,
    revert: ImportRevert,
    app: &AppHandle,
) -> Result<()> {
    let mut manager = app.lock_manager();
    let (_, profile) = manager.profile_by_id_mut(profile_id)?;

    let result = restore_revert(profile, revert);
    profile.save(app, true)?;
    result
}

/// Restores an in-progress [`ImportRevert`] after `incremental_update` failed
/// part-way, then returns the error that should be surfaced.
pub(super) fn restore_after_failed_update(
    profile: &mut Profile,
    revert: ImportRevert,
    err: eyre::Report,
) -> eyre::Report {
    match restore_revert(profile, revert) {
        Ok(()) => err,
        Err(restore_err) => err.wrap_err(format!(
            "failed to fully restore the previous mod set; \
             backed-up files are preserved in {}: {restore_err:#}",
            revert_dir(&profile.path).display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::{
        config::ConfigCache,
        game,
        profile::{ProfileModKind, ThunderstoreMod},
        thunderstore::{Backend, ModId},
    };

    fn mod_id(seed: u128) -> ModId {
        ModId {
            package_uuid: Uuid::from_u128(seed),
            version_uuid: Uuid::from_u128(seed + 0x1000),
            backend: Backend::Thunderstore,
        }
    }

    fn ts_mod(ident: &str, id: ModId, enabled: bool) -> ProfileMod {
        let mut profile_mod = ProfileMod::new(ProfileModKind::Thunderstore(ThunderstoreMod {
            ident: ident.parse().unwrap(),
            id,
        }));
        profile_mod.enabled = enabled;
        profile_mod
    }

    fn profile_at(path: &Path, mods: Vec<ProfileMod>) -> Profile {
        Profile {
            id: 0,
            name: "Test".to_owned(),
            path: path.to_owned(),
            mods,
            game: game::from_slug("among-us").unwrap(),
            ignored_version_updates: Default::default(),
            ignored_package_updates: Default::default(),
            config_cache: ConfigCache::default(),
            linked_config: Default::default(),
            modpack: None,
            sync: None,
            custom_args: String::new(),
            server_settings: None,
            missing: false,
            excluded_export_files: Default::default(),
        }
    }

    #[test]
    fn revert_restores_removed_mods_and_files() {
        let dir = tempdir().unwrap();
        let id = mod_id(1);
        let ident = "Author-Mod-1.0.0";
        let package_name = "Author-Mod";

        let mut profile = profile_at(dir.path(), vec![ts_mod(ident, id.clone(), true)]);

        let plugin_dir = dir.path().join("BepInEx/plugins").join(package_name);
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("plugin.dll"), b"data").unwrap();

        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, id.package_uuid, &mut revert).unwrap();

        assert!(profile.mods.is_empty());
        assert!(!plugin_dir.exists());
        assert!(
            revert_dir(dir.path())
                .join(id.package_uuid.to_string())
                .join("BepInEx/plugins/Author-Mod/plugin.dll")
                .is_file()
        );

        restore_revert(&mut profile, revert).unwrap();

        assert_eq!(fs::read(plugin_dir.join("plugin.dll")).unwrap(), b"data");
        assert_eq!(profile.mods.len(), 1);
        assert_eq!(profile.mods[0].uuid(), id.package_uuid);
        assert!(profile.mods[0].enabled);
        assert!(!revert_dir(dir.path()).exists());
    }

    #[test]
    fn revert_restores_record_order() {
        let dir = tempdir().unwrap();
        let id_a = mod_id(1);
        let id_b = mod_id(2);

        let mut profile = profile_at(
            dir.path(),
            vec![
                ts_mod("Author-ModA-1.0.0", id_a.clone(), true),
                ts_mod("Author-ModB-1.0.0", id_b.clone(), true),
            ],
        );

        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, id_a.package_uuid, &mut revert).unwrap();
        backup_removed_mod(&mut profile, id_b.package_uuid, &mut revert).unwrap();
        assert!(profile.mods.is_empty());

        restore_revert(&mut profile, revert).unwrap();

        let names: Vec<_> = profile
            .mods
            .iter()
            .map(|m| m.full_name().into_owned())
            .collect();
        assert_eq!(names, ["Author-ModA", "Author-ModB"]);
    }

    #[test]
    fn revert_restore_reports_obstructed_targets() {
        let dir = tempdir().unwrap();
        let id = mod_id(1);

        let mut profile = profile_at(
            dir.path(),
            vec![ts_mod("Author-Mod-1.0.0", id.clone(), true)],
        );

        let plugin_dir = dir.path().join("BepInEx/plugins/Author-Mod");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("plugin.dll"), b"data").unwrap();

        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, id.package_uuid, &mut revert).unwrap();

        // obstruct the restore target: an occupied dir where the mod's dir must go
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("obstruction"), b"x").unwrap();

        let result = restore_revert(&mut profile, revert);

        assert!(result.is_err());
        // the mod stays removed and its backup is preserved for manual recovery
        assert!(profile.mods.is_empty());
        assert!(revert_dir(dir.path()).exists());
    }

    #[test]
    fn revert_restore_skips_still_present_record() {
        let dir = tempdir().unwrap();
        let id = mod_id(1);
        let profile_mod = ts_mod("Author-Mod-1.0.0", id.clone(), true);

        let mut profile = profile_at(dir.path(), vec![profile_mod.clone()]);

        // the state a backup failure leaves behind: files were moved aside
        // but the mod record is still in the list
        let rel = PathBuf::from("BepInEx/plugins/Author-Mod");
        let backup_dir = revert_dir(dir.path())
            .join(id.package_uuid.to_string())
            .join(&rel);
        fs::create_dir_all(&backup_dir).unwrap();
        fs::write(backup_dir.join("plugin.dll"), b"data").unwrap();

        let mut revert = ImportRevert::new(&profile);
        revert.removed.push(RemovedModBackup {
            profile_mod,
            index: 0,
            paths: vec![rel],
            has_pkg_state: false,
        });

        restore_revert(&mut profile, revert).unwrap();

        // no duplicate record; the files are back in place
        assert_eq!(profile.mods.len(), 1);
        assert_eq!(profile.mods[0].uuid(), id.package_uuid);
        assert_eq!(
            fs::read(dir.path().join("BepInEx/plugins/Author-Mod/plugin.dll")).unwrap(),
            b"data"
        );
        assert!(!revert_dir(dir.path()).exists());
    }

    #[test]
    fn revert_restore_removes_claimed_remnants() {
        let dir = tempdir().unwrap();
        let id = mod_id(1);

        let mut profile = profile_at(
            dir.path(),
            vec![ts_mod("Author-Mod-1.0.0", id.clone(), true)],
        );

        let plugin_dir = dir.path().join("BepInEx/plugins/Author-Mod");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("plugin.dll"), b"data").unwrap();
        fs::write(dir.path().join("BepInEx/plugins/Author-Mod.old"), b"old").unwrap();

        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, id.package_uuid, &mut revert).unwrap();
        // the pending replacement claims the same mod dir
        revert.replacement_paths = [PathBuf::from("BepInEx/plugins/Author-Mod")]
            .into_iter()
            .collect();

        // the failed install left partial files where the originals must go
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("partial.dll"), b"partial").unwrap();
        // and an identical copy of a backed-up file is already in place
        fs::write(dir.path().join("BepInEx/plugins/Author-Mod.old"), b"old").unwrap();

        restore_revert(&mut profile, revert).unwrap();

        assert_eq!(profile.mods.len(), 1);
        assert_eq!(profile.mods[0].uuid(), id.package_uuid);
        // the remnant was removed and the original restored
        assert_eq!(fs::read(plugin_dir.join("plugin.dll")).unwrap(), b"data");
        assert!(!plugin_dir.join("partial.dll").exists());
        assert_eq!(
            fs::read(dir.path().join("BepInEx/plugins/Author-Mod.old")).unwrap(),
            b"old"
        );
        assert!(!revert_dir(dir.path()).exists());
    }

    const MOD_DIR: &str = "BepInEx/plugins/Author-Mod";

    fn write_plugin(profile: &Profile, contents: &str) {
        let dir = profile.path.join(MOD_DIR);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plugin.dll"), contents).unwrap();
    }

    fn read_plugin(profile: &Profile) -> String {
        fs::read_to_string(profile.path.join(MOD_DIR).join("plugin.dll")).unwrap()
    }

    fn idents(profile: &Profile) -> Vec<String> {
        profile
            .mods
            .iter()
            .map(|profile_mod| profile_mod.ident().to_string())
            .collect()
    }

    /// A profile holding Author-Mod 1.0.0 whose import has installed 1.1.0 of it
    /// and the new Author-Added, but was not committed.
    fn imported_profile(path: &Path) -> (Profile, ImportRevert) {
        let old = mod_id(1);
        let new = ModId {
            version_uuid: Uuid::from_u128(0x2001),
            ..old.clone()
        };
        let added = mod_id(9);

        let mut profile = profile_at(path, vec![ts_mod("Author-Mod-1.0.0", old.clone(), true)]);
        write_plugin(&profile, "1.0.0");

        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, old.package_uuid, &mut revert).unwrap();
        revert.installs = vec![new.clone(), added.clone()];
        revert.replacement_paths = HashSet::from([PathBuf::from(MOD_DIR)]);
        revert.save(path).unwrap();

        write_plugin(&profile, "1.1.0");
        profile.mods.push(ts_mod("Author-Mod-1.1.0", new, true));
        profile.mods.push(ts_mod("Author-Added-1.0.0", added, true));
        profile.ignored_version_updates = HashSet::from([Uuid::from_u128(5)]);

        (profile, revert)
    }

    #[test]
    fn rolling_back_a_finished_install_restores_records_files_and_settings() {
        let dir = tempdir().unwrap();
        let (mut profile, revert) = imported_profile(dir.path());
        // installed by the user while the import ran
        let unrelated = ts_mod("Author-Unrelated-1.0.0", mod_id(20), true);
        profile.mods.push(unrelated);

        restore_revert(&mut profile, revert).unwrap();

        assert_eq!(read_plugin(&profile), "1.0.0");
        assert_eq!(
            idents(&profile),
            ["Author-Mod-1.0.0", "Author-Unrelated-1.0.0"]
        );
        assert!(profile.ignored_version_updates.is_empty());
        assert!(!journal_path(dir.path()).exists());
    }

    #[test]
    fn an_import_interrupted_after_installing_is_undone_from_disk() {
        let dir = tempdir().unwrap();
        let (mut profile, revert) = imported_profile(dir.path());
        drop(revert);

        assert!(recover_interrupted_import(&mut profile).unwrap());

        assert_eq!(read_plugin(&profile), "1.0.0");
        assert_eq!(idents(&profile), ["Author-Mod-1.0.0"]);
        assert!(!recover_interrupted_import(&mut profile).unwrap());
    }

    #[test]
    fn an_import_interrupted_while_moving_files_is_undone_from_disk() {
        let dir = tempdir().unwrap();
        let id = mod_id(1);
        let original = vec![
            ts_mod("Author-Mod-1.0.0", id.clone(), true),
            ts_mod("Author-Other-1.0.0", mod_id(2), true),
        ];
        let mut profile = profile_at(dir.path(), original.clone());
        write_plugin(&profile, "1.0.0");
        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, id.package_uuid, &mut revert).unwrap();

        // the files moved, but the database still holds the old mod list
        profile.mods = original;
        assert!(recover_interrupted_import(&mut profile).unwrap());

        assert_eq!(read_plugin(&profile), "1.0.0");
        assert_eq!(idents(&profile), ["Author-Mod-1.0.0", "Author-Other-1.0.0"]);
    }

    #[test]
    fn a_committed_import_is_not_undone() {
        let dir = tempdir().unwrap();
        let (mut profile, _) = imported_profile(dir.path());

        commit_import(dir.path()).unwrap();
        // Gale was closed before it could delete the backups
        fs::create_dir_all(revert_dir(dir.path()).join("leftover")).unwrap();

        assert!(!recover_interrupted_import(&mut profile).unwrap());
        assert_eq!(read_plugin(&profile), "1.1.0");
        assert!(!revert_dir(dir.path()).exists());
    }

    #[test]
    fn a_mod_that_could_not_be_restored_is_restored_by_the_next_import() {
        let dir = tempdir().unwrap();
        let id = mod_id(1);
        let mut profile = profile_at(
            dir.path(),
            vec![ts_mod("Author-Mod-1.0.0", id.clone(), true)],
        );
        write_plugin(&profile, "1.0.0");
        let mut revert = ImportRevert::new(&profile);
        backup_removed_mod(&mut profile, id.package_uuid, &mut revert).unwrap();
        write_plugin(&profile, "in the way");

        assert!(restore_revert(&mut profile, revert).is_err());
        assert!(profile.mods.is_empty());

        fs::remove_dir_all(dir.path().join(MOD_DIR)).unwrap();
        assert!(recover_interrupted_import(&mut profile).unwrap());
        assert_eq!(read_plugin(&profile), "1.0.0");
        assert_eq!(idents(&profile), ["Author-Mod-1.0.0"]);
    }
}
