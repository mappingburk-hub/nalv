//! Color themes and the xterm 256-color palette.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub bar: Rgb,
    pub panel: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    pub warning: Rgb,
    pub ansi: [Rgb; 16],
}

const fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}

const DARK: Theme = Theme {
    foreground: rgb(0xd8dee9),
    background: rgb(0x14161b),
    cursor: rgb(0x8bd5ca),
    selection: rgb(0x334766),
    bar: rgb(0x0d0e12),
    panel: rgb(0x1e222b),
    muted: rgb(0x838a9c),
    accent: rgb(0x8bd5ca),
    warning: rgb(0xf5a97f),
    ansi: [
        rgb(0x3b4048),
        rgb(0xe06c75),
        rgb(0x98c379),
        rgb(0xe5c07b),
        rgb(0x61afef),
        rgb(0xc678dd),
        rgb(0x56b6c2),
        rgb(0xc8ccd4),
        rgb(0x5c6370),
        rgb(0xf08a93),
        rgb(0xb5e890),
        rgb(0xf7d794),
        rgb(0x82c4ff),
        rgb(0xdd9bf0),
        rgb(0x7fd6e0),
        rgb(0xffffff),
    ],
};

const LIGHT: Theme = Theme {
    foreground: rgb(0x24292f),
    background: rgb(0xfafafa),
    cursor: rgb(0x0969da),
    selection: rgb(0xc8ddf8),
    bar: rgb(0xe4e6ea),
    panel: rgb(0xeef0f3),
    muted: rgb(0x656d76),
    accent: rgb(0x0969da),
    warning: rgb(0xb35900),
    ansi: [
        rgb(0x24292f),
        rgb(0xcf222e),
        rgb(0x116329),
        rgb(0x7d4e00),
        rgb(0x0969da),
        rgb(0x8250df),
        rgb(0x1b7c83),
        rgb(0x6e7781),
        rgb(0x57606a),
        rgb(0xa40e26),
        rgb(0x1a7f37),
        rgb(0x633c01),
        rgb(0x218bff),
        rgb(0x9a63e8),
        rgb(0x20737a),
        rgb(0x8c959f),
    ],
};

impl Theme {
    pub fn by_name(name: &str) -> Self {
        match name {
            "nalv-light" => LIGHT,
            _ => DARK,
        }
    }

    /// Color for a palette index, ignoring runtime overrides.
    pub fn indexed(&self, index: usize) -> Rgb {
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = index - 16;
                let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                Rgb {
                    r: level(i / 36),
                    g: level(i / 6 % 6),
                    b: level(i % 6),
                }
            }
            232..=255 => {
                let v = (8 + (index - 232) * 10) as u8;
                Rgb { r: v, g: v, b: v }
            }
            i if i == NamedColor::Background as usize => self.background,
            i if i == NamedColor::Cursor as usize => self.cursor,
            i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                dim(self.ansi[i - NamedColor::DimBlack as usize])
            }
            i if i == NamedColor::DimForeground as usize => dim(self.foreground),
            _ => self.foreground,
        }
    }

    /// Resolve a cell color, honouring colors the running program has redefined.
    pub fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb,
            Color::Indexed(i) => overrides[i as usize].unwrap_or_else(|| self.indexed(i as usize)),
            Color::Named(n) => overrides[n].unwrap_or_else(|| self.indexed(n as usize)),
        }
    }
}

pub fn dim(c: Rgb) -> Rgb {
    let f = |v: u8| (u16::from(v) * 2 / 3) as u8;
    Rgb {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_cube_and_grayscale() {
        let t = Theme::by_name("nalv-dark");
        assert_eq!(t.indexed(16), rgb(0x000000));
        assert_eq!(t.indexed(196), rgb(0xff0000));
        assert_eq!(t.indexed(231), rgb(0xffffff));
        assert_eq!(t.indexed(232), rgb(0x080808));
        assert_eq!(t.indexed(255), rgb(0xeeeeee));
    }
}
