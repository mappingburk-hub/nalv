//! The window, its tabs, and all user interaction.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermMode, viewport_to_point};
use anyhow::{Result, anyhow};
use arboard::Clipboard;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

use crate::ai::{self, Provider};
use crate::config::Config;
use crate::input;
use crate::render::{Layer, Renderer};
use crate::session::{GridSize, PtyMessage, Session};
use crate::theme::Theme;
use crate::view::{self, BarHit, Cell, Panel, Tone};

pub enum UserEvent {
    /// A shell produced output or exited.
    Pty,
    Ai {
        generation: u64,
        result: Result<String, String>,
    },
}

enum Overlay {
    None,
    Help,
    Notice(String),
    ConfirmPaste(String),
    Ask(String),
    Preview(ai::Request),
    Waiting,
    Answer {
        text: String,
        command: Option<String>,
    },
}

#[derive(Clone, Copy)]
enum Action {
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    SelectTab(usize),
    Copy,
    Paste,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Explain,
    Ask,
    Help,
}

/// Application shortcuts. macOS uses Command; other systems use Ctrl+Shift so
/// that plain Ctrl keys still reach the shell.
fn shortcut(base: &Key, mods: ModifiersState) -> Option<Action> {
    if let Key::Named(NamedKey::Tab) = base
        && mods.control_key()
    {
        return Some(if mods.shift_key() {
            Action::PreviousTab
        } else {
            Action::NextTab
        });
    }
    // Windows reports AltGr as Ctrl+Alt; it types characters, not shortcuts.
    if cfg!(windows) && mods.control_key() && mods.alt_key() {
        return None;
    }
    let Key::Character(s) = base else { return None };
    let c = s.chars().next()?.to_ascii_lowercase();
    let mac = cfg!(target_os = "macos");
    let primary = if mac {
        mods.super_key()
    } else {
        mods.control_key()
    };
    if !primary {
        // Alt+1..9 also switches tabs outside macOS.
        if !mac && mods.alt_key() && !mods.control_key() {
            return c
                .to_digit(10)
                .filter(|&d| d > 0)
                .map(|d| Action::SelectTab(d as usize - 1));
        }
        return None;
    }
    match c {
        '=' | '+' => return Some(Action::ZoomIn),
        '-' => return Some(Action::ZoomOut),
        '0' => return Some(Action::ZoomReset),
        '1'..='9' if mac => return Some(Action::SelectTab(c as usize - '1' as usize)),
        _ => {}
    }
    if mac {
        match (c, mods.shift_key()) {
            ('t', false) => Some(Action::NewTab),
            ('w', false) => Some(Action::CloseTab),
            ('c', false) => Some(Action::Copy),
            ('v', false) => Some(Action::Paste),
            ('e', true) => Some(Action::Explain),
            ('a', true) => Some(Action::Ask),
            ('/', _) => Some(Action::Help),
            _ => None,
        }
    } else if mods.shift_key() {
        match c {
            't' => Some(Action::NewTab),
            'w' => Some(Action::CloseTab),
            'c' => Some(Action::Copy),
            'v' => Some(Action::Paste),
            'e' => Some(Action::Explain),
            'a' => Some(Action::Ask),
            'h' => Some(Action::Help),
            _ => None,
        }
    } else {
        None
    }
}

fn help_lines() -> Vec<(Tone, String)> {
    let mac = cfg!(target_os = "macos");
    let m = if mac { "Cmd+" } else { "Ctrl+Shift+" };
    let s = if mac { "Cmd+Shift+" } else { "Ctrl+Shift+" };
    let zoom = if mac { "Cmd" } else { "Ctrl" };
    let number = if mac { "Cmd" } else { "Alt" };
    let mut rows = vec![
        (format!("{m}T / {m}W"), "New tab / close tab"),
        ("Ctrl+Tab".into(), "Next tab (add Shift for previous)"),
        (format!("{number}+1..9"), "Jump to a tab"),
        (format!("{m}C / {m}V"), "Copy / paste"),
        ("Right click".into(), "Copy the selection, or paste"),
        ("Shift+PageUp/Down".into(), "Scroll through history"),
        (format!("{zoom} + / - / 0"), "Zoom in / out / reset"),
        (format!("{s}E"), "Explain the selection or screen with AI"),
        (format!("{s}A"), "Ask AI for a command"),
    ];
    if cfg!(windows) {
        rows.push(("Ctrl+C / Ctrl+V".into(), "Copy selection / paste"));
    }
    rows.into_iter()
        .map(|(keys, what)| (Tone::Text, format!("{keys:<28}{what}")))
        .collect()
}

struct Graphics {
    window: Arc<Window>,
    renderer: Renderer,
}

pub struct App {
    config: Config,
    theme: Theme,
    proxy: EventLoopProxy<UserEvent>,
    /// Set while a wake-up event is queued, to avoid flooding the event loop.
    woken: Arc<AtomicBool>,
    graphics: Option<Graphics>,
    sessions: Vec<Session>,
    active: usize,
    next_id: u64,
    overlay: Overlay,
    panel_scroll: usize,
    /// Tab that was active when the current panel opened.
    overlay_tab: Option<u64>,
    max_panel_scroll: usize,
    provider: Provider,
    ai_generation: u64,
    clipboard: Option<Clipboard>,
    mods: ModifiersState,
    mouse: PhysicalPosition<f64>,
    held: Option<u8>,
    selecting: bool,
    last_click: Option<(Instant, (usize, usize))>,
    clicks: u8,
    wheel: f32,
    zoom: f32,
    focused: bool,
    error: Option<anyhow::Error>,
}

impl App {
    pub fn new(config: Config, warning: Option<String>, proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            theme: Theme::by_name(&config.terminal.theme),
            provider: Provider::from_name(&config.ai.provider),
            zoom: config.font.size,
            overlay: warning.map_or(Overlay::None, Overlay::Notice),
            config,
            proxy,
            woken: Arc::default(),
            graphics: None,
            sessions: Vec::new(),
            active: 0,
            next_id: 0,
            panel_scroll: 0,
            overlay_tab: None,
            max_panel_scroll: 0,
            ai_generation: 0,
            clipboard: Clipboard::new()
                .map_err(|e| log::warn!("clipboard unavailable: {e}"))
                .ok(),
            mods: ModifiersState::empty(),
            mouse: PhysicalPosition::new(0.0, 0.0),
            held: None,
            selecting: false,
            last_click: None,
            clicks: 0,
            wheel: 0.0,
            focused: true,
            error: None,
        }
    }

    pub fn into_result(self) -> Result<()> {
        self.error.map_or(Ok(()), Err)
    }

    fn redraw(&self) {
        if let Some(g) = &self.graphics {
            g.window.request_redraw();
        }
    }

    fn cell(&self) -> Cell {
        self.graphics
            .as_ref()
            .map_or(Cell { w: 1.0, h: 1.0 }, |g| Cell {
                w: g.renderer.cell_width,
                h: g.renderer.cell_height,
            })
    }

    fn grid_size(&self) -> GridSize {
        let cell = self.cell();
        let (width, height) = self
            .graphics
            .as_ref()
            .map_or((800.0, 600.0), |g| g.renderer.size());
        let pad = view::padding(cell);
        GridSize {
            cols: (((width - pad * 2.0) / cell.w) as usize).clamp(2, 1000),
            rows: (((height - view::bar_height(cell) - pad) / cell.h) as usize).clamp(1, 1000),
            cell_width: cell.w as u16,
            cell_height: cell.h as u16,
        }
    }

    fn resize_sessions(&mut self) {
        let size = self.grid_size();
        for s in &mut self.sessions {
            s.resize(size);
        }
    }

    fn session(&self) -> Option<&Session> {
        self.sessions.get(self.active)
    }

    fn session_mut(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(self.active)
    }

    fn new_tab(&mut self) -> Result<()> {
        let proxy = self.proxy.clone();
        let woken = self.woken.clone();
        let wake = move || {
            if !woken.swap(true, Ordering::AcqRel) {
                let _ = proxy.send_event(UserEvent::Pty);
            }
        };
        let session = Session::spawn(self.next_id, &self.config.terminal, self.grid_size(), wake)?;
        self.next_id += 1;
        self.sessions.push(session);
        self.switch_to(self.sessions.len() - 1);
        Ok(())
    }

    fn open_tab(&mut self) {
        if let Err(e) = self.new_tab() {
            self.overlay = Overlay::Notice(format!("{e:#}"));
        }
        self.redraw();
    }

    fn switch_to(&mut self, index: usize) {
        if index < self.sessions.len() {
            self.active = index;
            // A paste or command confirmed for one shell must never reach another.
            let tab_bound = !matches!(
                self.overlay,
                Overlay::None | Overlay::Help | Overlay::Notice(_)
            );
            if tab_bound && self.overlay_tab != Some(self.sessions[index].id) {
                self.close_overlay();
            }
            self.selecting = false;
            self.held = None;
            self.update_title();
            self.redraw();
        }
    }

    fn close_tab(&mut self, index: usize, event_loop: &ActiveEventLoop) {
        if index >= self.sessions.len() {
            return;
        }
        self.sessions.remove(index);
        if self.sessions.is_empty() {
            event_loop.exit();
            return;
        }
        let next = if index < self.active {
            self.active - 1
        } else {
            self.active
        };
        self.switch_to(next.min(self.sessions.len() - 1));
    }

    fn update_title(&self) {
        if let (Some(g), Some(s)) = (&self.graphics, self.session()) {
            g.window.set_title(&format!("{} — Nalv", s.title));
        }
    }

    /// Process shell output for a limited time so the window stays responsive.
    fn pump(&mut self, event_loop: &ActiveEventLoop) {
        self.woken.store(false, Ordering::Release);
        let mut exited = Vec::new();
        let mut more = false;
        let count = self.sessions.len();
        let share = Duration::from_millis(12) / count.max(1) as u32;
        for offset in 0..count {
            let s = &mut self.sessions[(self.active + offset) % count];
            let turn = Instant::now();
            loop {
                if turn.elapsed() > share {
                    more = true;
                    break;
                }
                match s.output.try_recv() {
                    Ok(PtyMessage::Output(bytes)) => s.advance(&bytes),
                    Ok(PtyMessage::Exited) => exited.push(s.id),
                    Err(_) => break,
                }
            }
        }
        self.handle_terminal_events();
        for id in exited {
            if let Some(i) = self.sessions.iter().position(|s| s.id == id) {
                self.close_tab(i, event_loop);
            }
        }
        if more && !self.woken.swap(true, Ordering::AcqRel) {
            let _ = self.proxy.send_event(UserEvent::Pty);
        }
        self.redraw();
    }

    fn handle_terminal_events(&mut self) {
        let mut title_changed = false;
        for s in &mut self.sessions {
            while let Ok(event) = s.events.try_recv() {
                match event {
                    TermEvent::Title(t) => {
                        s.title = t.chars().filter(|c| !c.is_control()).take(200).collect();
                        title_changed = true;
                    }
                    TermEvent::ResetTitle => {
                        s.title = s.default_title.clone();
                        title_changed = true;
                    }
                    TermEvent::PtyWrite(text) => s.write(text.into_bytes()),
                    TermEvent::ColorRequest(index, format) => {
                        let color =
                            s.term.colors()[index].unwrap_or_else(|| self.theme.indexed(index));
                        s.write(format(color).into_bytes());
                    }
                    TermEvent::TextAreaSizeRequest(format) => {
                        s.write(format(s.size.window_size()).into_bytes())
                    }
                    // Programs may copy to the clipboard (OSC 52) but never read it.
                    TermEvent::ClipboardStore(_, text) => {
                        if let Some(c) = &mut self.clipboard {
                            let _ = c.set_text(text);
                        }
                    }
                    _ => {}
                }
            }
        }
        if title_changed {
            self.update_title();
        }
    }

    fn selection_text(&self) -> Option<String> {
        self.session()?
            .term
            .selection_to_string()
            .filter(|t| !t.is_empty())
    }

    fn copy(&mut self) -> bool {
        let Some(text) = self.selection_text() else {
            return false;
        };
        if let Some(c) = &mut self.clipboard
            && let Err(e) = c.set_text(text)
        {
            log::warn!("cannot copy: {e}");
        }
        true
    }

    fn paste(&mut self) {
        let Some(text) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) else {
            return;
        };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let bracketed = self
            .session()
            .is_some_and(|s| s.mode().contains(TermMode::BRACKETED_PASTE));
        // Without bracketed paste, every newline would run a command at once.
        if !bracketed && text.contains('\n') {
            self.open_overlay(Overlay::ConfirmPaste(text));
        } else {
            self.send_paste(&text);
        }
    }

    fn send_paste(&mut self, text: &str) {
        if let Some(s) = self.session_mut() {
            s.term.selection = None;
            s.term.scroll_display(Scroll::Bottom);
            let bracketed = s.mode().contains(TermMode::BRACKETED_PASTE);
            s.write(input::encode_paste(text, bracketed));
        }
        self.redraw();
    }

    fn open_overlay(&mut self, overlay: Overlay) {
        self.overlay = overlay;
        self.overlay_tab = self.session().map(|s| s.id);
        self.panel_scroll = 0;
        self.redraw();
    }

    fn close_overlay(&mut self) {
        // Any reply still in flight is now stale.
        self.ai_generation += 1;
        self.open_overlay(Overlay::None);
    }

    fn screen_text(&self) -> String {
        let Some(s) = self.session() else {
            return String::new();
        };
        let offset = s.term.grid().display_offset();
        let start = viewport_to_point(offset, alacritty_terminal::index::Point::new(0, Column(0)));
        let end = viewport_to_point(
            offset,
            alacritty_terminal::index::Point::new(
                s.term.screen_lines() - 1,
                Column(s.term.columns() - 1),
            ),
        );
        s.term.bounds_to_string(start, end).trim_end().to_owned()
    }

    fn shell_name(&self) -> String {
        self.session()
            .map(|s| s.default_title.clone())
            .unwrap_or_default()
    }

    fn run_action(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        match action {
            Action::NewTab => self.open_tab(),
            Action::CloseTab => self.close_tab(self.active, event_loop),
            Action::NextTab => self.switch_to((self.active + 1) % self.sessions.len().max(1)),
            Action::PreviousTab => {
                let n = self.sessions.len().max(1);
                self.switch_to((self.active + n - 1) % n);
            }
            Action::SelectTab(i) => self.switch_to(i),
            Action::Copy => {
                self.copy();
            }
            Action::Paste => self.paste(),
            Action::ZoomIn => self.set_zoom(self.zoom + 1.0),
            Action::ZoomOut => self.set_zoom(self.zoom - 1.0),
            Action::ZoomReset => self.set_zoom(self.config.font.size),
            Action::Help => self.open_overlay(Overlay::Help),
            Action::Explain | Action::Ask if !self.config.ai.enabled => {
                self.open_overlay(Overlay::Notice(
                    "AI features are turned off (ai.enabled = false).".into(),
                ));
            }
            Action::Explain => {
                let text = self.selection_text().unwrap_or_else(|| self.screen_text());
                let request = ai::explain_request(&text, &self.shell_name());
                self.open_overlay(Overlay::Preview(request));
            }
            Action::Ask => self.open_overlay(Overlay::Ask(String::new())),
        }
    }

    fn set_zoom(&mut self, size: f32) {
        self.zoom = size.clamp(6.0, 72.0);
        if let Some(g) = &mut self.graphics {
            g.renderer
                .set_font_size(self.zoom * g.window.scale_factor() as f32);
        }
        self.resize_sessions();
        self.redraw();
    }

    fn send_ai(&mut self, request: ai::Request) {
        self.ai_generation += 1;
        let generation = self.ai_generation;
        let provider = self.provider;
        let cfg = self.config.ai.clone();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = ai::send(provider, &cfg, &request);
            let _ = proxy.send_event(UserEvent::Ai { generation, result });
        });
        self.open_overlay(Overlay::Waiting);
    }

    /// Keys while a panel is open. Panels take all keyboard input, so nothing
    /// typed here can reach the shell by accident.
    fn overlay_key(&mut self, event: &KeyEvent) {
        let named = match &event.logical_key {
            Key::Named(n) => Some(*n),
            _ => None,
        };
        match named {
            Some(NamedKey::Escape) => return self.close_overlay(),
            Some(NamedKey::ArrowUp) => {
                self.panel_scroll = self
                    .panel_scroll
                    .min(self.max_panel_scroll)
                    .saturating_sub(1);
                return self.redraw();
            }
            Some(NamedKey::ArrowDown) => {
                self.panel_scroll = (self.panel_scroll + 1).min(self.max_panel_scroll);
                return self.redraw();
            }
            _ => {}
        }
        let enter = named == Some(NamedKey::Enter) && !event.repeat;
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Help | Overlay::Notice(_) => {
                if !enter {
                    return self.redraw();
                }
            }
            Overlay::ConfirmPaste(text) => {
                if enter {
                    self.send_paste(&text);
                } else {
                    self.overlay = Overlay::ConfirmPaste(text);
                }
            }
            Overlay::Ask(mut question) => {
                if enter && !question.trim().is_empty() {
                    let request = ai::command_request(question.trim(), &self.shell_name());
                    return self.open_overlay(Overlay::Preview(request));
                }
                let primary = self.mods.control_key() || self.mods.super_key();
                if named == Some(NamedKey::Backspace) {
                    question.pop();
                } else if primary {
                    if matches!(&event.key_without_modifiers(), Key::Character(c) if c.eq_ignore_ascii_case("v"))
                        && let Some(text) = self.clipboard.as_mut().and_then(|c| c.get_text().ok())
                    {
                        question.extend(text.chars().filter(|c| !c.is_control()));
                    }
                } else if let Some(text) = &event.text {
                    question.extend(text.chars().filter(|c| !c.is_control()));
                }
                self.overlay = Overlay::Ask(question);
            }
            Overlay::Preview(request) => {
                if enter {
                    return self.send_ai(request);
                }
                if named == Some(NamedKey::Tab) {
                    self.provider = self.provider.other();
                }
                self.overlay = Overlay::Preview(request);
            }
            Overlay::Waiting => self.overlay = Overlay::Waiting,
            Overlay::Answer { text, command } => match command {
                Some(command) if enter => {
                    // Typed at the prompt without a newline: the user decides.
                    self.send_paste(&command);
                }
                command => self.overlay = Overlay::Answer { text, command },
            },
            Overlay::None => {}
        }
        self.redraw();
    }

    fn key(&mut self, event: KeyEvent, event_loop: &ActiveEventLoop) {
        if event.state != ElementState::Pressed {
            return;
        }
        let base = event.key_without_modifiers();
        if !matches!(self.overlay, Overlay::None) {
            return self.overlay_key(&event);
        }
        // Holding a shortcut must not open or close many tabs.
        if let Some(action) = shortcut(&base, self.mods) {
            if !event.repeat || matches!(action, Action::ZoomIn | Action::ZoomOut) {
                self.run_action(action, event_loop);
            }
            return;
        }
        // AltGr is reported as Ctrl+Alt, so require Alt to be up.
        if cfg!(windows)
            && self.mods.control_key()
            && !self.mods.alt_key()
            && !self.mods.shift_key()
            && let Key::Character(c) = &base
        {
            if c.eq_ignore_ascii_case("v") {
                return self.paste();
            }
            if c.eq_ignore_ascii_case("c") && self.copy() {
                if let Some(s) = self.session_mut() {
                    s.term.selection = None;
                }
                return self.redraw();
            }
        }
        let mods = self.mods;
        // Elsewhere Alt is always Meta; on macOS Option normally types characters.
        let meta = !cfg!(target_os = "macos") || self.config.terminal.option_as_meta;
        let Some(s) = self.session_mut() else { return };
        if mods.shift_key() && !s.mode().contains(TermMode::ALT_SCREEN) {
            let scroll = match &event.logical_key {
                Key::Named(NamedKey::PageUp) => Some(Scroll::PageUp),
                Key::Named(NamedKey::PageDown) => Some(Scroll::PageDown),
                _ => None,
            };
            if let Some(scroll) = scroll {
                s.term.scroll_display(scroll);
                return self.redraw();
            }
        }
        if mods.super_key() {
            return;
        }
        let text = event.text.as_deref();
        if let Some(bytes) =
            input::encode_key(&event.logical_key, &base, text, mods, s.mode(), meta)
        {
            s.term.selection = None;
            s.term.scroll_display(Scroll::Bottom);
            s.write(bytes);
            self.redraw();
        }
    }

    /// Grid cell under the mouse, and which half of it.
    fn cell_at_mouse(&self) -> Option<(usize, usize, Side)> {
        let s = self.session()?;
        let cell = self.cell();
        let x = (self.mouse.x as f32 - view::padding(cell)).max(0.0);
        let y = (self.mouse.y as f32 - view::bar_height(cell)).max(0.0);
        let col = ((x / cell.w) as usize).min(s.size.cols - 1);
        let row = ((y / cell.h) as usize).min(s.size.rows - 1);
        let side = if x - col as f32 * cell.w > cell.w / 2.0 {
            Side::Right
        } else {
            Side::Left
        };
        Some((col, row, side))
    }

    /// Whether the running program wants mouse events. Shift overrides this so
    /// text can always be selected.
    fn mouse_reporting(&self) -> bool {
        !self.mods.shift_key()
            && self
                .session()
                .is_some_and(|s| s.mode().intersects(TermMode::MOUSE_MODE))
    }

    fn report_mouse(&self, button: u8, pressed: bool, motion: bool) {
        if let (Some(s), Some((col, row, _))) = (self.session(), self.cell_at_mouse()) {
            s.write(input::encode_mouse(
                button,
                col,
                row,
                pressed,
                motion,
                self.mods,
                s.mode(),
            ));
        }
    }

    fn mouse_button(
        &mut self,
        state: ElementState,
        button: MouseButton,
        event_loop: &ActiveEventLoop,
    ) {
        let pressed = state == ElementState::Pressed;
        let cell = self.cell();
        let in_bar = (self.mouse.y as f32) < view::bar_height(cell);

        if pressed && in_bar {
            let width = self.graphics.as_ref().map_or(0.0, |g| g.renderer.size().0);
            let hit = view::bar_hit(self.mouse.x as f32, self.sessions.len(), width, cell);
            match (hit, button) {
                (Some(BarHit::Tab(i) | BarHit::Close(i)), MouseButton::Middle)
                | (Some(BarHit::Close(i)), MouseButton::Left) => self.close_tab(i, event_loop),
                (Some(BarHit::Tab(i)), MouseButton::Left) => self.switch_to(i),
                (Some(BarHit::NewTab), MouseButton::Left) => self.open_tab(),
                (Some(BarHit::Help), MouseButton::Left) => self.open_overlay(Overlay::Help),
                _ => {}
            }
            return;
        }
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        let code = match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };
        if self.held == Some(code) && !pressed {
            self.held = None;
            self.report_mouse(code, false, false);
            return;
        }
        if pressed && self.mouse_reporting() {
            self.held = Some(code);
            self.report_mouse(code, true, false);
            return;
        }
        match (button, pressed) {
            (MouseButton::Left, true) => {
                let Some((col, row, side)) = self.cell_at_mouse() else {
                    return;
                };
                let repeat = self.last_click.is_some_and(|(t, at)| {
                    t.elapsed() < Duration::from_millis(400) && at == (col, row)
                });
                self.clicks = if repeat { self.clicks % 3 + 1 } else { 1 };
                self.last_click = Some((Instant::now(), (col, row)));
                let kind = match self.clicks {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                if let Some(s) = self.session_mut() {
                    let point = viewport_to_point(
                        s.term.grid().display_offset(),
                        alacritty_terminal::index::Point::new(row, Column(col)),
                    );
                    s.term.selection = Some(Selection::new(kind, point, side));
                    self.selecting = true;
                }
                self.redraw();
            }
            (MouseButton::Left, false) => self.selecting = false,
            (MouseButton::Right, true) => {
                if self.copy() {
                    if let Some(s) = self.session_mut() {
                        s.term.selection = None;
                    }
                    self.redraw();
                } else {
                    self.paste();
                }
            }
            _ => {}
        }
    }

    fn mouse_moved(&mut self, position: PhysicalPosition<f64>) {
        let before = self.cell_at_mouse().map(|c| (c.0, c.1));
        self.mouse = position;
        if let Some(g) = &self.graphics {
            let in_bar = (position.y as f32) < view::bar_height(self.cell());
            g.window.set_cursor(if in_bar {
                CursorIcon::Default
            } else {
                CursorIcon::Text
            });
        }
        let Some((col, row, side)) = self.cell_at_mouse() else {
            return;
        };
        if self.selecting {
            if let Some(s) = self.session_mut() {
                let point = viewport_to_point(
                    s.term.grid().display_offset(),
                    alacritty_terminal::index::Point::new(row, Column(col)),
                );
                if let Some(selection) = &mut s.term.selection {
                    selection.update(point, side);
                }
            }
            self.redraw();
        } else if before != Some((col, row)) && self.mouse_reporting() {
            let mode = self
                .session()
                .map(Session::mode)
                .unwrap_or(TermMode::empty());
            match self.held {
                Some(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                    self.report_mouse(b, true, true);
                }
                None if mode.contains(TermMode::MOUSE_MOTION) => self.report_mouse(3, true, true),
                _ => {}
            }
        }
    }

    fn scroll(&mut self, delta: MouseScrollDelta) {
        self.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / self.cell().h,
        };
        let lines = self.wheel.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.wheel -= lines as f32;
        if !matches!(self.overlay, Overlay::None) {
            self.panel_scroll = self
                .panel_scroll
                .min(self.max_panel_scroll)
                .saturating_add_signed(-lines as isize)
                .min(self.max_panel_scroll);
            return self.redraw();
        }
        let count = lines.unsigned_abs().min(50);
        if self.mouse_reporting() {
            for _ in 0..count {
                self.report_mouse(if lines > 0 { 64 } else { 65 }, true, false);
            }
            return;
        }
        let shift = self.mods.shift_key();
        let Some(s) = self.session_mut() else { return };
        if !shift
            && s.mode()
                .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        {
            // Full-screen programs such as `less` have no history of their own.
            let key = match (lines > 0, s.mode().contains(TermMode::APP_CURSOR)) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            s.write(key.repeat(count as usize).into_bytes());
        } else {
            s.term.scroll_display(Scroll::Delta(lines));
            self.redraw();
        }
    }

    fn panel(&self) -> Option<Panel> {
        let panel = |title: &str, body, footer: &str| {
            Some(Panel {
                title: title.into(),
                body,
                footer: footer.into(),
                scroll: self.panel_scroll,
            })
        };
        match &self.overlay {
            Overlay::None => None,
            Overlay::Help => panel("Nalv shortcuts", help_lines(), "Esc close"),
            Overlay::Notice(text) => {
                panel("Notice", vec![(Tone::Warning, text.clone())], "Esc close")
            }
            Overlay::ConfirmPaste(text) => panel(
                "Paste several lines? Each line may run as a command.",
                vec![(
                    Tone::Text,
                    text.chars()
                        .filter(|&c| c == '\n' || !c.is_control())
                        .collect(),
                )],
                "Enter paste · Esc cancel",
            ),
            Overlay::Ask(question) => panel(
                "Describe the command you need",
                vec![(Tone::Text, format!("> {question}▏"))],
                "Enter preview · Esc cancel",
            ),
            Overlay::Preview(request) => panel(
                "Review before sending",
                vec![
                    (
                        Tone::Title,
                        format!("To: {}", self.provider.describe(&self.config.ai)),
                    ),
                    (
                        Tone::Muted,
                        "Secrets are masked automatically, but check the text yourself.".into(),
                    ),
                    (Tone::Muted, "Instructions:".into()),
                    (Tone::Muted, request.system.clone()),
                    (Tone::Muted, "Your text:".into()),
                    (Tone::Text, request.user.clone()),
                ],
                "Enter send · Tab switch provider · Esc cancel",
            ),
            Overlay::Waiting => panel(
                "Waiting for the model…",
                vec![(Tone::Muted, self.provider.describe(&self.config.ai))],
                "Esc cancel",
            ),
            Overlay::Answer { text, command } => {
                let mut body = Vec::new();
                if let Some(command) = command {
                    body.push((Tone::Title, format!("Suggested: {command}")));
                    for warning in ai::risk::warnings(command) {
                        body.push((Tone::Warning, format!("Careful: this command {warning}.")));
                    }
                }
                body.push((Tone::Text, text.clone()));
                let footer = if command.is_some() {
                    "Enter put command at the prompt (does not run it) · Esc close"
                } else {
                    "Esc close"
                };
                panel("AI answer", body, footer)
            }
        }
    }

    fn draw(&mut self) {
        let cell = self.cell();
        let panel = self.panel();
        let Some(g) = &mut self.graphics else { return };
        let (width, height) = g.renderer.size();
        let mut base = Layer::default();
        let mut top = Layer::default();

        if let Some(s) = self.sessions.get(self.active) {
            let origin = (view::padding(cell), view::bar_height(cell));
            view::draw_terminal(&mut base, &self.theme, s, origin, cell, self.focused);
        }
        let titles: Vec<&str> = self.sessions.iter().map(|s| s.title.as_str()).collect();
        view::draw_bar(&mut base, &self.theme, &titles, self.active, width, cell);
        if let Some(panel) = panel {
            self.max_panel_scroll =
                view::draw_panel(&mut top, &self.theme, &panel, width, height, cell);
        }
        if let Err(e) = g.renderer.draw(self.theme.background, [base, top]) {
            log::error!("{e:#}");
        }
    }

    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let attributes = Window::default_attributes()
            .with_title("Nalv")
            .with_inner_size(LogicalSize::new(
                self.config.window.width,
                self.config.window.height,
            ))
            .with_min_inner_size(LogicalSize::new(320, 200));
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(|e| anyhow!("cannot create window: {e}"))?,
        );
        window.set_ime_allowed(true);
        let renderer = Renderer::new(
            window.clone(),
            event_loop.owned_display_handle(),
            &self.config.font.family,
            self.zoom * window.scale_factor() as f32,
        )?;
        window.request_redraw();
        self.graphics = Some(Graphics { window, renderer });
        self.new_tab()
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.graphics.is_none()
            && let Err(e) = self.start(event_loop)
        {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Pty => self.pump(event_loop),
            UserEvent::Ai { generation, result } => {
                if generation != self.ai_generation {
                    return;
                }
                let overlay = match result {
                    Ok(text) => Overlay::Answer {
                        command: ai::extract_command(&text),
                        text,
                    },
                    Err(e) => Overlay::Notice(e),
                };
                self.open_overlay(overlay);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Flush synchronized updates that a program never finished.
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        let mut flushed = false;
        for s in &mut self.sessions {
            match s.sync_deadline() {
                Some(t) if t <= now => {
                    s.end_sync();
                    flushed = true;
                }
                Some(t) => next = Some(next.map_or(t, |n| n.min(t))),
                None => {}
            }
        }
        if flushed {
            self.handle_terminal_events();
            self.redraw();
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(g) = &mut self.graphics {
                    g.renderer.resize(size.width, size.height);
                }
                // A minimised window reports zero; keep the old grid then.
                if size.width > 0 && size.height > 0 {
                    self.resize_sessions();
                }
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.set_zoom(self.zoom),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Occluded(false) => self.redraw(),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if let Some(s) = self.session()
                    && s.mode().contains(TermMode::FOCUS_IN_OUT)
                {
                    s.write(if focused {
                        b"\x1b[I".to_vec()
                    } else {
                        b"\x1b[O".to_vec()
                    });
                }
                self.redraw();
            }
            WindowEvent::ModifiersChanged(mods) => self.mods = mods.state(),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => self.key(event, event_loop),
            WindowEvent::Ime(Ime::Commit(text)) => match &mut self.overlay {
                Overlay::None => {
                    if let Some(s) = self.session() {
                        s.write(text.into_bytes());
                    }
                }
                Overlay::Ask(question) => {
                    question.extend(text.chars().filter(|c| !c.is_control()));
                    self.redraw();
                }
                _ => {}
            },
            WindowEvent::CursorMoved { position, .. } => self.mouse_moved(position),
            WindowEvent::MouseInput { state, button, .. } => {
                self.mouse_button(state, button, event_loop)
            }
            WindowEvent::MouseWheel { delta, .. } => self.scroll(delta),
            _ => {}
        }
    }
}
