#![allow(dead_code)]

mod app;
mod auth;
mod cache;
mod changelog;
mod config;
mod diff;
mod error;
mod filter;
mod github;
mod models;
mod sync;
mod theme;
mod ui;

use std::io::{stdout, Write};
use std::time::Duration;

use clap_lite::Args;
use crossterm::event::{Event, EventStream};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::time::interval;

#[cfg(unix)]
use tokio::signal::unix::{signal, SignalKind};

use crate::app::App;
use crate::cache::Cache;
use crate::config::Config;
use crate::error::Result;
use crate::github::Github;
use crate::sync::Syncer;

mod clap_lite {
    use std::path::PathBuf;

    pub struct Args {
        pub cd_file: Option<PathBuf>,
        pub diagnose: bool,
    }

    impl Args {
        pub fn parse() -> Self {
            let mut cd_file = None;
            let mut diagnose = false;
            let mut args = std::env::args().skip(1);
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--cd-file" => {
                        cd_file = args.next().map(PathBuf::from);
                    }
                    "--diagnose" | "--info" => {
                        diagnose = true;
                    }
                    "--help" | "-h" => {
                        println!("ghtui — fast minimal GitHub TUI");
                        println!();
                        println!("USAGE:");
                        println!("  ghtui [--cd-file PATH]");
                        println!("  ghtui --diagnose            # print config + cache + auth status");
                        println!("  ghtui --version");
                        println!();
                        println!("ENV:");
                        println!("  GITHUB_TOKEN  fallback if `gh auth login` not used");
                        std::process::exit(0);
                    }
                    "--version" | "-V" => {
                        println!("ghtui {}", env!("CARGO_PKG_VERSION"));
                        std::process::exit(0);
                    }
                    _ => {
                        eprintln!("unknown arg: {}", a);
                        std::process::exit(2);
                    }
                }
            }
            Args { cd_file, diagnose }
        }
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("ghtui error: {}", e);
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args = Args::parse();
    config::ensure_dirs()?;
    init_logging();

    if args.diagnose {
        return run_diagnose().await;
    }

    install_panic_hook();

    let cfg = Config::load()?;
    let auth = auth::load()?;
    let gh = Github::new(&auth.token, auth.login.as_deref()).await?;
    let cache = Cache::open(&config::cache_db_path())?;
    let (sync_tx, sync_rx) = Syncer::spawn(cache.clone(), gh.clone(), cfg.sync_interval_secs);

    let mut app = App::new(cache, gh, sync_tx, sync_rx, cfg, args.cd_file).await?;
    {
        let source = app.bootstrap_all_prs_source();
        let _ = app.sync_tx.send(crate::sync::SyncRequest::RefreshAllPrs { source }).await;
        let _ = app.sync_tx.send(crate::sync::SyncRequest::RefreshFeed).await;
    }

    let mut terminal = enter_terminal()?;
    let result = main_loop(&mut app, &mut terminal).await;
    if let Err(e) = leave_terminal(&mut terminal) {
        tracing::warn!("error restoring terminal: {}", e);
    }
    result
}

/// Print a diagnostics report and exit. Used by `ghtui --diagnose` to help
/// triage authentication, cache, and sync issues without having to enter the
/// TUI. Reads the cache and refreshes the rate limit but writes nothing.
async fn run_diagnose() -> Result<()> {
    println!("ghtui {}", env!("CARGO_PKG_VERSION"));
    println!();

    println!("config dir:  {}", config::config_dir().display());
    println!("config file: {}", config::config_path().display());
    println!("state dir:   {}", config::state_dir().display());
    println!("log dir:     {}", config::log_dir().display());
    println!("cache db:    {}", config::cache_db_path().display());
    if let Ok(meta) = std::fs::metadata(config::cache_db_path()) {
        let kb = meta.len() / 1024;
        println!("cache size:  {} KB", kb);
    } else {
        println!("cache size:  (not yet created)");
    }
    println!();

    let cfg = Config::load()?;
    println!("editor:           {}", cfg.editor);
    println!("local_repos_root: {}", cfg.local_repos_root);
    println!("prefetch_delay:   {} ms", cfg.prefetch_delay_ms);
    println!("sync_interval:    {} s", cfg.sync_interval_secs);
    println!("active_window:    {} days", cfg.active_window_days);
    println!();

    match auth::load() {
        Ok(a) => {
            println!("auth source: {}", a.source.label());
            println!("login:       {}", a.login.as_deref().unwrap_or("(unknown)"));
            match Github::new(&a.token, a.login.as_deref()).await {
                Ok(gh) => {
                    println!("viewer:      {}", gh.viewer);
                    if let Err(e) = gh.refresh_rate_limit().await {
                        println!("rate limit:  error: {}", e);
                    } else if let Some(rl) = gh.rate_limit() {
                        let now = chrono::Utc::now();
                        let mins = |t: chrono::DateTime<chrono::Utc>| {
                            (t - now).num_minutes().max(0)
                        };
                        println!("rate limit:");
                        println!(
                            "  graphql: {} / {}  resets in {}m",
                            rl.graphql_remaining, rl.graphql_limit, mins(rl.graphql_reset_at)
                        );
                        println!(
                            "  search:  {} / {}  resets in {}m  (per-minute bucket)",
                            rl.search_remaining, rl.search_limit, mins(rl.search_reset_at)
                        );
                        println!(
                            "  core:    {} / {}  resets in {}m",
                            rl.core_remaining, rl.core_limit, mins(rl.core_reset_at)
                        );
                    }
                }
                Err(e) => {
                    println!("github:      could not initialize: {}", e);
                }
            }
        }
        Err(e) => {
            println!("auth:        ERROR — {}", e);
        }
    }
    println!();

    match Cache::open(&config::cache_db_path()) {
        Ok(cache) => match cache.list_sync_log().await {
            Ok(rows) if rows.is_empty() => println!("sync log:    (empty — no syncs yet)"),
            Ok(rows) => {
                println!("sync log:");
                for (resource, last_at, status) in rows {
                    println!(
                        "  {:<14} {:<10} {}",
                        resource,
                        status.as_deref().unwrap_or("?"),
                        last_at.as_deref().unwrap_or("never"),
                    );
                }
            }
            Err(e) => println!("sync log:    error: {}", e),
        },
        Err(e) => println!("cache:       cannot open ({})", e),
    }

    Ok(())
}

/// Best-effort terminal restore for the panic path. Mirrors `leave_terminal`
/// but is fully infallible so it can run from `panic::set_hook`.
fn force_restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(stdout(), LeaveAlternateScreen);
    let _ = stdout().flush();
}

fn install_panic_hook() {
    let prior = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        force_restore_terminal();
        tracing::error!("panic: {info}");
        prior(info);
    }));
}

fn enter_terminal() -> Result<Terminal<CrosstermBackend<std::io::Stdout>>> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(out);
    let mut term = Terminal::new(backend)?;
    term.clear()?;
    Ok(term)
}

fn leave_terminal(term: &mut Terminal<CrosstermBackend<std::io::Stdout>>) -> Result<()> {
    let _ = term.show_cursor();
    let _ = execute!(term.backend_mut(), LeaveAlternateScreen);
    let _ = disable_raw_mode();
    Ok(())
}

/// Daily-rotating log writer kept alive for the process lifetime. The handle
/// type itself is opaque; we only need to keep it from being dropped.
static LOG_GUARD: std::sync::OnceLock<tracing_appender::non_blocking::WorkerGuard> =
    std::sync::OnceLock::new();

fn init_logging() {
    let dir = config::state_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    // Daily rotation, keep at most 7 files (~1 week of logs).
    let appender = match tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("ghtui")
        .filename_suffix("log")
        .max_log_files(7)
        .build(&dir)
    {
        Ok(a) => a,
        Err(_) => return,
    };
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let _ = LOG_GUARD.set(guard);

    use tracing_subscriber::prelude::*;
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false);
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            tracing_subscriber::EnvFilter::new("ghtui=info,octocrab=warn")
        }))
        .with(layer)
        .try_init();
}

async fn main_loop(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
) -> Result<()> {
    let mut events = EventStream::new();
    let mut redraw = interval(Duration::from_millis(500));
    redraw.tick().await;

    #[cfg(unix)]
    let mut sigterm = signal(SignalKind::terminate())
        .map_err(crate::error::Error::Io)?;
    #[cfg(unix)]
    let mut sighup = signal(SignalKind::hangup())
        .map_err(crate::error::Error::Io)?;

    loop {
        if app.needs_full_redraw {
            terminal.clear()?;
            app.needs_full_redraw = false;
        }
        terminal.draw(|f| ui::render(f, app))?;

        if let Some(cmd) = app.pending_suspend.take() {
            run_suspended(terminal, &cmd).await?;
            if let Err(e) = app.complete_suspend(&cmd).await {
                app.last_error = Some(e.to_string());
            }
        }

        if app.pending_action.is_some() {
            if let Err(e) = app.execute_pending_action().await {
                app.last_error = Some(e.to_string());
            }
            continue;
        }

        #[cfg(unix)]
        let signal_arm = async {
            tokio::select! {
                _ = sigterm.recv() => {}
                _ = sighup.recv() => {}
            }
        };
        #[cfg(not(unix))]
        let signal_arm = std::future::pending::<()>();

        let prefetch_arm = async {
            match app.prefetch_due_at {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            ev = events.next() => {
                match ev {
                    Some(Ok(Event::Key(k))) => app.handle_key(k).await?,
                    Some(Ok(Event::Resize(_, _))) => {}
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => break,
                }
            }
            Some(s) = app.sync_rx.recv() => {
                app.handle_sync_event(s).await?;
            }
            _ = prefetch_arm => {
                app.run_pending_prefetch().await;
            }
            _ = redraw.tick() => {}
            _ = signal_arm => {
                tracing::info!("received termination signal — shutting down");
                break;
            }
        }

        if app.should_quit {
            break;
        }
    }
    Ok(())
}

async fn run_suspended(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    cmd: &crate::app::SuspendCommand,
) -> Result<()> {
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = disable_raw_mode();
    let mut child = std::process::Command::new(&cmd.program)
        .args(&cmd.args)
        .spawn()
        .map_err(crate::error::Error::Io)?;
    let _ = child.wait();
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    let _ = stdout().flush();
    Ok(())
}
