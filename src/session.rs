//! One terminal session: a shell running in a PTY plus its emulated screen.

use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::Instant;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config as TermConfig, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::config;

/// Forwards events raised by the emulator to the application.
#[derive(Clone)]
pub struct Listener(Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

impl GridSize {
    fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows as u16,
            cols: self.cols as u16,
            pixel_width: self.cell_width.saturating_mul(self.cols as u16),
            pixel_height: self.cell_height.saturating_mul(self.rows as u16),
        }
    }

    pub fn window_size(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows as u16,
            num_cols: self.cols as u16,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }
}

pub enum PtyMessage {
    Output(Vec<u8>),
    Exited,
}

pub struct Session {
    pub id: u64,
    pub term: Term<Listener>,
    pub title: String,
    pub default_title: String,
    pub events: Receiver<Event>,
    pub output: Receiver<PtyMessage>,
    pub size: GridSize,
    parser: Processor,
    input: Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

fn default_shell() -> String {
    if cfg!(windows) {
        // Prefer PowerShell 7, then Windows PowerShell.
        let found = std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|p| p.join("pwsh.exe").is_file())
        });
        if found {
            "pwsh.exe".into()
        } else {
            "powershell.exe".into()
        }
    } else {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into())
    }
}

impl Session {
    /// Start a shell. `wake` is called from a background thread whenever there
    /// is something new to process.
    pub fn spawn(
        id: u64,
        cfg: &config::Terminal,
        size: GridSize,
        wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> Result<Self> {
        let pair = native_pty_system()
            .openpty(size.pty())
            .context("cannot open a pseudo-terminal")?;

        let shell = if cfg.shell.is_empty() {
            default_shell()
        } else {
            cfg.shell.clone()
        };
        let mut cmd = CommandBuilder::new(&shell);
        cmd.args(&cfg.args);
        // macOS terminals conventionally start login shells.
        if cfg!(target_os = "macos") && cfg.shell.is_empty() && cfg.args.is_empty() {
            cmd.arg("-l");
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Nalv");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if let Some(dir) = std::env::current_dir()
            .ok()
            .filter(|d| d.parent().is_some())
            .or_else(dirs::home_dir)
        {
            cmd.cwd(dir);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("cannot start {shell}"))?;
        drop(pair.slave);
        let killer = child.clone_killer();

        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;

        // Bounded: a program that floods output is slowed down instead of
        // growing memory without limit.
        let (out_tx, output): (SyncSender<PtyMessage>, _) = sync_channel(64);

        let tx = out_tx.clone();
        let notify = wake.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(PtyMessage::Output(buf[..n].to_vec())).is_err() {
                            return;
                        }
                        notify();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });

        // Watched separately because ConPTY does not close the reader on exit.
        std::thread::spawn(move || {
            let _ = child.wait();
            // Give the reader a moment to deliver the last output.
            std::thread::sleep(std::time::Duration::from_millis(50));
            let _ = out_tx.send(PtyMessage::Exited);
            wake();
        });

        // Writes happen off the UI thread so a large paste cannot freeze it.
        let (input, input_rx) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in input_rx {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });

        let (event_tx, events) = channel();
        let term_config = TermConfig {
            scrolling_history: cfg.scrollback,
            ..TermConfig::default()
        };
        let term = Term::new(term_config, &size, Listener(event_tx));

        let name = std::path::Path::new(&shell)
            .file_stem()
            .map_or_else(|| shell.clone(), |s| s.to_string_lossy().into_owned());

        Ok(Self {
            id,
            term,
            title: name.clone(),
            default_title: name,
            events,
            output,
            size,
            parser: Processor::new(),
            input,
            master: pair.master,
            killer,
        })
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// Deadline of a pending synchronized update, if any.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    pub fn end_sync(&mut self) {
        self.parser.stop_sync(&mut self.term);
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(bytes.into());
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn resize(&mut self, size: GridSize) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.resize(size);
        if let Err(e) = self.master.resize(size.pty()) {
            log::warn!("cannot resize the pseudo-terminal: {e}");
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}
