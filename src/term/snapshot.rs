//! The in-memory snapshot the terminal interface reads (SPEC §13 "Instant render").
//!
//! Rebuilt every 30 s from the listing query and the Back up transitions. The welcome
//! screen is pre-rendered for the common sizes; other sizes render on demand from the
//! same snapshot. Nothing on the connect path touches the database.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use super::Source;
use super::render::{self, DEFAULT_HEIGHT, View};
use crate::domain::listing::{self, ListingRow, Sort};
use crate::domain::rightnow::BackUpEvent;

pub const REFRESH: Duration = Duration::from_secs(30);
/// Pre-rendered welcome sizes (§13: 60 / 80 / 120 columns).
const COMMON: [(usize, usize); 3] = [
    (60, DEFAULT_HEIGHT),
    (80, DEFAULT_HEIGHT),
    (120, DEFAULT_HEIGHT),
];

#[derive(Debug, Default)]
pub struct Snapshot {
    /// When it was built (unix seconds). Relative times are computed against this.
    pub at: i64,
    /// Live and dormant apps as listed (§10 visibility rules).
    pub rows: Vec<ListingRow>,
    /// Indices into `rows` in the default sort (§10, D25), live apps only.
    pub default_order: Vec<usize>,
    pub back_up: Vec<BackUpEvent>,
    welcome: HashMap<(usize, usize), Arc<View>>,
}

impl Snapshot {
    pub fn build(rows: Vec<ListingRow>, back_up: Vec<BackUpEvent>, at: i64) -> Snapshot {
        let default_order = listing::order(&rows, Sort::Popular)
            .into_iter()
            .filter(|&i| rows[i].state == crate::domain::State::Live)
            .collect();
        let mut s = Snapshot {
            at,
            rows,
            default_order,
            back_up,
            welcome: HashMap::new(),
        };
        for (w, h) in COMMON {
            let v = Arc::new(render::welcome(&s.rows, &s.back_up, w, h, at));
            s.welcome.insert((w, h), v);
        }
        s
    }

    /// The welcome screen for a terminal size (already clamped).
    pub fn welcome(&self, w: usize, h: usize) -> Arc<View> {
        match self.welcome.get(&(w, h)) {
            Some(v) => v.clone(),
            None => Arc::new(render::welcome(&self.rows, &self.back_up, w, h, self.at)),
        }
    }

    /// Live apps in the default sort.
    pub fn live(&self) -> impl Iterator<Item = &ListingRow> {
        self.default_order.iter().map(|&i| &self.rows[i])
    }

    pub fn find(&self, slug: &str) -> Option<&ListingRow> {
        self.rows.iter().find(|r| r.slug == slug)
    }
}

/// The current snapshot, swapped whole on every rebuild.
#[derive(Clone, Default, Debug)]
pub struct Store {
    cur: Arc<RwLock<Arc<Snapshot>>>,
}

impl Store {
    pub fn get(&self) -> Arc<Snapshot> {
        match self.cur.read() {
            Ok(g) => g.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }

    pub fn set(&self, s: Snapshot) {
        let s = Arc::new(s);
        match self.cur.write() {
            Ok(mut g) => *g = s,
            Err(p) => *p.into_inner() = s,
        }
    }

    /// Builds one snapshot from `source` and stores it.
    pub async fn refresh(&self, source: &Source) -> anyhow::Result<()> {
        let now = crate::domain::now();
        let rows = source.rows(now).await?;
        let events = source.back_up_events(now).await?;
        self.set(Snapshot::build(rows, events, now));
        Ok(())
    }

    /// Rebuilds every [`REFRESH`] forever. Errors are logged and the old snapshot kept.
    pub async fn run(self, source: Source) {
        loop {
            tokio::time::sleep(REFRESH).await;
            if let Err(e) = self.refresh(&source).await {
                tracing::error!(error = %e, "terminal snapshot refresh failed; keeping the old one");
            }
        }
    }
}
