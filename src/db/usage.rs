//! Aggregated usage counters (0.3.7, D61): sessions to tty.directory's own ssh and telnet
//! interfaces per day (with unique clients), and connect-command copies per listing per day.
//!
//! Unique clients: SHA-256 of a random per-day salt and the client IP. The salt and the
//! hashes exist only for the current UTC day; the first session of a new day deletes the
//! previous day's salt and hashes, so yesterday's clients can't be linked to anything. The
//! IP itself is never stored.

use std::net::IpAddr;

use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::domain::text::ymd;

/// Counts one session (`via`: "ssh" or "telnet") at `now`.
pub async fn record_session(
    pool: &SqlitePool,
    now: i64,
    ip: IpAddr,
    via: &str,
) -> sqlx::Result<()> {
    let day = ymd(now);
    let mut tx = super::begin_write(pool).await?;
    // Yesterday's salt and hashes go as soon as a new day starts.
    sqlx::query("DELETE FROM usage_salt WHERE day <> ?")
        .bind(&day)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM usage_clients_today WHERE day <> ?")
        .bind(&day)
        .execute(&mut *tx)
        .await?;
    let salt: Option<Vec<u8>> = sqlx::query_scalar("SELECT salt FROM usage_salt WHERE day = ?")
        .bind(&day)
        .fetch_optional(&mut *tx)
        .await?;
    let salt = match salt {
        Some(s) => s,
        None => {
            let mut s = vec![0u8; 32];
            getrandom::fill(&mut s).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
            sqlx::query("INSERT INTO usage_salt (day, salt) VALUES (?, ?)")
                .bind(&day)
                .bind(&s)
                .execute(&mut *tx)
                .await?;
            s
        }
    };
    let client = client_hash(&salt, ip);
    let new_client =
        sqlx::query("INSERT OR IGNORE INTO usage_clients_today (day, client) VALUES (?, ?)")
            .bind(&day)
            .bind(client.as_slice())
            .execute(&mut *tx)
            .await?
            .rows_affected();
    sqlx::query(
        "INSERT INTO terminal_daily (day, sessions, ssh, telnet, unique_clients)
         VALUES (?1, 1, ?2, ?3, ?4)
         ON CONFLICT(day) DO UPDATE SET sessions = sessions + 1, ssh = ssh + ?2,
           telnet = telnet + ?3, unique_clients = unique_clients + ?4",
    )
    .bind(&day)
    .bind(i64::from(via == "ssh"))
    .bind(i64::from(via == "telnet"))
    .bind(new_client as i64)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// SHA-256(salt || canonical IP text). IPv4-mapped IPv6 counts as the IPv4 address.
pub fn client_hash(salt: &[u8], ip: IpAddr) -> [u8; 32] {
    let ip = match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    let mut h = Sha256::new();
    h.update(salt);
    h.update(ip.to_string().as_bytes());
    h.finalize().into()
}

/// Counts one connect-command copy for a public listing. `false` when there's no such
/// listing (nothing is counted).
pub async fn record_copy(pool: &SqlitePool, slug: &str, now: i64) -> sqlx::Result<bool> {
    let r = sqlx::query(
        "INSERT INTO copies_daily (app_id, day, copies)
         SELECT id, ?, 1 FROM apps WHERE slug = ? AND state IN ('live', 'dormant')
         ON CONFLICT(app_id, day) DO UPDATE SET copies = copies + 1",
    )
    .bind(ymd(now))
    .bind(slug)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() > 0)
}

/// One day's numbers for the admin stats page.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Day {
    pub day: String,
    pub sessions: i64,
    pub ssh: i64,
    pub telnet: i64,
    pub unique_clients: i64,
    pub copies: i64,
}

/// The last `days` days (newest first), with zeros for days without sessions or copies.
pub async fn daily(pool: &SqlitePool, now: i64, days: i64) -> sqlx::Result<Vec<Day>> {
    let from = ymd(now - (days - 1) * 86400);
    let mut rows: Vec<Day> = sqlx::query_as(
        "SELECT d.day, COALESCE(t.sessions, 0) AS sessions, COALESCE(t.ssh, 0) AS ssh,
                COALESCE(t.telnet, 0) AS telnet, COALESCE(t.unique_clients, 0) AS unique_clients,
                COALESCE((SELECT SUM(c.copies) FROM copies_daily c WHERE c.day = d.day), 0) AS copies
         FROM (SELECT day FROM terminal_daily WHERE day >= ?1
               UNION SELECT day FROM copies_daily WHERE day >= ?1) d
         LEFT JOIN terminal_daily t ON t.day = d.day
         ORDER BY d.day DESC",
    )
    .bind(&from)
    .fetch_all(pool)
    .await?;
    rows.truncate(days as usize);
    Ok(rows)
}

/// One month's totals (unique clients are summed per day: a client seen on two days counts
/// twice, since days can't be linked).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Month {
    pub month: String,
    pub sessions: i64,
    pub daily_unique_clients: i64,
    pub copies: i64,
}

pub async fn monthly(pool: &SqlitePool) -> sqlx::Result<Vec<Month>> {
    sqlx::query_as(
        "SELECT m.month,
                COALESCE((SELECT SUM(sessions) FROM terminal_daily WHERE substr(day, 1, 7) = m.month), 0) AS sessions,
                COALESCE((SELECT SUM(unique_clients) FROM terminal_daily WHERE substr(day, 1, 7) = m.month), 0) AS daily_unique_clients,
                COALESCE((SELECT SUM(copies) FROM copies_daily WHERE substr(day, 1, 7) = m.month), 0) AS copies
         FROM (SELECT substr(day, 1, 7) AS month FROM terminal_daily
               UNION SELECT substr(day, 1, 7) FROM copies_daily) m
         ORDER BY m.month DESC",
    )
    .fetch_all(pool)
    .await
}

/// Listings by connect copies over the last `days` days, most first.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Copied {
    pub slug: String,
    pub name: String,
    pub copies: i64,
}

pub async fn top_copied(
    pool: &SqlitePool,
    now: i64,
    days: i64,
    limit: i64,
) -> sqlx::Result<Vec<Copied>> {
    sqlx::query_as(
        "SELECT a.slug, a.name, SUM(c.copies) AS copies FROM copies_daily c
         JOIN apps a ON a.id = c.app_id WHERE c.day >= ?
         GROUP BY c.app_id ORDER BY copies DESC, a.name LIMIT ?",
    )
    .bind(ymd(now - (days - 1) * 86400))
    .bind(limit)
    .fetch_all(pool)
    .await
}
