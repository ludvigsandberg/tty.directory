//! Seed importer (SPEC §17): `ttyd import <file.csv> [--dry-run]`.
//!
//! Each row: parse → validate (sanitizes) → dedupe → `net_guard` validation → create as
//! `verifying` with `imported = 1`, or re-verify a rejected imported row (D16).
//! Descriptions and taglines are never imported (there are no columns for them).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Read;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::db::apps;
use crate::domain::validate::{AppInput, validate};
use crate::domain::{Protocol, State, now};
use crate::net_guard::{Guard, Resolve};
use crate::sanitize::for_terminal;

/// The CSV header (§17). `terminal_notes` (M9.5) and `source` (0.3.2: where the row came
/// from, e.g. `muindex`, shown to admins) are optional: files with the first ten or eleven
/// columns are still accepted.
pub const COLUMNS: &[&str] = &[
    "name",
    "kind",
    "protocol",
    "host",
    "port",
    "access",
    "homepage_url",
    "ssh_user",
    "tags",
    "multi_user",
    "terminal_notes",
    "source",
];

/// The columns every file must have, in this order.
const REQUIRED: usize = 10;

/// A `source` value: lowercase source names separated by `;` ("lociterm;muindex").
fn valid_source(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.split(';').all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

#[derive(Debug, Deserialize)]
struct Row {
    name: String,
    kind: String,
    protocol: String,
    host: String,
    port: String,
    access: String,
    homepage_url: String,
    ssh_user: String,
    tags: String,
    multi_user: String,
    #[serde(default)]
    terminal_notes: String,
    #[serde(default)]
    source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Reverify,
    Duplicate,
    Invalid,
    Blocked,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Reverify => "reverify",
            Outcome::Duplicate => "duplicate",
            Outcome::Invalid => "invalid",
            Outcome::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RowResult {
    /// 1-based line number in the file (header is line 1).
    pub line: u64,
    pub name: String,
    pub endpoint: String,
    pub outcome: Outcome,
    /// Reason for duplicate / invalid / blocked; slug for created / reverify.
    pub detail: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub dry_run: bool,
    pub rows: Vec<RowResult>,
}

impl Report {
    pub fn count(&self, o: Outcome) -> usize {
        self.rows.iter().filter(|r| r.outcome == o).count()
    }

    /// Plain-ASCII summary for the terminal. All untrusted text goes through `for_terminal`.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let names: Vec<String> = self
            .rows
            .iter()
            .map(|r| for_terminal(&r.name).chars().take(32).collect())
            .collect();
        let endpoints: Vec<String> = self
            .rows
            .iter()
            .map(|r| for_terminal(&r.endpoint))
            .collect();
        let name_w = names.iter().map(String::len).max().unwrap_or(4).max(4);
        let ep_w = endpoints.iter().map(String::len).max().unwrap_or(0).min(48);
        for ((r, name), endpoint) in self.rows.iter().zip(&names).zip(&endpoints) {
            let line = format!(
                "line {:<4} {:<9}  {:<name_w$}  {:<ep_w$}  {}",
                r.line,
                r.outcome.label(),
                name,
                endpoint,
                for_terminal(&r.detail),
            );
            let _ = writeln!(out, "{}", line.trim_end());
        }
        let _ = writeln!(
            out,
            "\n{} created, {} reverify, {} duplicate, {} invalid, {} blocked{}",
            self.count(Outcome::Created),
            self.count(Outcome::Reverify),
            self.count(Outcome::Duplicate),
            self.count(Outcome::Invalid),
            self.count(Outcome::Blocked),
            if self.dry_run {
                " (dry run: nothing written)"
            } else {
                ""
            },
        );
        out
    }
}

/// One CSV row after parsing and validation (sanitized). Shared by `import` and
/// `probe-csv`, so both judge rows the same way.
#[derive(Debug)]
pub struct ParsedRow {
    /// 1-based line number in the file (header is line 1).
    pub line: u64,
    pub name: String,
    /// `host:port` as written, for rows that don't validate.
    pub raw_endpoint: String,
    /// The validated app, or the reasons it's invalid.
    pub app: std::result::Result<crate::domain::validate::ValidApp, String>,
    /// The `source` column, if given (validated).
    pub source: Option<String>,
}

/// Reads and validates every row. Fails only on an unreadable file or a wrong header.
pub fn parse(input: impl Read) -> Result<Vec<ParsedRow>> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .flexible(false)
        .from_reader(input);
    let headers: Vec<String> = reader
        .headers()
        .context("reading CSV header")?
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();
    if !(REQUIRED..=COLUMNS.len()).any(|n| headers == COLUMNS[..n]) {
        bail!(
            "CSV header must be exactly: {}\n(source, then terminal_notes, may be left out; got: {})",
            COLUMNS.join(","),
            headers.join(",")
        );
    }
    reader.set_headers(csv::StringRecord::from(COLUMNS[..headers.len()].to_vec()));

    let mut out = Vec::new();
    for (i, record) in reader.records().enumerate() {
        let line = i as u64 + 2;
        let row: Row = match record.and_then(|r| r.deserialize(None)) {
            Ok(r) => r,
            Err(e) => {
                out.push(ParsedRow {
                    line,
                    name: "?".into(),
                    raw_endpoint: String::new(),
                    app: Err(format!("unreadable row: {e}")),
                    source: None,
                });
                continue;
            }
        };
        let source = (!row.source.is_empty()).then(|| row.source.clone());
        if source.as_deref().is_some_and(|s| !valid_source(s)) {
            out.push(ParsedRow {
                line,
                name: row.name.clone(),
                raw_endpoint: format!("{}:{}", row.host, row.port),
                app: Err("source: lowercase names separated by ';', at most 64 characters".into()),
                source: None,
            });
            continue;
        }
        let input = AppInput {
            name: row.name.clone(),
            kind: row.kind,
            protocol: row.protocol,
            host: row.host.clone(),
            port: row.port.clone(),
            access: row.access,
            ssh_user: row.ssh_user,
            homepage_url: row.homepage_url,
            tags: row.tags.split(';').map(str::to_string).collect(),
            multi_user: row.multi_user,
            terminal_notes: row.terminal_notes,
            ..Default::default()
        };
        out.push(ParsedRow {
            line,
            name: row.name.clone(),
            raw_endpoint: format!("{}:{}", row.host, row.port),
            app: validate(&input).map_err(|errs| {
                errs.iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            }),
            source,
        });
    }
    Ok(out)
}

/// Runs the import. `pool` must be read-only-safe when `dry_run` (nothing is written).
pub async fn run<R: Resolve>(
    pool: &SqlitePool,
    guard: &Guard<R>,
    input: impl Read,
    dry_run: bool,
) -> Result<Report> {
    let parsed = parse(input)?;
    let mut report = Report {
        dry_run,
        rows: Vec::new(),
    };
    // Endpoints claimed earlier in this file → line number. Needed for dry runs, where
    // nothing is written, and to give a clearer reason in real runs.
    let mut seen: HashMap<(Protocol, String, u16), u64> = HashMap::new();

    for p in parsed {
        let line = p.line;
        let mut result = |name: &str, endpoint: String, outcome, detail: String| {
            report.rows.push(RowResult {
                line,
                name: name.to_string(),
                endpoint,
                outcome,
                detail,
            })
        };
        let app = match p.app {
            Ok(a) => a,
            Err(detail) => {
                result(&p.name, p.raw_endpoint, Outcome::Invalid, detail);
                continue;
            }
        };
        let host = app.host.as_string();
        let endpoint = format!("{} {}:{}", app.protocol, host, app.port);
        let key = (app.protocol, host.clone(), app.port);

        if let Some(first) = seen.get(&key) {
            result(
                &app.name,
                endpoint,
                Outcome::Duplicate,
                format!("same endpoint as line {first}"),
            );
            continue;
        }
        let matches = apps::find_by_endpoint(pool, app.protocol, &host, app.port).await?;
        if let Some(live) = matches.iter().find(|m| m.state != State::Rejected) {
            result(
                &app.name,
                endpoint,
                Outcome::Duplicate,
                format!("already listed as {}", live.slug),
            );
            continue;
        }
        // Only rejected rows (or none) remain. Re-verify the most recent imported one.
        let reverify = matches.iter().rev().find(|m| m.imported);

        if let Err(e) = guard.validate(&host, app.port).await {
            let outcome = if e.is_blocked() {
                Outcome::Blocked
            } else {
                Outcome::Invalid
            };
            result(&app.name, endpoint, outcome, e.to_string());
            continue;
        }
        seen.insert(key, line);

        if dry_run {
            match reverify {
                Some(m) => result(
                    &app.name,
                    endpoint,
                    Outcome::Reverify,
                    format!("would re-verify {}", m.slug),
                ),
                None => result(&app.name, endpoint, Outcome::Created, "would create".into()),
            }
            continue;
        }

        // IMMEDIATE takes the write lock up front. A plain (deferred) transaction reads (the
        // slug check) and then writes; if the running server commits in between, SQLite
        // can't upgrade it and fails at once with "database is locked" instead of waiting
        // out the busy timeout (seen in production, 0.3.2, with probes writing).
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let written = match reverify {
            Some(m) => apps::reverify(&mut tx, m.id, now())
                .await
                .map(|changed| (changed, m.slug.clone())),
            None => apps::insert_verifying(&mut tx, &app, true, None, now())
                .await
                .map(|(_, slug)| (true, slug)),
        };
        // 0.3.2: where the row came from (a re-verified row keeps an earlier source).
        let written = match (written, &p.source) {
            (Ok((true, slug)), Some(source)) => sqlx::query(
                "UPDATE apps SET import_source = COALESCE(import_source, ?) WHERE slug = ?",
            )
            .bind(source)
            .bind(&slug)
            .execute(&mut *tx)
            .await
            .map(|_| (true, slug)),
            (w, _) => w,
        };
        match written {
            Ok((true, slug)) => {
                tx.commit().await?;
                let outcome = if reverify.is_some() {
                    Outcome::Reverify
                } else {
                    Outcome::Created
                };
                result(&app.name, endpoint, outcome, slug);
            }
            // Raced with another writer: the row changed state, or another app took the endpoint.
            Ok((false, _)) => result(
                &app.name,
                endpoint,
                Outcome::Duplicate,
                "changed during import".into(),
            ),
            Err(e) if apps::is_unique_violation(&e) => result(
                &app.name,
                endpoint,
                Outcome::Duplicate,
                "already listed".into(),
            ),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(report)
}
