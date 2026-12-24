//! corpus.sqlite migrations. Each step runs in one transaction; `meta.schema_v` records the result.

use rusqlite::{params, Connection, OptionalExtension};

/// Ordered migrations: `(version reached, sql)`.
pub const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../migrations/0001_corpus.sql")),
    (2, include_str!("../migrations/0002_corpus.sql")),
    (3, include_str!("../migrations/0003_corpus.sql")),
];

/// Rust work that finishes a SQL step inside the same transaction.
fn finish_step(conn: &Connection, version: u32) -> rusqlite::Result<()> {
    match version {
        3 => finish_v3(conn),
        _ => Ok(()),
    }
}

/// v3: f16 vectors become int8 (`chunk_vec_v3` replaces `chunk_vec`), and every transcript gets
/// its MinHash signature and LSH bands.
fn finish_v3(conn: &Connection) -> rusqlite::Result<()> {
    {
        let mut read = conn.prepare("SELECT chunk_id, model_id, dim, vfull FROM chunk_vec")?;
        let mut write = conn.prepare(
            "INSERT INTO chunk_vec_v3(chunk_id, model_id, dim, scale, v) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut rows = read.query([])?;
        while let Some(row) = rows.next()? {
            let chunk_id: i64 = row.get(0)?;
            let model_id: String = row.get(1)?;
            let dim: i64 = row.get(2)?;
            let vfull: Vec<u8> = row.get(3)?;
            if vfull.len() != dim.max(0) as usize * 2 {
                continue;
            }
            let values: Vec<f32> = vfull
                .chunks_exact(2)
                .map(|pair| crate::vectors::f16_to_f32(u16::from_le_bytes([pair[0], pair[1]])))
                .collect();
            let (v, scale) = crate::vectors::quantize_scaled(&values);
            let bytes: Vec<u8> = v.iter().map(|x| *x as u8).collect();
            write.execute(params![chunk_id, model_id, dim, f64::from(scale), bytes])?;
        }
    }
    conn.execute_batch(
        "DROP TABLE chunk_vec;
         ALTER TABLE chunk_vec_v3 RENAME TO chunk_vec;
         CREATE INDEX IF NOT EXISTS chunk_vec_model ON chunk_vec(model_id);
         CREATE INDEX IF NOT EXISTS chunk_vec_shadow_model ON chunk_vec_shadow(model_id);",
    )?;
    let transcripts: Vec<(String, Option<String>)> = {
        let mut stmt = conn.prepare("SELECT id, language FROM transcript")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (id, language) in transcripts {
        let texts: Vec<String> = {
            let mut stmt =
                conn.prepare("SELECT text FROM segment WHERE transcript_id = ?1 ORDER BY idx")?;
            let rows = stmt.query_map(params![id], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        crate::sqlite::write_minhash(conn, &id, &texts.join(" "), language.as_deref())?;
    }
    Ok(())
}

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
            finish_step(conn, version + 1)?;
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
        assert_eq!(stored_version(&conn).unwrap(), 3);
        // Running again is a no-op.
        assert_eq!(migrate(&conn).unwrap(), 3);
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('chunk_vec')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(cols.contains(&"v".to_string()));
        assert!(cols.contains(&"scale".to_string()));
        assert!(!cols.contains(&"vfull".to_string()));
        assert!(cols.contains(&"model_id".to_string()));
    }

    #[test]
    fn upgrades_a_v1_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0].1).unwrap();
        conn.execute("INSERT INTO meta(key, value) VALUES ('schema_v', '1')", [])
            .unwrap();
        assert_eq!(migrate(&conn).unwrap(), 3);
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
