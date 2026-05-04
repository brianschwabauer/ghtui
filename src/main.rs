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
    }

    impl Args {
        pub fn parse() -> Self {
            let mut cd_file = None;
            let mut args = std::env::args().skip(1);
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--cd-file" => {
                        cd_file = args.next().map(PathBuf::from);
                    }
                    "--help" | "-h" => {
                        println!("ghtui — fast minimal GitHub TUI");
                        println!();
                        println!("USAGE:");
                        println!("  ghtui [--cd-file PATH]");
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
            Args { cd_file }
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

    let cfg = Config::load()?;
    let auth = auth::load()?;
    let gh = Github::new(&auth.token).await?;
    let cache = Cache::open(&config::cache_db_path())?;
    let (sync_tx, sync_rx) = Syncer::spawn(cache.clone(), gh.clone(), cfg.sync_interval_secs);

    let mut app = App::new(cache, gh, sync_tx, sync_rx, cfg, args.cd_file).await?;
    {
        let query = app.bootstrap_all_prs_query();
        let _ = app.sync_tx.send(crate::sync::SyncRequest::RefreshAllPrs { query }).await;
        let _ = app.sync_tx.send(crate::sync::SyncRequest::RefreshFeed).await;
    }

    let mut terminal = enter_terminal()?;
    let result = main_loop(&mut app, &mut terminal).await;
    leave_terminal(&mut terminal)?;
    result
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

fn init_logging() {
    let path = config::log_path();
    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use tracing_subscriber::prelude::*;
        let layer = tracing_subscriber::fmt::layer()
            .with_writer(std::sync::Mutex::new(file))
            .with_ansi(false);
        let _ = tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("ghtui=info,octocrab=warn")
            }))
            .with(layer)
            .try_init();
    }
}

async fn main_loop(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
) -> Result<()> {
    let mut events = EventStream::new();
    let mut redraw = interval(Duration::from_millis(500));
    redraw.tick().await;

    loop {
        if app.needs_full_redraw {
            terminal.clear()?;
            app.needs_full_redraw = false;
        }
        terminal.draw(|f| ui::render(f, app))?;

        if let Some(cmd) = app.pending_suspend.take() {
            run_suspended(terminal, &cmd).await?;
        }

        if app.pending_action.is_some() {
            if let Err(e) = app.execute_pending_action().await {
                app.last_error = Some(e.to_string());
            }
            continue;
        }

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
            _ = redraw.tick() => {}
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
