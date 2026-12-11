//! Persistencia SQLite del port.
//!
//! Replica las tablas de Room del APK (`playlist`, `favorite`, `vodprogress`) y
//! agrega una caché de catálogo para arrancar sin red.

use rusty_core::model::{Playlist, Progress};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("No existe la lista {0}")]
    PlaylistNotFound(i64),
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub playlist_id: i64,
    pub item_id: i64,
    pub kind: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub image: Option<String>,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub updated_at: i64,
    /// Serie, temporada y episodio (solo `kind = "series"`). Permiten
    /// reanudar el episodio correcto y no confundirlo con otra serie que
    /// reutiliza el mismo `id` de episodio.
    pub series_id: Option<i64>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS playlist (
                id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
                url         TEXT NOT NULL,
                name        TEXT NOT NULL,
                username    TEXT NOT NULL DEFAULT '',
                password    TEXT NOT NULL DEFAULT '',
                is_default  INTEGER NOT NULL DEFAULT 0,
                stream_base TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS favorite (
                id        INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
                playlist  INTEGER NOT NULL,
                item      INTEGER NOT NULL,
                UNIQUE(playlist, item)
            );

            CREATE TABLE IF NOT EXISTS vod_progress (
                id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
                playlist_id INTEGER NOT NULL,
                vod_id      INTEGER NOT NULL,
                kind        TEXT NOT NULL,
                time_ms     INTEGER NOT NULL,
                updated_at  INTEGER NOT NULL,
                UNIQUE(playlist_id, vod_id, kind)
            );

            CREATE TABLE IF NOT EXISTS history (
                id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
                playlist_id INTEGER NOT NULL,
                item_id     INTEGER NOT NULL,
                kind        TEXT NOT NULL,
                title       TEXT NOT NULL,
                subtitle    TEXT,
                image       TEXT,
                position_ms INTEGER NOT NULL DEFAULT 0,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                updated_at  INTEGER NOT NULL,
                UNIQUE(playlist_id, item_id, kind)
            );

            CREATE TABLE IF NOT EXISTS catalog_cache (
                playlist_id INTEGER NOT NULL,
                kind        TEXT NOT NULL,
                fetched_at  INTEGER NOT NULL,
                payload     TEXT NOT NULL,
                PRIMARY KEY (playlist_id, kind)
            );
            "#,
        )?;
        // Migración para bases creadas antes de existir `stream_base`.
        let _ = self
            .conn
            .execute("ALTER TABLE playlist ADD COLUMN stream_base TEXT NOT NULL DEFAULT ''", []);
        // Migración para el historial de series: sin estos datos, dos series
        // que reutilizan el mismo id de episodio comparten la posición.
        let _ = self
            .conn
            .execute("ALTER TABLE history ADD COLUMN series_id INTEGER", []);
        let _ = self
            .conn
            .execute("ALTER TABLE history ADD COLUMN season INTEGER", []);
        let _ = self
            .conn
            .execute("ALTER TABLE history ADD COLUMN episode INTEGER", []);
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, name, username, password, is_default, stream_base
             FROM playlist ORDER BY is_default DESC, name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Playlist {
                id: row.get(0)?,
                url: row.get(1)?,
                name: row.get(2)?,
                username: row.get(3)?,
                password: row.get(4)?,
                is_default: row.get::<_, i64>(5)? != 0,
                stream_base: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_playlist(&self, id: i64) -> Result<Option<Playlist>> {
        let playlist = self
            .conn
            .query_row(
                "SELECT id, url, name, username, password, is_default, stream_base
                 FROM playlist WHERE id = ?1",
                params![id],
                |row| {
                    Ok(Playlist {
                        id: row.get(0)?,
                        url: row.get(1)?,
                        name: row.get(2)?,
                        username: row.get(3)?,
                        password: row.get(4)?,
                        is_default: row.get::<_, i64>(5)? != 0,
                        stream_base: row.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(playlist)
    }

    pub fn save_playlist(&self, playlist: &Playlist) -> Result<i64> {
        if playlist.id == 0 {
            self.conn.execute(
                "INSERT INTO playlist (url, name, username, password, is_default, stream_base)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    playlist.url,
                    playlist.name,
                    playlist.username,
                    playlist.password,
                    i64::from(playlist.is_default),
                    playlist.stream_base
                ],
            )?;
            let id = self.conn.last_insert_rowid();
            if playlist.is_default {
                self.set_default(id)?;
            }
            Ok(id)
        } else {
            let changed = self.conn.execute(
                "UPDATE playlist
                 SET url = ?1, name = ?2, username = ?3, password = ?4, is_default = ?5,
                     stream_base = ?6
                 WHERE id = ?7",
                params![
                    playlist.url,
                    playlist.name,
                    playlist.username,
                    playlist.password,
                    i64::from(playlist.is_default),
                    playlist.stream_base,
                    playlist.id
                ],
            )?;
            if changed == 0 {
                return Err(StoreError::PlaylistNotFound(playlist.id));
            }
            if playlist.is_default {
                self.set_default(playlist.id)?;
            }
            Ok(playlist.id)
        }
    }

    pub fn delete_playlist(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM playlist WHERE id = ?1", params![id])?;
        self.conn
            .execute("DELETE FROM favorite WHERE playlist = ?1", params![id])?;
        self.conn.execute(
            "DELETE FROM vod_progress WHERE playlist_id = ?1",
            params![id],
        )?;
        self.conn
            .execute("DELETE FROM catalog_cache WHERE playlist_id = ?1", params![id])?;
        Ok(())
    }

    pub fn set_default(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE playlist SET is_default = 0", [])?;
        tx.execute(
            "UPDATE playlist SET is_default = 1 WHERE id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn favorite_ids(&self, playlist_id: i64) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT item FROM favorite WHERE playlist = ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![playlist_id], |row| row.get::<_, i64>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Devuelve `true` si quedó marcado como favorito.
    pub fn toggle_favorite(&self, playlist_id: i64, item: i64) -> Result<bool> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM favorite WHERE playlist = ?1 AND item = ?2",
                params![playlist_id, item],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_some() {
            self.conn.execute(
                "DELETE FROM favorite WHERE playlist = ?1 AND item = ?2",
                params![playlist_id, item],
            )?;
            Ok(false)
        } else {
            self.conn.execute(
                "INSERT INTO favorite (playlist, item) VALUES (?1, ?2)",
                params![playlist_id, item],
            )?;
            Ok(true)
        }
    }

    pub fn save_progress(&self, progress: &Progress) -> Result<()> {
        self.conn.execute(
            "INSERT INTO vod_progress (playlist_id, vod_id, kind, time_ms, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(playlist_id, vod_id, kind)
             DO UPDATE SET time_ms = excluded.time_ms, updated_at = excluded.updated_at",
            params![
                progress.playlist_id,
                progress.vod_id,
                progress.kind,
                progress.time_ms,
                progress.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn progress(&self, playlist_id: i64, vod_id: i64, kind: &str) -> Result<Option<Progress>> {
        let progress = self
            .conn
            .query_row(
                "SELECT playlist_id, vod_id, kind, time_ms, updated_at
                 FROM vod_progress
                 WHERE playlist_id = ?1 AND vod_id = ?2 AND kind = ?3",
                params![playlist_id, vod_id, kind],
                |row| {
                    Ok(Progress {
                        playlist_id: row.get(0)?,
                        vod_id: row.get(1)?,
                        kind: row.get(2)?,
                        time_ms: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(progress)
    }

    pub fn recent_progress(&self, limit: i64) -> Result<Vec<Progress>> {
        let mut stmt = self.conn.prepare(
            "SELECT playlist_id, vod_id, kind, time_ms, updated_at
             FROM vod_progress ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(Progress {
                playlist_id: row.get(0)?,
                vod_id: row.get(1)?,
                kind: row.get(2)?,
                time_ms: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn purge_progress_before(&self, timestamp: i64) -> Result<usize> {
        let deleted = self.conn.execute(
            "DELETE FROM vod_progress WHERE updated_at < ?1",
            params![timestamp],
        )?;
        Ok(deleted)
    }

    pub fn save_history(&self, entry: &HistoryEntry) -> Result<()> {
        self.conn.execute(
            "INSERT INTO history
             (playlist_id, item_id, kind, title, subtitle, image, position_ms,
              duration_ms, updated_at, series_id, season, episode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(playlist_id, item_id, kind) DO UPDATE SET
                title = excluded.title,
                subtitle = excluded.subtitle,
                image = excluded.image,
                position_ms = excluded.position_ms,
                duration_ms = excluded.duration_ms,
                updated_at = excluded.updated_at,
                series_id = excluded.series_id,
                season = excluded.season,
                episode = excluded.episode",
            params![
                entry.playlist_id,
                entry.item_id,
                entry.kind,
                entry.title,
                entry.subtitle,
                entry.image,
                entry.position_ms,
                entry.duration_ms,
                entry.updated_at,
                entry.series_id,
                entry.season,
                entry.episode
            ],
        )?;
        Ok(())
    }

    pub fn history(&self, playlist_id: i64, limit: i64) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT playlist_id, item_id, kind, title, subtitle, image,
                    position_ms, duration_ms, updated_at, series_id, season, episode
             FROM history WHERE playlist_id = ?1
             ORDER BY updated_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![playlist_id, limit], |row| {
            Ok(HistoryEntry {
                playlist_id: row.get(0)?,
                item_id: row.get(1)?,
                kind: row.get(2)?,
                title: row.get(3)?,
                subtitle: row.get(4)?,
                image: row.get(5)?,
                position_ms: row.get(6)?,
                duration_ms: row.get(7)?,
                updated_at: row.get(8)?,
                series_id: row.get(9)?,
                season: row.get(10)?,
                episode: row.get(11)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn history_for(
        &self,
        playlist_id: i64,
        item_id: i64,
        kind: &str,
    ) -> Result<Option<HistoryEntry>> {
        let entry = self
            .conn
            .query_row(
                "SELECT playlist_id, item_id, kind, title, subtitle, image,
                        position_ms, duration_ms, updated_at, series_id, season, episode
                 FROM history WHERE playlist_id = ?1 AND item_id = ?2 AND kind = ?3",
                params![playlist_id, item_id, kind],
                |row| {
                    Ok(HistoryEntry {
                        playlist_id: row.get(0)?,
                        item_id: row.get(1)?,
                        kind: row.get(2)?,
                        title: row.get(3)?,
                        subtitle: row.get(4)?,
                        image: row.get(5)?,
                        position_ms: row.get(6)?,
                        duration_ms: row.get(7)?,
                        updated_at: row.get(8)?,
                        series_id: row.get(9)?,
                        season: row.get(10)?,
                        episode: row.get(11)?,
                    })
                },
            )
            .optional()?;
        Ok(entry)
    }

    pub fn clear_history(&self, playlist_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM history WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        Ok(())
    }

    pub fn put_catalog_cache(&self, playlist_id: i64, kind: &str, payload: &str) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.conn.execute(
            "INSERT INTO catalog_cache (playlist_id, kind, fetched_at, payload)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(playlist_id, kind)
             DO UPDATE SET fetched_at = excluded.fetched_at, payload = excluded.payload",
            params![playlist_id, kind, now, payload],
        )?;
        Ok(())
    }

    pub fn catalog_cache(&self, playlist_id: i64, kind: &str) -> Result<Option<(i64, String)>> {
        let row = self
            .conn
            .query_row(
                "SELECT fetched_at, payload FROM catalog_cache
                 WHERE playlist_id = ?1 AND kind = ?2",
                params![playlist_id, kind],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist() -> Playlist {
        Playlist::xtream("http://panel", "Panel", "user", "pass")
    }

    #[test]
    fn roundtrip_de_listas() {
        let db = Database::open_in_memory().unwrap();
        let id = db.save_playlist(&playlist()).unwrap();
        assert!(id > 0);

        let mut loaded = db.list_playlists().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Panel");

        let mut edited = loaded.pop().unwrap();
        edited.name = "Otro".into();
        edited.stream_base = "http://stream.example:8080".into();
        db.save_playlist(&edited).unwrap();
        let reloaded = db.list_playlists().unwrap();
        assert_eq!(reloaded[0].name, "Otro");
        assert_eq!(reloaded[0].stream_base, "http://stream.example:8080");

        db.delete_playlist(id).unwrap();
        assert!(db.list_playlists().unwrap().is_empty());
    }

    #[test]
    fn una_sola_lista_por_defecto() {
        let db = Database::open_in_memory().unwrap();
        let a = db.save_playlist(&Playlist::new("http://a", "A")).unwrap();
        let b = db.save_playlist(&Playlist::new("http://b", "B")).unwrap();
        db.set_default(a).unwrap();
        db.set_default(b).unwrap();

        let loaded = db.list_playlists().unwrap();
        let defaults: Vec<_> = loaded.iter().filter(|p| p.is_default).collect();
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults[0].id, b);
    }

    #[test]
    fn favoritos_y_progreso() {
        let db = Database::open_in_memory().unwrap();
        let id = db.save_playlist(&playlist()).unwrap();

        assert!(db.toggle_favorite(id, 10).unwrap());
        assert!(!db.toggle_favorite(id, 10).unwrap());
        assert!(db.toggle_favorite(id, 11).unwrap());
        assert_eq!(db.favorite_ids(id).unwrap(), vec![11]);

        let progress = Progress {
            playlist_id: id,
            vod_id: 11,
            kind: "movie".into(),
            time_ms: 123_000,
            updated_at: 1_700_000_000,
        };
        db.save_progress(&progress).unwrap();
        let loaded = db.progress(id, 11, "movie").unwrap().unwrap();
        assert_eq!(loaded.time_ms, 123_000);

        db.save_progress(&Progress {
            time_ms: 200_000,
            ..progress.clone()
        })
        .unwrap();
        assert_eq!(db.progress(id, 11, "movie").unwrap().unwrap().time_ms, 200_000);
        assert_eq!(db.recent_progress(10).unwrap().len(), 1);
        assert_eq!(db.purge_progress_before(1_600_000_000).unwrap(), 0);
        assert_eq!(db.purge_progress_before(1_800_000_000).unwrap(), 1);
    }

    #[test]
    fn historial_y_resume() {
        let db = Database::open_in_memory().unwrap();
        let id = db.save_playlist(&playlist()).unwrap();
        let entry = HistoryEntry {
            playlist_id: id,
            item_id: 42,
            kind: "movie".into(),
            title: "Peli".into(),
            subtitle: Some("2026".into()),
            image: Some("http://img".into()),
            position_ms: 90_000,
            duration_ms: 600_000,
            updated_at: 1_700_000_000,
            series_id: None,
            season: None,
            episode: None,
        };
        db.save_history(&entry).unwrap();
        let loaded = db.history_for(id, 42, "movie").unwrap().unwrap();
        assert_eq!(loaded.position_ms, 90_000);
        assert_eq!(db.history(id, 10).unwrap().len(), 1);

        db.save_history(&HistoryEntry {
            position_ms: 120_000,
            updated_at: 1_700_000_100,
            ..entry
        })
        .unwrap();
        assert_eq!(
            db.history_for(id, 42, "movie").unwrap().unwrap().position_ms,
            120_000
        );
        db.clear_history(id).unwrap();
        assert!(db.history(id, 10).unwrap().is_empty());
    }

    #[test]
    fn historial_de_series_con_metadatos() {
        let db = Database::open_in_memory().unwrap();
        let id = db.save_playlist(&playlist()).unwrap();
        let entry = HistoryEntry {
            playlist_id: id,
            item_id: 4615_0001_0001,
            kind: "series".into(),
            title: "Otra serie T1E01".into(),
            subtitle: Some("Otra serie".into()),
            image: None,
            position_ms: 30_000,
            duration_ms: 2_700_000,
            updated_at: 1_700_000_000,
            series_id: Some(4615),
            season: Some(1),
            episode: Some(1),
        };
        db.save_history(&entry).unwrap();
        let loaded = db
            .history_for(id, entry.item_id, "series")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.series_id, Some(4615));
        assert_eq!(loaded.season, Some(1));
        assert_eq!(loaded.episode, Some(1));
        assert_eq!(loaded.position_ms, 30_000);
    }

    #[test]
    fn cache_de_catalogo() {
        let db = Database::open_in_memory().unwrap();
        let id = db.save_playlist(&playlist()).unwrap();
        db.put_catalog_cache(id, "live", "[1,2,3]").unwrap();
        let (fetched_at, payload) = db.catalog_cache(id, "live").unwrap().unwrap();
        assert!(fetched_at > 0);
        assert_eq!(payload, "[1,2,3]");
    }
}
