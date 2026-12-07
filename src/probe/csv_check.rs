//! `ttyd probe-csv <file>` (M9.5): one liveness check per row and, for telnet and telnet+tls
//! rows, one MSSP probe, all through `net_guard`. Writes nothing. For screening seed
//! candidates before an import (whose own 3-check verification still decides).
//!
//! Politeness: rows are grouped by host; at most `concurrency` hosts are probed at once,
//! and within a host every connection runs in turn with a pause between them, so there is
//! never more than one connection per endpoint (or per host). Nothing is sent but our
//! identification (SSH) and `DO MSSP` (telnet), like the crawler (§6).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;

use super::liveness::{self, Outcome, Timeouts};
use super::mssp::{self, MetaOutcome, MetaTimeouts};
use crate::domain::validate::ValidApp;
use crate::domain::{Protocol, TlsNote};
use crate::import::ParsedRow;
use crate::net_guard::{Guard, Resolve};
use crate::sanitize::for_terminal;

/// Pause between two connections to the same host.
pub const SAME_HOST_GAP: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct Probed {
    pub line: u64,
    pub name: String,
    pub app: Result<ValidApp, String>,
    pub live: Option<Outcome>,
    pub mssp: Option<MetaOutcome>,
}

impl Probed {
    pub fn up(&self) -> bool {
        self.live.as_ref().is_some_and(|o| o.ok)
    }

    pub fn mssp_players(&self) -> Option<Option<i64>> {
        match &self.mssp {
            Some(MetaOutcome::Mssp(m)) => Some(m.players),
            _ => None,
        }
    }
}

async fn probe_one<R: Resolve>(guard: &Guard<R>, app: &ValidApp) -> (Outcome, Option<MetaOutcome>) {
    let host = app.host.as_string();
    let live = liveness::check(guard, app.protocol, &host, app.port, Timeouts::default()).await;
    let meta = if live.ok && matches!(app.protocol, Protocol::Telnet | Protocol::TelnetTls) {
        tokio::time::sleep(SAME_HOST_GAP).await;
        Some(
            mssp::probe(
                guard,
                app.protocol,
                &host,
                app.port,
                MetaTimeouts::default(),
            )
            .await,
        )
    } else {
        None
    };
    (live, meta)
}

/// Probes every valid row; invalid rows are passed through with their reason.
pub async fn run<R: Resolve + 'static>(
    guard: Arc<Guard<R>>,
    rows: Vec<ParsedRow>,
    concurrency: usize,
) -> Vec<Probed> {
    let mut out: Vec<Probed> = Vec::new();
    let mut by_host: BTreeMap<String, Vec<(u64, String, ValidApp)>> = BTreeMap::new();
    for r in rows {
        match r.app {
            Ok(app) => by_host
                .entry(app.host.as_string())
                .or_default()
                .push((r.line, r.name, app)),
            Err(e) => out.push(Probed {
                line: r.line,
                name: r.name,
                app: Err(e),
                live: None,
                mssp: None,
            }),
        }
    }
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let mut tasks = Vec::new();
    for (_, group) in by_host {
        let (sem, guard) = (sem.clone(), guard.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            let mut done = Vec::new();
            for (i, (line, name, app)) in group.into_iter().enumerate() {
                if i > 0 {
                    tokio::time::sleep(SAME_HOST_GAP).await;
                }
                let (live, meta) = probe_one(&guard, &app).await;
                done.push(Probed {
                    line,
                    name,
                    app: Ok(app),
                    live: Some(live),
                    mssp: meta,
                });
            }
            done
        }));
    }
    for t in tasks {
        if let Ok(v) = t.await {
            out.extend(v);
        }
    }
    out.sort_by_key(|p| p.line);
    out
}

fn tls_word(n: Option<TlsNote>) -> &'static str {
    n.map(TlsNote::as_str).unwrap_or("")
}

/// Tab-separated report (one header line), every field sanitized for the terminal.
pub fn render_tsv(rows: &[Probed]) -> String {
    let mut s = String::from(
        "line\tname\tkind\tprotocol\thost\tport\taccess\tmulti_user\tlive\tlatency_ms\twhy\ttls_note\tmssp\tplayers\n",
    );
    for p in rows {
        let name = for_terminal(&p.name);
        match &p.app {
            Err(e) => s.push_str(&format!(
                "{}\t{name}\t\t\t\t\t\t\tinvalid\t\t{}\t\t\t\n",
                p.line,
                for_terminal(e)
            )),
            Ok(a) => {
                let live = p.live.as_ref();
                let (state, latency, why, tls) = match live {
                    Some(o) if o.ok => (
                        "up",
                        o.latency_ms.map(|l| l.to_string()).unwrap_or_default(),
                        String::new(),
                        tls_word(o.tls_note),
                    ),
                    Some(o) => (
                        "down",
                        String::new(),
                        for_terminal(o.message.as_deref().unwrap_or("failed")),
                        "",
                    ),
                    None => ("-", String::new(), String::new(), ""),
                };
                let (mssp, players) = match &p.mssp {
                    Some(MetaOutcome::Mssp(m)) => {
                        ("yes", m.players.map(|n| n.to_string()).unwrap_or_default())
                    }
                    Some(MetaOutcome::NoMssp) => ("no", String::new()),
                    Some(MetaOutcome::Failed(k, _)) => (k.as_str(), String::new()),
                    None => ("", String::new()),
                };
                s.push_str(&format!(
                    "{}\t{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{state}\t{latency}\t{why}\t{tls}\t{mssp}\t{players}\n",
                    p.line,
                    a.kind,
                    a.protocol,
                    for_terminal(&a.host.as_string()),
                    a.port,
                    a.access,
                    if a.multi_user { "yes" } else { "no" },
                ));
            }
        }
    }
    let up = rows.iter().filter(|p| p.up()).count();
    let with_mssp = rows.iter().filter(|p| p.mssp_players().is_some()).count();
    let invalid = rows.iter().filter(|p| p.app.is_err()).count();
    s.push_str(&format!(
        "# {} rows: {up} up, {} down, {invalid} invalid; {with_mssp} serve MSSP\n",
        rows.len(),
        rows.len() - up - invalid
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::liveness::tests::{guard, server};
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn probes_rows_and_reports() {
        let up = server(|mut s| async move {
            let _ = s.write_all(b"SSH-2.0-test\r\n").await;
            tokio::time::sleep(Duration::from_millis(300)).await;
        })
        .await;
        let closed = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let csv = format!(
            "name,kind,protocol,host,port,access,homepage_url,ssh_user,tags,multi_user\n\
             Up,ssh-app,ssh,127.0.0.1,{up},open,,,,no\n\
             Closed,ssh-app,ssh,127.0.0.1,{closed},open,,,,no\n\
             Bad,nonsense,ssh,127.0.0.1,22,open,,,,no\n"
        );
        let rows = crate::import::parse(csv.as_bytes()).unwrap();
        let out = run(Arc::new(guard()), rows, 4).await;
        assert_eq!(out.len(), 3);
        assert!(out[0].up());
        assert!(!out[1].up());
        assert!(out[2].app.is_err());
        let tsv = render_tsv(&out);
        // The pre-M9.6 kind name in the CSV is read as `app` (D38).
        assert!(tsv.contains("\tUp\tapp\tssh\t127.0.0.1\t"), "{tsv}");
        assert!(tsv.contains("\tdown\t"));
        assert!(tsv.contains("\tinvalid\t"));
        assert!(tsv.ends_with("# 3 rows: 1 up, 1 down, 1 invalid; 0 serve MSSP\n"));
    }
}
