pub mod migrations;

use rusqlite::{Connection, TransactionBehavior};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    error::CoreError,
    settings::{SaveSettingsRequest, Settings, SettingsSnapshot},
};

/// Connections live only inside background operations; SQLite serializes writers.
/// No filesystem access or database handle is exposed to the webview.
#[derive(Debug, Clone)]
pub struct Database {
    path: PathBuf,
}

impl Database {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn connect(&self) -> Result<Connection, CoreError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut connection = Connection::open(&self.path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "secure_delete", true)?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < migrations::SCHEMA_VERSION {
            let lock_path = self.path.with_extension("migration.lock");
            crate::instances::filesystem::no_links(&lock_path)?;
            let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(lock_path)?;
            fs2::FileExt::lock_exclusive(&lock)?;
            let version: u32 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if version > 0 && version < migrations::SCHEMA_VERSION {
            // VACUUM INTO creates a consistent SQLite snapshot, including committed WAL data.
            let parent = self.path.parent().ok_or(CoreError::UnsafePath)?;
            let backup = parent.join(format!("sporium-before-v{}-{}.sqlite3", migrations::SCHEMA_VERSION, uuid::Uuid::new_v4()));
            let target = backup.to_str().ok_or(CoreError::UnsafePath)?;
            connection.execute("VACUUM INTO ?1", [target])?;
            std::fs::OpenOptions::new().write(true).open(&backup)?.sync_all()?;
            }
            migrations::migrate(&mut connection)?;
        } else {
            migrations::migrate(&mut connection)?;
        }
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        let defaults = serde_json::to_string(&Settings::default())?;
        connection.execute(
            "INSERT INTO settings(id, revision, payload) VALUES(1, 0, ?1) ON CONFLICT(id) DO NOTHING",
            [defaults],
        )?;
        Ok(connection)
    }

    pub fn load_settings(&self) -> Result<SettingsSnapshot, CoreError> {
        let connection = self.connect()?;
        Self::read(&connection)
    }

    fn read(connection: &Connection) -> Result<SettingsSnapshot, CoreError> {
        let (revision, payload): (u32, String) = connection.query_row(
            "SELECT revision, payload FROM settings WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let document: serde_json::Value = serde_json::from_str(&payload)?;
        if document
            .get("schemaVersion")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|version| version > crate::settings::SETTINGS_SCHEMA_VERSION.into())
        {
            return Err(CoreError::SchemaTooNew);
        }
        let values: Settings = serde_json::from_value(document)?;
        values.validate()?;
        Ok(SettingsSnapshot { values, revision })
    }

    pub fn save_settings(
        &self,
        request: SaveSettingsRequest,
    ) -> Result<SettingsSnapshot, CoreError> {
        request.values.validate()?;
        let mut connection = self.connect()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Validate existing data before replacing it: never overwrite unknown future schemas.
        let current = Self::read(&transaction)?;
        if current.revision != request.expected_revision {
            return Err(CoreError::SettingsConflict);
        }
        let revision = current
            .revision
            .checked_add(1)
            .ok_or(CoreError::InvalidSettings)?;
        transaction.execute(
            "UPDATE settings SET revision = ?1, payload = ?2 WHERE id = 1",
            rusqlite::params![revision, serde_json::to_string(&request.values)?],
        )?;
        transaction.commit()?;
        tracing::info!("settings_saved");
        Ok(SettingsSnapshot {
            values: request.values,
            revision,
        })
    }
}

#[cfg(test)]
mod upgrade_tests {
    use super::*;
    #[test]
    fn upgrading_v3_keeps_a_consistent_old_schema_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sporium.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(include_str!("../../migrations/001_settings.sql")).unwrap();
        db.execute_batch(include_str!("../../migrations/002_instances.sql")).unwrap();
        db.execute_batch(include_str!("../../migrations/003_local_profiles.sql")).unwrap();
        db.pragma_update(None, "user_version", 3).unwrap();
        db.execute("INSERT INTO local_profiles(id,nickname) VALUES('test','Alex')", []).unwrap();
        drop(db);
        let database = Database::new(path);
        assert_eq!(database.connect().unwrap().pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0)).unwrap(), migrations::SCHEMA_VERSION);
        let backup = std::fs::read_dir(dir.path()).unwrap().filter_map(Result::ok)
            .find(|f| f.file_name().to_string_lossy().starts_with("sporium-before-v5-")).unwrap();
        let backup = Connection::open(backup.path()).unwrap();
        assert_eq!(backup.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0)).unwrap(), 3);
        assert_eq!(backup.query_row("SELECT nickname FROM local_profiles WHERE id='test'", [], |r| r.get::<_, String>(0)).unwrap(), "Alex");
    }
}
