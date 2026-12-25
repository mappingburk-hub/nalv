//! Turning application state into rectangles and glyphs.

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{TermMode, point_to_viewport};
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};

use crate::render::{GlyphKey, Layer, char_width};
use crate::session::Session;
use crate::theme::{Theme, dim};

#[derive(Debug, Clone, Copy)]
pub struct Cell {
    pub w: f32,
    pub h: f32,
}

/// Height of the tab bar and padding around the grid, in physical pixels.
pub fn bar_height(cell: Cell) -> f32 {
    (cell.h * 1.6).round()
}

pub fn padding(cell: Cell) -> f32 {
    (cell.w * 0.75).round()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarHit {
    Tab(usize),
    Close(usize),
    NewTab,
    Help,
}

/// Width of one tab, shrinking as more tabs open.
fn tab_width(count: usize, width: f32, cell: Cell) -> f32 {
    ((width - cell.w * 8.0) / count.max(1) as f32)
        .min(cell.w * 24.0)
        .floor()
        .max(1.0)
}

pub fn bar_hit(x: f32, count: usize, width: f32, cell: Cell) -> Option<BarHit> {
    let tab = tab_width(count, width, cell);
    let end = tab * count as f32;
    if x >= width - cell.w * 4.0 {
        Some(BarHit::Help)
    } else if x < end {
        let index = (x / tab) as usize;
        let close = tab >= cell.w * 8.0 && x - index as f32 * tab >= tab - cell.w * 3.0;
        Some(if close {
            BarHit::Close(index)
        } else {
            BarHit::Tab(index)
        })
    } else if x < end + cell.w * 4.0 {
        Some(BarHit::NewTab)
    } else {
        None
    }
}

pub fn draw_bar(
    layer: &mut Layer,
    theme: &Theme,
    titles: &[&str],
    active: usize,
    width: f32,
    cell: Cell,
) {
    let height = bar_height(cell);
    let y = ((height - cell.h) / 2.0).round();
    layer.rect(0.0, 0.0, width, height, theme.bar);
    let tab = tab_width(titles.len(), width, cell);
    for (i, title) in titles.iter().enumerate() {
        let x = i as f32 * tab;
        let color = if i == active {
            layer.rect(x, 0.0, tab - 1.0, height, theme.background);
            layer.rect(x, 0.0, tab - 1.0, (cell.h * 0.12).ceil(), theme.accent);
            theme.foreground
        } else {
            theme.muted
        };
        let closable = tab >= cell.w * 8.0;
        let columns = ((tab / cell.w) as usize).saturating_sub(if closable { 5 } else { 2 });
        let label = truncate(&format!("{} {title}", i + 1), columns);
        layer.text(&label, x + cell.w, y, cell.w, color);
        if closable {
            layer.text("×", x + tab - cell.w * 2.0, y, cell.w, theme.muted);
        }
    }
    layer.text(
        "+",
        tab * titles.len() as f32 + cell.w * 1.5,
        y,
        cell.w,
        theme.muted,
    );
    layer.text("?", width - cell.w * 2.5, y, cell.w, theme.muted);
}

pub fn truncate(text: &str, columns: usize) -> String {
    let total: usize = text.chars().map(char_width).sum();
    if total <= columns {
        return text.to_owned();
    }
    let mut used = 1;
    let mut out = String::new();
    for c in text.chars() {
        used += char_width(c);
        if used > columns {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Wrap text to a number of columns, breaking at spaces where possible.
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(2);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split_inclusive(' ') {
            let width: usize = word.chars().map(char_width).sum();
            if used + width > columns && used > 0 {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            for c in word.chars() {
                if used + char_width(c) > columns {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push(c);
                used += char_width(c);
            }
        }
        lines.push(line);
    }
    lines
}

/// Box-drawing and block characters are painted as rectangles so that borders
/// join up regardless of the font.
fn draw_builtin(layer: &mut Layer, c: char, x: f32, y: f32, cell: Cell, color: Rgb) -> bool {
    let (w, h) = (cell.w, cell.h);
    // Which arms reach out from the centre: left, right, up, down.
    let arms = match c {
        '─' => Some((true, true, false, false)),
        '│' => Some((false, false, true, true)),
        '┌' | '╭' => Some((false, true, false, true)),
        '┐' | '╮' => Some((true, false, false, true)),
        '└' | '╰' => Some((false, true, true, false)),
        '┘' | '╯' => Some((true, false, true, false)),
        '├' => Some((false, true, true, true)),
        '┤' => Some((true, false, true, true)),
        '┬' => Some((true, true, false, true)),
        '┴' => Some((true, true, true, false)),
        '┼' => Some((true, true, true, true)),
        _ => None,
    };
    if let Some((left, right, up, down)) = arms {
        let t = (w / 8.0).round().max(1.0);
        let cx = x + ((w - t) / 2.0).floor();
        let cy = y + ((h - t) / 2.0).floor();
        if left {
            layer.rect(x, cy, cx - x + t, t, color);
        }
        if right {
            layer.rect(cx, cy, x + w - cx, t, color);
        }
        if up {
            layer.rect(cx, y, t, cy - y + t, color);
        }
        if down {
            layer.rect(cx, cy, t, y + h - cy, color);
        }
        return true;
    }
    match c {
        '█' => layer.rect(x, y, w, h, color),
        '▀' => layer.rect(x, y, w, (h / 2.0).round(), color),
        '▄' => layer.rect(x, y + (h / 2.0).round(), w, h - (h / 2.0).round(), color),
        '▌' => layer.rect(x, y, (w / 2.0).round(), h, color),
        '▐' => layer.rect(x + (w / 2.0).round(), y, w - (w / 2.0).round(), h, color),
        _ => return false,
    }
    true
}

pub fn draw_terminal(
    layer: &mut Layer,
    theme: &Theme,
    session: &Session,
    origin: (f32, f32),
    cell: Cell,
    focused: bool,
) {
    let content = session.term.renderable_content();
    let overrides = content.colors;
    let line = (cell.h / 16.0).round().max(1.0);
    let show_cursor =
        content.mode.contains(TermMode::SHOW_CURSOR) && content.cursor.shape != CursorShape::Hidden;
    let cursor =
        point_to_viewport(content.display_offset, content.cursor.point).filter(|_| show_cursor);

    for item in content.display_iter {
        let Some(point) = point_to_viewport(content.display_offset, item.point) else {
            continue;
        };
        if point.line >= session.size.rows {
            continue;
        }
        let flags = item.cell.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let x = origin.0 + point.column.0 as f32 * cell.w;
        let y = origin.1 + point.line as f32 * cell.h;
        let width = if flags.contains(Flags::WIDE_CHAR) {
            cell.w * 2.0
        } else {
            cell.w
        };

        let mut fg = theme.resolve(item.cell.fg, overrides);
        let mut bg = theme.resolve(item.cell.bg, overrides);
        if flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if content.selection.is_some_and(|s| s.contains(item.point)) {
            bg = theme.selection;
        }
        let is_cursor = cursor == Some(point);
        let block = is_cursor && focused && content.cursor.shape == CursorShape::Block;
        if block {
            bg = theme.resolve(
                alacritty_terminal::vte::ansi::Color::Named(
                    alacritty_terminal::vte::ansi::NamedColor::Cursor,
                ),
                overrides,
            );
            fg = theme.background;
        }
        if bg != theme.background {
            layer.rect(x, y, width, cell.h, bg);
        }

        let c = item.cell.c;
        if !flags.contains(Flags::HIDDEN)
            && c != ' '
            && c != '\t'
            && !draw_builtin(layer, c, x, y, cell, fg)
        {
            let mut text = c.to_string();
            if let Some(extra) = item.cell.zerowidth() {
                text.extend(extra);
            }
            let key = GlyphKey {
                text,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
            };
            layer.glyph(key, x, y, fg);
        }
        if flags.intersects(Flags::ALL_UNDERLINES) {
            layer.rect(x, y + cell.h - line * 2.0, width, line, fg);
        }
        if flags.contains(Flags::STRIKEOUT) {
            layer.rect(x, y + (cell.h / 2.0).round(), width, line, fg);
        }
        if is_cursor && !block {
            let color = theme.cursor;
            match content.cursor.shape {
                CursorShape::Beam if focused => layer.rect(x, y, line * 2.0, cell.h, color),
                CursorShape::Underline if focused => {
                    layer.rect(x, y + cell.h - line * 2.0, width, line * 2.0, color)
                }
                _ => {
                    layer.rect(x, y, width, line, color);
                    layer.rect(x, y + cell.h - line, width, line, color);
                    layer.rect(x, y, line, cell.h, color);
                    layer.rect(x + width - line, y, line, cell.h, color);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Tone {
    Title,
    Text,
    Muted,
    Warning,
}

pub struct Panel {
    pub title: String,
    pub body: Vec<(Tone, String)>,
    pub footer: String,
    pub scroll: usize,
}

/// Draw a panel along the bottom of the window. Returns the largest scroll
/// offset that still shows new lines.
pub fn draw_panel(
    layer: &mut Layer,
    theme: &Theme,
    panel: &Panel,
    width: f32,
    height: f32,
    cell: Cell,
) -> usize {
    let pad = padding(cell);
    let columns = (((width - pad * 4.0) / cell.w) as usize).max(10);
    let lines: Vec<(Tone, String)> = panel
        .body
        .iter()
        .flat_map(|(tone, text)| wrap(text, columns).into_iter().map(|l| (*tone, l)))
        .collect();
    let available = height - bar_height(cell) - pad * 2.0;
    let max_rows = ((available / cell.h) as usize).saturating_sub(3).max(1);
    let rows = lines.len().min(max_rows);
    let max_scroll = lines.len() - rows;
    let scroll = panel.scroll.min(max_scroll);

    let box_height = (rows as f32 + 3.0) * cell.h;
    let top = (height - box_height - pad).max(0.0);
    layer.rect(pad, top, width - pad * 2.0, box_height, theme.panel);
    layer.rect(pad, top, width - pad * 2.0, 2.0, theme.accent);

    let x = pad * 2.0;
    let mut y = top + (cell.h * 0.4).round();
    layer.text(&truncate(&panel.title, columns), x, y, cell.w, theme.accent);
    y += cell.h * 1.2;
    for (tone, text) in lines.iter().skip(scroll).take(rows) {
        let color = match tone {
            Tone::Title => theme.accent,
            Tone::Text => theme.foreground,
            Tone::Muted => theme.muted,
            Tone::Warning => theme.warning,
        };
        layer.text(text, x, y, cell.w, color);
        y += cell.h;
    }
    y += (cell.h * 0.2).round();
    let footer = if max_scroll > 0 {
        format!(
            "↑↓ scroll ({}/{}) · {}",
            scroll + rows,
            lines.len(),
            panel.footer
        )
    } else {
        panel.footer.clone()
    };
    layer.text(&truncate(&footer, columns), x, y, cell.w, theme.muted);
    max_scroll
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Cell = Cell { w: 10.0, h: 20.0 };

    #[test]
    fn tab_bar_hit_testing() {
        assert_eq!(bar_hit(5.0, 2, 1000.0, CELL), Some(BarHit::Tab(0)));
        assert_eq!(bar_hit(230.0, 2, 1000.0, CELL), Some(BarHit::Close(0)));
        assert_eq!(bar_hit(250.0, 2, 1000.0, CELL), Some(BarHit::Tab(1)));
        assert_eq!(bar_hit(490.0, 2, 1000.0, CELL), Some(BarHit::NewTab));
        assert_eq!(bar_hit(990.0, 2, 1000.0, CELL), Some(BarHit::Help));
        assert_eq!(bar_hit(700.0, 2, 1000.0, CELL), None);
    }

    #[test]
    fn wrapping_and_truncating() {
        assert_eq!(wrap("one two three", 8), ["one two ", "three"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(truncate("abcdef", 4), "abc…");
    }
}
