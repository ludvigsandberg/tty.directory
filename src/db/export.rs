//! Extra fields for the sitemap, `/listings.json` and JSON-LD (D35) that the listing rows
//! don't carry. Visibility is never decided here: callers join these onto rows from
//! `db::listing` (which applies the state and D20 ban rules) by slug.

use std::collections::HashMap;

use sqlx::{FromRow, SqlitePool};

#[derive(Debug, Clone, Default, PartialEq, Eq, FromRow)]
pub struct Extra {
    pub slug: String,
    pub description: Option<String>,
    pub homepage_url: Option<String>,
    pub source_url: Option<String>,
    pub terminal_notes: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub verified_owner: bool,
}

/// Extras for every live or dormant app, by slug.
pub async fn extras(pool: &SqlitePool) -> sqlx::Result<HashMap<String, Extra>> {
    let rows: Vec<Extra> = sqlx::query_as(
        "SELECT slug, description, homepage_url, source_url, terminal_notes, created_at, updated_at,
                (owner_id IS NOT NULL AND owner_verified_at IS NOT NULL) AS verified_owner
         FROM apps WHERE state IN ('live', 'dormant')",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|e| (e.slug.clone(), e)).collect())
}
