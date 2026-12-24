//! corpus.sqlite migrations. Each step runs in one transaction; `meta.schema_v` records the result.

use rusqlite::{params, Connection, OptionalExtension};

/// Ordered migrations: `(version reached, sql)`.
pub const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../migrations/0001_corpus.sql")),
    (2, include_str!("../migrations/0002_corpus.sql")),
];

pub fn current_schema_version() -> u32 {
    MIGRATIONS.last().map(|(v, _)| *v).unwrap_or(0)
}

/// SQL that moves a database from `from_version` to the next version, if any.
pub fn migration_sql(from_version: u32) -> Option<&'static str> {
    MIGRATIONS
        .iter()
        .find(|(version, _)| *version == from_version + 1)
        .map(|(_, sql)| *sql)
}

pub fn migration_file_sql() -> &'static str {
    MIGRATIONS[0].1
}

/// Schema version stored in `meta`, or 0 for a new file.
pub fn stored_version(conn: &Connection) -> Result<u32, String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )
    .map_err(|err| err.to_string())?;
    let value: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'schema_v'", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|err| err.to_string())?;
    Ok(value.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// Apply every pending migration. A failed step rolls back and leaves the previous version.
pub fn migrate(conn: &Connection) -> Result<u32, String> {
    let mut version = stored_version(conn)?;
    let target = current_schema_version();
    if version > target {
        return Err(format!(
            "This library was written by a newer MuteScroll Desktop (schema {version}). Update the app."
        ));
    }
    while version < target {
        let sql =
            migration_sql(version).ok_or_else(|| format!("No migration from schema {version}"))?;
        conn.execute_batch("BEGIN IMMEDIATE;")
            .map_err(|err| err.to_string())?;
        let step = conn.execute_batch(sql).and_then(|_| {
            conn.execute(
                "INSERT INTO meta(key, value) VALUES ('schema_v', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![(version + 1).to_string()],
            )
        });
        if let Err(err) = step {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(format!("Migration to schema {} failed: {err}", version + 1));
        }
        conn.execute_batch("COMMIT;")
            .map_err(|err| err.to_string())?;
        version += 1;
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_a_new_database_to_the_latest_version() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(stored_version(&conn).unwrap(), 0);
        assert_eq!(migrate(&conn).unwrap(), current_schema_version());
        assert_eq!(stored_version(&conn).unwrap(), 2);
        // Running again is a no-op.
        assert_eq!(migrate(&conn).unwrap(), 2);
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('chunk_vec')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(cols.contains(&"vfull".to_string()));
        assert!(cols.contains(&"model_id".to_string()));
    }

    #[test]
    fn upgrades_a_v1_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0].1).unwrap();
        conn.execute("INSERT INTO meta(key, value) VALUES ('schema_v', '1')", [])
            .unwrap();
        assert_eq!(migrate(&conn).unwrap(), 2);
    }

    #[test]
    fn refuses_a_newer_schema() {
        let conn = Connection::open_in_memory().unwrap();
        stored_version(&conn).unwrap();
        conn.execute("INSERT INTO meta(key, value) VALUES ('schema_v', '99')", [])
            .unwrap();
        assert!(migrate(&conn).is_err());
    }
}
