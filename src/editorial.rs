//! `ttyd editorial FILE.csv` (0.3.6, D58): English names and editorial descriptions for
//! listings, written by tty.directory from sources. Columns: `slug`, `name_en`,
//! `description`, `sources` (http(s) URLs separated by spaces; required with a description).
//! Empty cells change nothing.
//!
//! An owner's description (`description_source = 'owner'`) is never overwritten: the claimed
//! or submitted text always wins. Every row is sanitized (CLAUDE.md) and each change goes to
//! the listing change log without a user.

use std::io::Read;

use serde::Deserialize;
use sqlx::SqlitePool;

use crate::domain::labels::safe_url;
use crate::sanitize::{clean_line, clean_multiline};

/// Longest description the database takes.
pub const MAX_DESCRIPTION: usize = 1000;
/// Longest English name the database takes.
pub const MAX_NAME_EN: usize = 80;

#[derive(Debug, Deserialize)]
struct Row {
    slug: String,
    #[serde(default)]
    name_en: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    sources: String,
}

/// One row, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub slug: String,
    pub name_en: Option<String>,
    pub description: Option<String>,
    /// One URL per line, for `apps.description_refs`.
    pub refs: Option<String>,
}

/// Checks one row: sanitized text within the limits, every source a plain http(s) URL, and
/// at least one source with a description (D58: only facts with a source).
pub fn check(slug: &str, name_en: &str, description: &str, sources: &str) -> Result<Entry, String> {
    let slug = clean_line(slug);
    if slug.is_empty() {
        return Err("no slug".into());
    }
    let name_en = clean_line(name_en);
    if name_en.chars().count() > MAX_NAME_EN {
        return Err(format!("name_en is longer than {MAX_NAME_EN} characters"));
    }
    let description = clean_multiline(description);
    if description.chars().count() > MAX_DESCRIPTION {
        return Err(format!(
            "description is longer than {MAX_DESCRIPTION} characters"
        ));
    }
    let mut refs = Vec::new();
    for s in sources.split_whitespace() {
        match safe_url(s) {
            Some(u) => refs.push(u),
            None => return Err(format!("not an http(s) URL: {}", clean_line(s))),
        }
    }
    if !description.is_empty() && refs.is_empty() {
        return Err("a description needs at least one source".into());
    }
    let refs = refs.join("\n");
    if refs.len() > 4000 {
        return Err("sources are longer than 4000 characters".into());
    }
    Ok(Entry {
        slug,
        name_en: (!name_en.is_empty()).then_some(name_en),
        description: (!description.is_empty()).then_some(description),
        refs: (!refs.is_empty()).then_some(refs),
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub described: usize,
    pub named: usize,
    /// Slugs whose owner-written description was kept.
    pub kept_owner: Vec<String>,
    pub unchanged: usize,
    /// (line, slug or "", why).
    pub invalid: Vec<(usize, String, String)>,
    pub unknown: Vec<String>,
}

impl Report {
    pub fn render(&self) -> String {
        let mut s = format!(
            "descriptions written: {}\nEnglish names set: {}\nunchanged: {}\nowner descriptions kept: {}\nunknown slugs: {}\ninvalid rows: {}\n",
            self.described,
            self.named,
            self.unchanged,
            self.kept_owner.len(),
            self.unknown.len(),
            self.invalid.len()
        );
        for k in &self.kept_owner {
            s.push_str(&format!("  kept owner description: {k}\n"));
        }
        for u in &self.unknown {
            s.push_str(&format!("  unknown slug: {u}\n"));
        }
        for (line, slug, why) in &self.invalid {
            s.push_str(&format!("  line {line} {slug}: {why}\n"));
        }
        s
    }
}

/// A listing as it stands: id, name_en, description, description_source.
type Current = (i64, Option<String>, Option<String>, Option<String>);

/// Applies the file. `dry_run`: check every row and report, write nothing.
pub async fn run(
    pool: &SqlitePool,
    reader: impl Read,
    dry_run: bool,
    now: i64,
) -> anyhow::Result<Report> {
    let mut report = Report::default();
    let mut csv = csv::ReaderBuilder::new()
        .flexible(false)
        .from_reader(reader);
    for (i, row) in csv.deserialize::<Row>().enumerate() {
        let line = i + 2;
        let row = match row {
            Ok(r) => r,
            Err(e) => {
                report.invalid.push((line, String::new(), e.to_string()));
                continue;
            }
        };
        let e = match check(&row.slug, &row.name_en, &row.description, &row.sources) {
            Ok(e) => e,
            Err(why) => {
                report.invalid.push((line, clean_line(&row.slug), why));
                continue;
            }
        };
        let current: Option<Current> = sqlx::query_as(
            "SELECT id, name_en, description, description_source FROM apps WHERE slug = ?",
        )
        .bind(&e.slug)
        .fetch_optional(pool)
        .await?;
        let Some((id, name_en, description, source)) = current else {
            report.unknown.push(e.slug);
            continue;
        };
        let mut changed = false;
        if dry_run {
            if e.name_en.is_some() && e.name_en != name_en {
                report.named += 1;
                changed = true;
            }
            if e.description.is_some() {
                if source.as_deref() == Some("owner") {
                    report.kept_owner.push(e.slug.clone());
                } else if e.description != description {
                    report.described += 1;
                    changed = true;
                }
            }
            if !changed {
                report.unchanged += 1;
            }
            continue;
        }
        let mut tx = crate::db::begin_write(pool).await?;
        if let Some(en) = &e.name_en
            && Some(en) != name_en.as_ref()
        {
            sqlx::query("UPDATE apps SET name_en = ?, updated_at = ? WHERE id = ?")
                .bind(en)
                .bind(now)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            report.named += 1;
            changed = true;
        }
        if let Some(d) = &e.description {
            // Never an owner's description, checked again inside the transaction.
            let r = sqlx::query(
                "UPDATE apps SET description = ?, description_source = 'editorial',
                        description_refs = ?, updated_at = ?
                 WHERE id = ? AND (description_source IS NULL OR description_source = 'editorial')
                   AND (description IS NOT ? OR description_refs IS NOT ?)",
            )
            .bind(d)
            .bind(&e.refs)
            .bind(now)
            .bind(id)
            .bind(d)
            .bind(&e.refs)
            .execute(&mut *tx)
            .await?;
            if r.rows_affected() == 1 {
                if description.as_ref() != Some(d) {
                    sqlx::query(
                        "INSERT INTO listing_changes (app_id, at, user_id, field, old_value, new_value)
                         VALUES (?, ?, NULL, 'description', ?, ?)",
                    )
                    .bind(id)
                    .bind(now)
                    .bind(&description)
                    .bind(d)
                    .execute(&mut *tx)
                    .await?;
                }
                report.described += 1;
                changed = true;
            } else if source.as_deref() == Some("owner") {
                report.kept_owner.push(e.slug.clone());
            }
        }
        tx.commit().await?;
        if !changed {
            report.unchanged += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_checked() {
        let ok = check(
            "pkuxkx",
            "Peking University Xiake Xing",
            "Chinese wuxia MUD.",
            "https://example.org/a http://example.org/b",
        )
        .unwrap();
        assert_eq!(
            ok.refs.as_deref(),
            Some("https://example.org/a\nhttp://example.org/b")
        );
        assert_eq!(
            check("x", "", "A MUD.", "").unwrap_err(),
            "a description needs at least one source"
        );
        assert!(check("x", "", "", "javascript:alert(1)").is_err());
        assert!(check("x", "", &"a".repeat(1001), "https://e.org").is_err());
        assert!(check("", "", "", "").is_err());
        // Sanitized: control characters go.
        let e = check("x", "Na\u{1b}[31mme", "", "").unwrap();
        assert!(!e.name_en.unwrap().contains('\u{1b}'));
        // Only a name: no source needed.
        assert!(check("x", "Name", "", "").is_ok());
    }
}
