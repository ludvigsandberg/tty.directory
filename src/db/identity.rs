//! What probes see about an app, kept forever (0.3.0, D48): MSSP snapshots and reboots, and
//! protocol identity (SSH host key and version, telnet options). One row per distinct value
//! with first and last seen; deleted with the listing (cascade). Cheap by design: a repeat
//! sighting is one `UPDATE` of `last_seen`.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

/// The MSSP variables left out of a snapshot's fingerprint by name: they change on every
/// poll. PLAYERS and UPTIME, and anything whose name contains PLAYERS or TIME ("PEAK
/// PLAYERS", "SERVER TIME", …).
pub fn volatile(name: &str) -> bool {
    name.contains("PLAYERS") || name.contains("TIME")
}

/// A value that is only a number ("101199", "-3", "1,284", "2.5", "06:42"). Live MUDs
/// report world counters (ROOMS, MOBILES, OBJECTS, AREAS, HELPFILES) and game clocks (GAME
/// DAY, GAME HOUR) that change on nearly every poll; numbers alone never make a new
/// snapshot (0.3.1). Text such as "ROM 2.4" still does.
pub fn numeric(value: &str) -> bool {
    let v = value.trim();
    let v = v.strip_prefix(['-', '+']).unwrap_or(v);
    v.starts_with(|c: char| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | ':'))
}

/// The fingerprint rule `mssp_snapshots.fp_version` 2 stands for.
pub const FP_VERSION: i64 = 2;

/// SHA-256 of the MSSP set without its [`volatile`] variables and without variables whose
/// every value is [`numeric`] (names are sorted already).
pub fn mssp_fingerprint(raw: &BTreeMap<String, Vec<String>>) -> [u8; 32] {
    let stable: BTreeMap<&String, &Vec<String>> = raw
        .iter()
        .filter(|(k, v)| !volatile(k) && !v.iter().all(|s| numeric(s)))
        .collect();
    let json = serde_json::to_string(&stable).unwrap_or_default();
    Sha256::digest(json.as_bytes()).into()
}

/// One-off on start (0.3.1): fingerprints the snapshots written with the 0.3.0 rule again
/// and merges those that now match, keeping the earliest row (its data as first seen) with
/// the latest `last_seen`. Returns rows deleted. Does nothing once every row is version 2.
pub async fn rekey_mssp(pool: &SqlitePool) -> sqlx::Result<usize> {
    let mut tx = crate::db::begin_write(pool).await?;
    let rows: Vec<(i64, i64, String, i64, i64)> = sqlx::query_as(
        "SELECT id, app_id, data, first_seen, last_seen FROM mssp_snapshots
         WHERE fp_version < ? ORDER BY app_id, first_seen, id",
    )
    .bind(FP_VERSION)
    .fetch_all(&mut *tx)
    .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    /// Rows that share a new fingerprint: the keeper (earliest), the latest last_seen, the rest.
    struct Group {
        keep: i64,
        last: i64,
        drop: Vec<i64>,
    }
    let mut groups: BTreeMap<(i64, Vec<u8>), Group> = BTreeMap::new();
    for (id, app, data, _first, last) in rows {
        let raw: BTreeMap<String, Vec<String>> = serde_json::from_str(&data).unwrap_or_default();
        let fp = mssp_fingerprint(&raw).to_vec();
        match groups.get_mut(&(app, fp.clone())) {
            Some(g) => {
                g.last = g.last.max(last);
                g.drop.push(id);
            }
            None => {
                groups.insert(
                    (app, fp),
                    Group {
                        keep: id,
                        last,
                        drop: Vec::new(),
                    },
                );
            }
        }
    }
    let mut deleted = 0;
    for ((_, fp), Group { keep, last, drop }) in groups {
        for id in drop {
            sqlx::query("DELETE FROM mssp_snapshots WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            deleted += 1;
        }
        sqlx::query(
            "UPDATE mssp_snapshots SET fingerprint = ?, fp_version = ?, last_seen = MAX(last_seen, ?)
             WHERE id = ?",
        )
        .bind(&fp)
        .bind(FP_VERSION)
        .bind(last)
        .bind(keep)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(deleted)
}

/// Boot times within this many seconds of the latest are the same boot.
pub const BOOT_SLACK_SECS: i64 = 120;
/// Earliest plausible boot time (2000-01-01): smaller UPTIME values are durations, not
/// boot times, and are ignored.
const BOOT_MIN: i64 = 946_684_800;

/// Records one MSSP reading (inside the caller's transaction): its snapshot, and the boot
/// time if UPTIME gave a plausible one.
pub async fn record_mssp(
    conn: &mut SqliteConnection,
    app_id: i64,
    now: i64,
    raw: &BTreeMap<String, Vec<String>>,
    uptime: Option<i64>,
) -> sqlx::Result<()> {
    let fp = mssp_fingerprint(raw).to_vec();
    let data = serde_json::to_string(raw).unwrap_or_else(|_| "{}".into());
    if data.len() <= 65536 {
        sqlx::query(
            "INSERT INTO mssp_snapshots (app_id, fingerprint, data, first_seen, last_seen, fp_version)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)
             ON CONFLICT(app_id, fingerprint) DO UPDATE SET last_seen = excluded.last_seen",
        )
        .bind(app_id)
        .bind(&fp)
        .bind(&data)
        .bind(now)
        .bind(FP_VERSION)
        .execute(&mut *conn)
        .await?;
    }
    if let Some(boot) = uptime.filter(|b| (BOOT_MIN..=now + 300).contains(b)) {
        record_boot(conn, app_id, now, boot).await?;
    }
    Ok(())
}

/// A boot time: the same boot as the latest one (within [`BOOT_SLACK_SECS`]) is seen again;
/// anything else is a reboot, a new row.
async fn record_boot(
    conn: &mut SqliteConnection,
    app_id: i64,
    now: i64,
    boot: i64,
) -> sqlx::Result<()> {
    let latest: Option<i64> = sqlx::query_scalar(
        "SELECT booted_at FROM app_reboots WHERE app_id = ? ORDER BY first_seen DESC, booted_at DESC LIMIT 1",
    )
    .bind(app_id)
    .fetch_optional(&mut *conn)
    .await?;
    match latest {
        Some(b) if (b - boot).abs() <= BOOT_SLACK_SECS => {
            sqlx::query("UPDATE app_reboots SET last_seen = ? WHERE app_id = ? AND booted_at = ?")
                .bind(now)
                .bind(app_id)
                .bind(b)
                .execute(&mut *conn)
                .await?;
        }
        _ => {
            sqlx::query(
                "INSERT INTO app_reboots (app_id, booted_at, first_seen, last_seen) VALUES (?1, ?2, ?3, ?3)
                 ON CONFLICT(app_id, booted_at) DO UPDATE SET last_seen = excluded.last_seen",
            )
            .bind(app_id)
            .bind(boot)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// The kinds of identity value (`app_identity.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    SshHostKey,
    SshVersion,
    TelnetOptions,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::SshHostKey => "ssh_host_key",
            Kind::SshVersion => "ssh_version",
            Kind::TelnetOptions => "telnet_options",
        }
    }
}

/// Records one identity value: seen again, or new. Values are sanitized by the caller and
/// capped here.
pub async fn record(
    pool: &SqlitePool,
    app_id: i64,
    kind: Kind,
    value: &str,
    now: i64,
) -> sqlx::Result<()> {
    let value =
        crate::sanitize::truncate_chars(&crate::sanitize::clean_line(value), 1024).to_string();
    sqlx::query(
        "INSERT INTO app_identity (app_id, kind, value, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(app_id, kind, value) DO UPDATE SET last_seen = excluded.last_seen",
    )
    .bind(app_id)
    .bind(kind.as_str())
    .bind(value)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// How long a host key change is shown on the listing.
pub const HOST_KEY_NOTICE_SECS: i64 = 30 * 86400;

/// When the app's SSH host key last changed, if that was in the last 30 days: the newest key
/// was first seen then, and an earlier key of the same algorithm exists (a server that only
/// adds a key type isn't a change: clients that know the old key keep using it).
pub async fn host_key_changed(
    pool: &SqlitePool,
    app_id: i64,
    now: i64,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT n.first_seen FROM app_identity n
         WHERE n.app_id = ?1 AND n.kind = 'ssh_host_key' AND n.first_seen >= ?2
           AND EXISTS (SELECT 1 FROM app_identity o
                       WHERE o.app_id = n.app_id AND o.kind = 'ssh_host_key'
                         AND o.first_seen < n.first_seen
                         AND substr(o.value, 1, instr(o.value, ' ')) = substr(n.value, 1, instr(n.value, ' ')))
         ORDER BY n.first_seen DESC LIMIT 1",
    )
    .bind(app_id)
    .bind(now - HOST_KEY_NOTICE_SECS)
    .fetch_optional(pool)
    .await
}

/// How long between SSH identity reads.
pub const IDENTITY_EVERY_SECS: i64 = 86400;

/// An SSH identity read is due: a live app not read in the last day.
pub async fn ssh_due(pool: &SqlitePool, app_id: i64, now: i64) -> sqlx::Result<bool> {
    let due: Option<bool> = sqlx::query_scalar(
        "SELECT state = 'live' AND (identity_tried_at IS NULL OR identity_tried_at <= ?)
         FROM apps WHERE id = ?",
    )
    .bind(now - IDENTITY_EVERY_SECS)
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(due.unwrap_or(false))
}

pub async fn ssh_tried(pool: &SqlitePool, app_id: i64, now: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE apps SET identity_tried_at = ? WHERE id = ?")
        .bind(now)
        .bind(app_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Telnet option names for the `telnet_options` value; unknown ones as `OPT-<n>`.
pub fn telnet_option_name(o: u8) -> String {
    match o {
        0 => "BINARY",
        1 => "ECHO",
        3 => "SGA",
        5 => "STATUS",
        6 => "TIMING-MARK",
        24 => "TTYPE",
        25 => "EOR",
        31 => "NAWS",
        32 => "TSPEED",
        33 => "LFLOW",
        34 => "LINEMODE",
        36 => "ENVIRON",
        39 => "NEW-ENVIRON",
        42 => "CHARSET",
        46 => "STARTTLS",
        69 => "MSDP",
        70 => "MSSP",
        85 => "MCCP1",
        86 => "MCCP2",
        87 => "MCCP3",
        90 => "MSP",
        91 => "MXP",
        93 => "ZMP",
        200 => "ATCP",
        201 => "GMCP",
        _ => return format!("OPT-{o}"),
    }
    .to_string()
}

/// The `telnet_options` value for a set of offered options: names, sorted, comma-separated
/// ("" when the server offered none).
pub fn telnet_options_value(offered: &std::collections::BTreeSet<u8>) -> String {
    let mut names: Vec<String> = offered.iter().map(|o| telnet_option_name(*o)).collect();
    names.sort();
    names.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(pairs: &[(&str, &str)]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
            .collect()
    }

    #[test]
    fn fingerprint_ignores_what_changes_every_poll() {
        let a = set(&[
            ("NAME", "Aardwolf"),
            ("PLAYERS", "212"),
            ("UPTIME", "1732000000"),
        ]);
        let b = set(&[
            ("NAME", "Aardwolf"),
            ("PLAYERS", "250"),
            ("UPTIME", "1732000999"),
        ]);
        assert_eq!(mssp_fingerprint(&a), mssp_fingerprint(&b));
        let c = set(&[
            ("NAME", "Aardwolf"),
            ("PLAYERS", "212"),
            ("PEAK PLAYERS", "9"),
            ("SERVER TIME", "12:00"),
        ]);
        assert_eq!(mssp_fingerprint(&a), mssp_fingerprint(&c));
        let d = set(&[("NAME", "Aardwolf"), ("CODEBASE", "ROM 2.4")]);
        assert_ne!(mssp_fingerprint(&a), mssp_fingerprint(&d));
    }

    #[test]
    fn numeric_values() {
        for n in ["0", "101199", "-3", "+4", "1,284", "2.5", "06:42", " 42 "] {
            assert!(numeric(n), "{n}");
        }
        for t in [
            "",
            "ROM 2.4",
            "v2",
            "Yes",
            "1st",
            "2026-12-01",
            "-",
            "12 rooms",
        ] {
            assert!(!numeric(t), "{t}");
        }
    }

    #[test]
    fn telnet_option_names() {
        let s: std::collections::BTreeSet<u8> = [201, 70, 86, 31, 250].into_iter().collect();
        assert_eq!(telnet_options_value(&s), "GMCP,MCCP2,MSSP,NAWS,OPT-250");
        assert_eq!(telnet_options_value(&Default::default()), "");
    }
}
