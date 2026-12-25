//! Nalv: a fast, cross-platform terminal with optional AI assistance.

// No console window behind the app on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai;
mod app;
mod config;
mod input;
mod render;
mod session;
mod theme;
mod view;

use std::path::PathBuf;

use anyhow::{Result, bail};
use winit::event_loop::EventLoop;

const USAGE: &str = "Usage: nalv [--config <file>] [-e <program> [args...]] [--version] [--help]";

struct Args {
    config: Option<PathBuf>,
    command: Vec<String>,
}

fn parse_args() -> Result<Option<Args>> {
    let mut args = Args {
        config: None,
        command: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("nalv {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--config" => match it.next() {
                Some(path) => args.config = Some(path.into()),
                None => bail!("--config needs a file path\n{USAGE}"),
            },
            "-e" => args.command = it.by_ref().collect(),
            other => bail!("unknown argument: {other}\n{USAGE}"),
        }
    }
    Ok(Some(args))
}

fn main() -> Result<()> {
    env_logger::init();
    let Some(args) = parse_args()? else {
        return Ok(());
    };
    let (mut config, warning) = config::Config::load(args.config.as_deref());
    if let Some((program, rest)) = args.command.split_first() {
        config.terminal.shell = program.clone();
        config.terminal.args = rest.to_vec();
    }

    let event_loop = EventLoop::<app::UserEvent>::with_user_event().build()?;
    let mut app = app::App::new(config, warning, event_loop.create_proxy());
    event_loop.run_app(&mut app)?;
    app.into_result()
}
