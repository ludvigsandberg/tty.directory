//! The expanded listing's history chart (0.3.0): one indexed query per request.
//!
//! One statement returns tagged rows: the app's oldest data point (`o`), and either raw rows
//! (`p` player samples, `c` checks per hour) for 24h/7d or daily rows (`P` players_daily,
//! `U` daily_uptime) for longer ranges. The app is found by its unique slug inside the same
//! statement, and every part reads through an index that starts with `app_id`:
//! `checks_app_time`, and the primary keys of `player_samples`, `players_daily` and
//! `daily_uptime`. The caller has already checked that the app is public (cached listing).

use sqlx::SqlitePool;

use crate::domain::range::{Range, Rows};
use crate::domain::text::ymd;

/// The app, and its oldest data point: a MIN over each table's (app_id, time) index.
macro_rules! head {
    () => {
        "WITH a(id) AS (SELECT id FROM apps WHERE slug = ?1)
         SELECT 'o', MIN(x), 0, 0, 0, 0 FROM (
           SELECT MIN(checked_at) AS x FROM checks WHERE app_id = (SELECT id FROM a)
           UNION ALL SELECT MIN(sampled_at) FROM player_samples WHERE app_id = (SELECT id FROM a)
           UNION ALL SELECT CAST(strftime('%s', MIN(day)) AS INTEGER) FROM daily_uptime WHERE app_id = (SELECT id FROM a)
           UNION ALL SELECT CAST(strftime('%s', MIN(day)) AS INTEGER) FROM players_daily WHERE app_id = (SELECT id FROM a))"
    };
}

const RAW_SQL: &str = concat!(
    head!(),
    " UNION ALL SELECT 'p', sampled_at, players, 0, 0, 0 FROM player_samples
        WHERE app_id = (SELECT id FROM a) AND sampled_at >= ?2
      UNION ALL SELECT 'c', (checked_at / 3600) * 3600, COUNT(*), SUM(ok), 0, 0 FROM checks
        WHERE app_id = (SELECT id FROM a) AND checked_at >= ?2 GROUP BY checked_at / 3600"
);

const DAILY_SQL: &str = concat!(
    head!(),
    " UNION ALL SELECT 'P', CAST(strftime('%s', day) AS INTEGER), samples, players_sum, players_min, players_max
        FROM players_daily WHERE app_id = (SELECT id FROM a) AND day >= ?3
      UNION ALL SELECT 'U', CAST(strftime('%s', day) AS INTEGER), checks_total, checks_ok, 0, 0
        FROM daily_uptime WHERE app_id = (SELECT id FROM a) AND day >= ?3"
);

type Row = (String, Option<i64>, i64, i64, i64, i64);

/// The rows for the app `slug` and `range` at `now`. `oldest` comes back with them, so the
/// caller can decide which ranges to offer; for All the daily rows start at the first day.
pub async fn rows(pool: &SqlitePool, slug: &str, range: Range, now: i64) -> sqlx::Result<Rows> {
    // All needs every daily row; the others start where the range does.
    let from = range.from(now, Some(0));
    let sql = if range.is_raw() { RAW_SQL } else { DAILY_SQL };
    let raw: Vec<Row> = sqlx::query_as(sql)
        .bind(slug)
        .bind(from)
        .bind(ymd(from))
        .fetch_all(pool)
        .await?;
    Ok(collect(raw))
}

fn collect(raw: Vec<Row>) -> Rows {
    let mut out = Rows::default();
    for (k, t, a, b, c, d) in raw {
        match (k.as_str(), t) {
            ("o", t) => out.oldest = t,
            ("p", Some(t)) => out.samples.push((t, a)),
            ("c", Some(t)) => out.hourly_checks.push((t, a, b)),
            ("P", Some(t)) => out.players_daily.push((t, a, b, c, d)),
            ("U", Some(t)) => out.uptime_daily.push((t, a, b)),
            _ => {}
        }
    }
    out.samples.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_statement_uses_the_app_indexes() {
        // The plan for both statements: every table is searched through an index (no full
        // scans), and the app is found by its slug's unique index.
        let pool = crate::db::open_memory().await.unwrap();
        crate::db::migrate(&pool).await.unwrap();
        for sql in [RAW_SQL, DAILY_SQL] {
            let explain = format!("EXPLAIN QUERY PLAN {sql}");
            let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(explain))
                .bind("x")
                .bind(0)
                .bind("1970-01-01")
                .fetch_all(&pool)
                .await
                .unwrap();
            let steps: Vec<&str> = plan.iter().map(|p| p.3.as_str()).collect();
            assert!(
                steps
                    .iter()
                    .all(|s| !s.starts_with("SCAN ") || s.starts_with("SCAN CONSTANT")),
                "a full scan in {steps:#?}"
            );
            assert!(
                steps
                    .iter()
                    .any(|s| s.starts_with("SEARCH apps USING") && s.contains("(slug=?)")),
                "{steps:#?}"
            );
        }
    }
}
