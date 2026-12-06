use voicenote_infra::{
    check_schema_compatibility, create_vnbak_backup, save_json_atomic, FsError, NoteStore,
    SchemaCompatibility, VaultManager, VersionMeta, CURRENT_SCHEMA_VERSION,
};
use voicenote_platform::AppPaths;

pub struct BootGuardOutcome {
    pub needs_upgrade_backup: bool,
    pub downgrade_warning: String,
    pub should_write_version_meta: bool,
}

/// Checks `version.meta` before opening/writing data to protect against launching
/// an older `.exe` over newer database data and to schedule an upgrade `.vnbak`.
pub fn evaluate_boot_version(paths: &AppPaths, event_log: &mut Vec<String>) -> BootGuardOutcome {
    match check_schema_compatibility(
        &paths.version_meta_path,
        env!("CARGO_PKG_VERSION"),
        CURRENT_SCHEMA_VERSION,
    ) {
        Ok(SchemaCompatibility::FreshInstall) => BootGuardOutcome {
            needs_upgrade_backup: false,
            downgrade_warning: String::new(),
            should_write_version_meta: true,
        },
        Ok(SchemaCompatibility::NeedsBackupAndUpgrade) => {
            event_log.push(format!(
                "[boot] Обнаружено обновление до v{} (схема v{}) — создание автобэкапа",
                env!("CARGO_PKG_VERSION"),
                CURRENT_SCHEMA_VERSION
            ));
            BootGuardOutcome {
                needs_upgrade_backup: true,
                downgrade_warning: String::new(),
                should_write_version_meta: true,
            }
        }
        Ok(SchemaCompatibility::UpToDate) => BootGuardOutcome {
            needs_upgrade_backup: false,
            downgrade_warning: String::new(),
            should_write_version_meta: false,
        },
        Err(FsError::DowngradeBlocked { found, supported }) => {
            let msg = format!(
                "Обнаружена более новая схема данных (v{found} > v{supported}). \
                 Чтобы не повредить заметки, обновите VoiceNote до актуальной версии!"
            );
            event_log.push(format!("[boot][ERR] {msg}"));
            BootGuardOutcome {
                needs_upgrade_backup: false,
                downgrade_warning: msg,
                should_write_version_meta: false,
            }
        }
        Err(FsError::AppDowngradeBlocked { found, current }) => {
            let msg = format!(
                "Запущена устаревшая версия VoiceNote (v{current} < v{found}). \
                 Запись в основную базу отключена, чтобы не повредить данные — обновите .exe!"
            );
            event_log.push(format!("[boot][ERR] {msg}"));
            BootGuardOutcome {
                needs_upgrade_backup: false,
                downgrade_warning: msg,
                should_write_version_meta: false,
            }
        }
        Err(err) => {
            event_log.push(format!("[boot][ERR] Проверка версии: {err}"));
            BootGuardOutcome {
                needs_upgrade_backup: false,
                downgrade_warning: String::new(),
                should_write_version_meta: true,
            }
        }
    }
}

/// Creates a pre-upgrade `.vnbak` snapshot and persists the new `version.meta` atomically.
pub fn finalize_upgrade_backup(
    outcome: &BootGuardOutcome,
    store: &dyn NoteStore,
    paths: &AppPaths,
    vault_manager: &VaultManager,
    max_backups: usize,
    event_log: &mut Vec<String>,
) {
    if outcome.needs_upgrade_backup && paths.db_dir.join("voicenote.db").exists() {
        match create_vnbak_backup(
            store,
            &paths.backups_dir,
            &paths.config_path,
            vault_manager.meta_path(),
            vault_manager.vault(),
            max_backups.max(3),
        ) {
            Ok(m) => event_log.push(format!(
                "[boot] Автобэкап перед обновлением создан: {}",
                m.file_name
            )),
            Err(err) => event_log.push(format!(
                "[boot][ERR] Не удалось создать автобэкап обновления: {err}"
            )),
        }
    }
    if outcome.should_write_version_meta {
        let meta = VersionMeta {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version: CURRENT_SCHEMA_VERSION,
        };
        let _ = save_json_atomic(&paths.version_meta_path, &meta);
    }
}
