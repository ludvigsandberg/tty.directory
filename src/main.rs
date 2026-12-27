use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use ttyd::config::{Config, Env};
use ttyd::db::{self, OpenMode};
use ttyd::import;
use ttyd::net_guard::{Guard, SystemResolver};

#[derive(Parser)]
#[command(
    name = "ttyd",
    version = env!("TTYD_VERSION"),
    about = "tty.directory: every live app you can ssh or telnet into"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web, ssh and telnet servers (default). In prod the database must exist
    /// (`ttyd init` creates it on a first deploy).
    Serve,
    /// Create a new database at TTYD_DB_PATH and apply every migration. Refuses if one
    /// already exists. For a first deploy.
    Init,
    /// Apply pending migrations (after a pre-migration backup). In prod the database must
    /// exist; in dev it is created if missing.
    Migrate,
    /// Import apps from a CSV file (SPEC §17).
    Import {
        file: PathBuf,
        /// Validate, dedupe and guard-check every row, but write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Apply English names and editorial descriptions from a CSV file (slug, name_en,
    /// description, sources). Never overwrites a description an owner wrote (D58).
    Editorial {
        file: PathBuf,
        /// Check every row and report what would change, but write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Put an app in "Start here" at a rank (1 = first), or take it out with `none`.
    /// Audit-logged.
    Feature {
        slug: String,
        /// 1-99, or `none` to remove (which also clears the note).
        rank: String,
        /// Short note shown in Start here, at most 32 characters. Without --note the
        /// current note is kept; --note "" clears it.
        #[arg(long)]
        note: Option<String>,
    },
    /// Dev only (refused when TTYD_ENV=prod): create a local test user and print a session
    /// cookie for it, for browser checks and screenshots without a GitHub login. The user
    /// gets a negative id, so it can never collide with a real GitHub account.
    DevLogin {
        login: String,
        /// Make the user an admin.
        #[arg(long)]
        admin: bool,
        /// Pretend the GitHub account is this many days old (likes/submits need 30).
        #[arg(long, default_value_t = 400)]
        age_days: i64,
    },
    /// Write a consistent, integrity-checked copy of the database to DIR
    /// (ttyd-YYYYMMDDTHHMMSSZ.sqlite) and delete all but the newest KEEP copies. Safe while
    /// the server runs.
    Backup {
        dir: PathBuf,
        #[arg(long, default_value_t = ttyd::backup::DEFAULT_KEEP)]
        keep: usize,
    },
    /// Check a database file (e.g. a restored backup) with PRAGMA integrity_check.
    Check {
        file: PathBuf,
        /// Also require its newest liveness check to be at most this many seconds old (a
        /// restored copy isn't stale).
        #[arg(long)]
        max_age: Option<i64>,
    },
    /// Probe every row of an import CSV once (liveness, plus MSSP for telnet), politely,
    /// through net_guard, and print a tab-separated report. Writes nothing.
    ProbeCsv {
        file: PathBuf,
        /// Hosts probed at once (each host's rows run one after another).
        #[arg(long, default_value_t = 4)]
        concurrency: usize,
    },
    /// Run one MSSP probe against a host (one connection, through net_guard) and print
    /// what it reports. For checking whether a MUD serves MSSP; writes nothing.
    Mssp {
        host: String,
        port: u16,
        /// telnet+tls instead of telnet.
        #[arg(long)]
        tls: bool,
    },
}

fn init_tracing(env: Env) {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    match env {
        Env::Prod => builder.json().init(),
        Env::Dev => builder.compact().init(),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            // A missing database is a configuration error: systemd doesn't restart on it
            // (RestartPreventExitStatus in deploy/systemd/ttyd.service).
            if e.downcast_ref::<db::DatabaseNotFound>().is_some() {
                ExitCode::from(db::DatabaseNotFound::EXIT_CODE)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

async fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    let mut config = Config::from_env()?;
    init_tracing(config.env);

    match cli.command.unwrap_or(Command::Serve) {
        Command::Init => {
            let pool = db::init(&config.db_path).await?;
            pool.close().await;
            println!(
                "new database created and migrated: {}\nnext: `ttyd import <file.csv>`, then start `ttyd serve`",
                config.db_path.display()
            );
        }
        Command::Migrate => {
            let pool = db::open_for_service(&config.db_path, config.env).await?;
            if let Some(b) =
                db::migrate_with_backup(&pool, &config.db_path, ttyd::domain::now()).await?
            {
                println!("backup before migrating: {}", b.display());
            }
            println!("migrations applied: {}", config.db_path.display());
        }
        Command::Import { file, dry_run } => {
            let mode = if dry_run {
                OpenMode::ReadOnly
            } else {
                OpenMode::Existing
            };
            let pool = db::open(&config.db_path, mode).await?;
            db::ensure_migrated(&pool).await?;
            let guard = Guard::new(SystemResolver::new()?, config.self_ips.clone());
            let reader = std::fs::File::open(&file)
                .with_context(|| format!("opening {}", file.display()))?;
            let report = import::run(&pool, &guard, reader, dry_run).await?;
            print!("{}", report.render());
        }
        Command::Editorial { file, dry_run } => {
            let mode = if dry_run {
                OpenMode::ReadOnly
            } else {
                OpenMode::Existing
            };
            let pool = db::open(&config.db_path, mode).await?;
            db::ensure_migrated(&pool).await?;
            let reader = std::fs::File::open(&file)
                .with_context(|| format!("opening {}", file.display()))?;
            let report = ttyd::editorial::run(&pool, reader, dry_run, ttyd::domain::now()).await?;
            print!("{}", report.render());
        }
        Command::Feature { slug, rank, note } => {
            use ttyd::db::apps::NoteChange;
            let rank = match rank.as_str() {
                "none" => None,
                r => Some(
                    r.parse::<i64>()
                        .ok()
                        .filter(|n| (1..=99).contains(n))
                        .context("rank must be 1-99 or \"none\"")?,
                ),
            };
            let note = match note {
                None => NoteChange::Keep,
                Some(raw) => match ttyd::domain::validate::featured_note(&raw) {
                    Ok(Some(n)) => NoteChange::Set(n),
                    Ok(None) => NoteChange::Clear,
                    Err(e) => anyhow::bail!("--note: {e}"),
                },
            };
            if rank.is_none() && matches!(note, NoteChange::Set(_)) {
                anyhow::bail!("--note needs a rank; `none` removes the app and its note");
            }
            let pool = db::open(&config.db_path, OpenMode::Existing).await?;
            db::ensure_migrated(&pool).await?;
            let slug_t = ttyd::sanitize::for_terminal(&slug);
            let shown_note = match &note {
                NoteChange::Set(n) => format!(", note {:?}", ttyd::sanitize::for_terminal(n)),
                NoteChange::Clear if rank.is_some() => ", note cleared".to_string(),
                _ => String::new(),
            };
            match db::apps::set_featured(&pool, &slug, rank, note, None, "cli", ttyd::domain::now())
                .await?
            {
                None => anyhow::bail!("no app with slug {slug_t:?}"),
                Some(state) => {
                    match rank {
                        Some(r) => println!("{slug_t}: in Start here at rank {r}{shown_note}"),
                        None => println!("{slug_t}: removed from Start here"),
                    }
                    if state != ttyd::domain::State::Live {
                        println!("note: the app is {state}; Start here only shows live apps");
                    }
                }
            }
        }
        Command::DevLogin {
            login,
            admin,
            age_days,
        } => {
            if config.env == ttyd::config::Env::Prod {
                anyhow::bail!("dev-login is refused when TTYD_ENV=prod");
            }
            if !config.db_path_explicit {
                anyhow::bail!(
                    "dev-login writes a test user and session; set TTYD_DB_PATH explicitly (for example a scratch copy) instead of using the default {}",
                    config.db_path.display()
                );
            }
            if !ttyd::web::github::valid_login(&login) {
                anyhow::bail!("not a valid login (letters, digits and hyphens, at most 39)");
            }
            use ttyd::web::auth::{random_hex, sha256_hex};
            let pool = db::open(&config.db_path, OpenMode::Existing).await?;
            db::ensure_migrated(&pool).await?;
            let t = ttyd::domain::now();
            // A stable negative id per login: never a real GitHub id.
            let id = -1
                - login.bytes().fold(7i64, |h, b| {
                    (h.wrapping_mul(31) + i64::from(b)) & 0x3fff_ffff_ffff
                });
            let user_id =
                db::users::upsert_on_login(&pool, id, &login, t - age_days * 86400, admin, t)
                    .await?;
            let token = random_hex();
            db::users::create_session(
                &pool,
                user_id,
                &sha256_hex(&token),
                &random_hex(),
                t,
                t + 86400,
            )
            .await?;
            println!("{}={token}", ttyd::web::auth::SESSION_COOKIE);
        }
        Command::Backup { dir, keep } => {
            let pool = db::open(&config.db_path, OpenMode::Existing).await?;
            let out = ttyd::backup::run(&pool, &dir, keep, ttyd::domain::now()).await?;
            println!(
                "backup written: {} ({} bytes, {} apps, integrity ok)",
                out.path.display(),
                out.bytes,
                out.apps
            );
            for p in &out.pruned {
                println!("deleted old backup: {}", p.display());
            }
        }
        Command::ProbeCsv { file, concurrency } => {
            let reader = std::fs::File::open(&file)
                .with_context(|| format!("opening {}", file.display()))?;
            let rows = import::parse(reader)?;
            let guard =
                std::sync::Arc::new(Guard::new(SystemResolver::new()?, config.self_ips.clone()));
            let out = ttyd::probe::csv_check::run(guard, rows, concurrency).await;
            print!("{}", ttyd::probe::csv_check::render_tsv(&out));
        }
        Command::Check { file, max_age } => {
            ttyd::backup::integrity_check(&file).await?;
            println!("integrity ok: {}", file.display());
            if let Some(max) = max_age {
                let age = ttyd::backup::fresh_check(&file, max, ttyd::domain::now()).await?;
                println!("fresh: newest check {age} s ago");
            }
        }
        Command::Mssp { host, port, tls } => {
            use ttyd::probe::mssp::{self, MetaOutcome, MetaTimeouts};
            use ttyd::sanitize::for_terminal;
            let guard = Guard::new(SystemResolver::new()?, config.self_ips.clone());
            let protocol = if tls {
                ttyd::domain::Protocol::TelnetTls
            } else {
                ttyd::domain::Protocol::Telnet
            };
            let target = for_terminal(&format!("{host}:{port}"));
            match mssp::probe(&guard, protocol, &host, port, MetaTimeouts::default()).await {
                MetaOutcome::Mssp(m) => {
                    let show = |v: &Option<String>| for_terminal(v.as_deref().unwrap_or("-"));
                    println!(
                        "{target}: MSSP ok; players={} name={} codebase={} genre={} vars={}{}",
                        m.players.map_or("-".to_string(), |p| p.to_string()),
                        show(&m.name),
                        show(&m.codebase),
                        show(&m.genre),
                        m.raw.len(),
                        m.players_rejected
                            .as_ref()
                            .map_or(String::new(), |b| format!(
                                " (PLAYERS {:?} ignored)",
                                for_terminal(b)
                            )),
                    );
                }
                MetaOutcome::NoMssp => println!(
                    "{target}: no MSSP (not offered, or offered but not sent within the window)"
                ),
                MetaOutcome::Failed(kind, detail) => {
                    println!("{target}: failed ({kind}): {}", for_terminal(&detail))
                }
            }
        }
        Command::Serve => {
            // The database first: a missing one is the more important error (prod refuses
            // to create one; see db::open_for_service).
            let pool = db::open_for_service(&config.db_path, config.env).await?;
            config.ensure_serve_secrets()?;
            // Backs up first when migrations are pending; refuses to start if that fails.
            db::migrate_with_backup(&pool, &config.db_path, ttyd::domain::now()).await?;
            // A database without live apps is right only before the first import.
            if config.dev_fake_data.is_none()
                && let Some(w) =
                    db::empty_warning(db::live_app_count(&pool).await?, &config.db_path)
            {
                tracing::warn!(db = %config.db_path.display(), "{w}");
                eprintln!("WARNING: {w}");
            }
            let term = ttyd::term::start(pool.clone(), &config).await?;
            ttyd::metrics::spawn(move || term.limiter.active());
            use std::sync::Arc;
            // One guard for probes, submissions and the GitHub login (D33).
            let guard = Arc::new(Guard::new(
                ttyd::net_guard::DynResolver::new(SystemResolver::new()?),
                config.self_ips.clone(),
            ));
            let reload = Arc::new(std::sync::atomic::AtomicBool::new(false));
            // One connection per endpoint, across probes and claim checks (§6.1).
            let endpoints = Arc::new(ttyd::scheduler::Endpoints::default());
            let checker = Arc::new(ttyd::claims::Checker::new(guard.clone(), endpoints.clone()));
            // Ownership transfers whose 72 hours are over (§9.3), checked every minute.
            {
                let (pool, checker) = (pool.clone(), checker.clone());
                tokio::spawn(async move {
                    let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
                    loop {
                        tick.tick().await;
                        let t = ttyd::domain::now();
                        if let Err(e) =
                            ttyd::claims::ownership::settle_due(&pool, &checker, t).await
                        {
                            tracing::error!(error = %e, "settling ownership transfers");
                        }
                    }
                });
            }
            let heartbeat = if config.probes {
                let hb = Arc::new(std::sync::atomic::AtomicI64::new(0));
                let scheduler = ttyd::scheduler::Scheduler {
                    pool: pool.clone(),
                    guard: guard.clone(),
                    settings: ttyd::scheduler::Settings::from_config(&config),
                    heartbeat: hb.clone(),
                    reload_now: reload.clone(),
                    endpoints: endpoints.clone(),
                };
                tracing::info!(
                    interval_secs = config.probe_interval_secs,
                    concurrency = config.probe_concurrency,
                    "probes on"
                );
                tokio::spawn(scheduler.run());
                Some(hb)
            } else {
                tracing::info!(
                    "probes off (TTYD_PROBES=on to enable); new submissions stay in verifying"
                );
                None
            };
            let github: Option<Arc<dyn ttyd::web::github::GitHub>> = match (
                &config.github_client_id,
                &config.github_client_secret,
            ) {
                (Some(id), Some(secret)) => Some(Arc::new(ttyd::web::github::GitHubHttp::new(
                    guard.clone(),
                    id.clone(),
                    secret.clone(),
                ))),
                _ => {
                    tracing::warn!(
                        "GitHub login off: TTYD_GITHUB_CLIENT_ID / TTYD_GITHUB_CLIENT_SECRET not set"
                    );
                    None
                }
            };
            let config = Arc::new(config);
            // D40: ping IndexNow with changed URLs every 5 minutes (prod with a key only).
            ttyd::indexnow::spawn(pool.clone(), config.clone(), guard.clone());
            let mut state = ttyd::web::AppState::new(
                pool,
                config,
                Arc::new(ttyd::web::assets::Assets::for_build()),
                heartbeat,
            )
            .with_guard(guard)
            .with_reload(reload)
            .with_checker(checker);
            if let Some(g) = github {
                state = state.with_github(g);
            }
            ttyd::web::serve(state).await?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
