use ratatui::style::{Color, Modifier, Style};

pub struct Theme {
    pub base: Color,
    pub mantle: Color,
    pub crust: Color,
    pub surface0: Color,
    pub surface1: Color,
    pub surface2: Color,
    pub overlay0: Color,
    pub overlay1: Color,
    pub overlay2: Color,
    pub subtext0: Color,
    pub subtext1: Color,
    pub text: Color,
    pub rosewater: Color,
    pub flamingo: Color,
    pub pink: Color,
    pub mauve: Color,
    pub red: Color,
    pub maroon: Color,
    pub peach: Color,
    pub yellow: Color,
    pub green: Color,
    pub teal: Color,
    pub sky: Color,
    pub sapphire: Color,
    pub blue: Color,
    pub lavender: Color,
}

pub const MOCHA: Theme = Theme {
    base: Color::Rgb(0x1e, 0x1e, 0x2e),
    mantle: Color::Rgb(0x18, 0x18, 0x25),
    crust: Color::Rgb(0x11, 0x11, 0x1b),
    surface0: Color::Rgb(0x31, 0x32, 0x44),
    surface1: Color::Rgb(0x45, 0x47, 0x5a),
    surface2: Color::Rgb(0x58, 0x5b, 0x70),
    overlay0: Color::Rgb(0x6c, 0x70, 0x86),
    overlay1: Color::Rgb(0x7f, 0x84, 0x9c),
    overlay2: Color::Rgb(0x93, 0x99, 0xb2),
    subtext0: Color::Rgb(0xa6, 0xad, 0xc8),
    subtext1: Color::Rgb(0xba, 0xc2, 0xde),
    text: Color::Rgb(0xcd, 0xd6, 0xf4),
    rosewater: Color::Rgb(0xf5, 0xe0, 0xdc),
    flamingo: Color::Rgb(0xf2, 0xcd, 0xcd),
    pink: Color::Rgb(0xf5, 0xc2, 0xe7),
    mauve: Color::Rgb(0xcb, 0xa6, 0xf7),
    red: Color::Rgb(0xf3, 0x8b, 0xa8),
    maroon: Color::Rgb(0xeb, 0xa0, 0xac),
    peach: Color::Rgb(0xfa, 0xb3, 0x87),
    yellow: Color::Rgb(0xf9, 0xe2, 0xaf),
    green: Color::Rgb(0xa6, 0xe3, 0xa1),
    teal: Color::Rgb(0x94, 0xe2, 0xd5),
    sky: Color::Rgb(0x89, 0xdc, 0xeb),
    sapphire: Color::Rgb(0x74, 0xc7, 0xec),
    blue: Color::Rgb(0x89, 0xb4, 0xfa),
    lavender: Color::Rgb(0xb4, 0xbe, 0xfe),
};

impl Theme {
    pub fn fg(&self) -> Style {
        Style::default().fg(self.text)
    }
    pub fn dim(&self) -> Style {
        Style::default().fg(self.overlay1)
    }
    pub fn muted(&self) -> Style {
        Style::default().fg(self.subtext0)
    }
    pub fn accent(&self) -> Style {
        Style::default().fg(self.mauve)
    }
    pub fn focus(&self) -> Style {
        Style::default().fg(self.sapphire).add_modifier(Modifier::BOLD)
    }
    pub fn selected(&self) -> Style {
        Style::default().bg(self.surface0)
    }
    pub fn ok(&self) -> Style {
        Style::default().fg(self.green)
    }
    pub fn warn(&self) -> Style {
        Style::default().fg(self.peach)
    }
    pub fn err(&self) -> Style {
        Style::default().fg(self.red)
    }
    pub fn block_border(&self, focused: bool) -> Style {
        if focused {
            Style::default().fg(self.sapphire)
        } else {
            Style::default().fg(self.surface1)
        }
    }
    pub fn title(&self) -> Style {
        Style::default().fg(self.lavender).add_modifier(Modifier::BOLD)
    }
}
