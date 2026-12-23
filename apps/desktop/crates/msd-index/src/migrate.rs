//! Schema migrations. Version 1 is the initial corpus schema.

use crate::schema::{CORPUS_SCHEMA, SCHEMA_V};

pub fn current_schema_version() -> u32 {
    SCHEMA_V
}

pub fn migration_sql(from_version: u32) -> Option<&'static str> {
    if from_version == 0 {
        Some(CORPUS_SCHEMA)
    } else {
        None
    }
}

pub fn migration_file_sql() -> &'static str {
    include_str!("../migrations/0001_corpus.sql")
}
