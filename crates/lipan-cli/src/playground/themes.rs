use tui_lipan::prelude::*;

/// Built-in theme presets available in the widget explorer.
#[derive(Clone, Copy, Debug)]
pub struct ThemeEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    pub ctor: &'static str,
    build: fn() -> Theme,
}

impl PartialEq for ThemeEntry {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ThemeEntry {}

impl ThemeEntry {
    pub fn build(self) -> Theme {
        (self.build)()
    }

    pub fn is_default(self) -> bool {
        self.id == "default"
    }
}

pub const THEMES: &[ThemeEntry] = &[
    ThemeEntry {
        id: "default",
        name: "Default",
        kind: "Dark",
        ctor: "Theme::default()",
        build: Theme::default,
    },
    ThemeEntry {
        id: "lipan",
        name: "Lipan",
        kind: "Dark",
        ctor: "Theme::lipan()",
        build: Theme::lipan,
    },
    ThemeEntry {
        id: "one_dark",
        name: "One Dark",
        kind: "Dark",
        ctor: "Theme::one_dark()",
        build: Theme::one_dark,
    },
    ThemeEntry {
        id: "dracula",
        name: "Dracula",
        kind: "Dark",
        ctor: "Theme::dracula()",
        build: Theme::dracula,
    },
    ThemeEntry {
        id: "nord",
        name: "Nord",
        kind: "Dark",
        ctor: "Theme::nord()",
        build: Theme::nord,
    },
    ThemeEntry {
        id: "gruvbox_dark",
        name: "Gruvbox Dark",
        kind: "Dark",
        ctor: "Theme::gruvbox_dark()",
        build: Theme::gruvbox_dark,
    },
    ThemeEntry {
        id: "catppuccin_mocha",
        name: "Catppuccin Mocha",
        kind: "Dark",
        ctor: "Theme::catppuccin_mocha()",
        build: Theme::catppuccin_mocha,
    },
    ThemeEntry {
        id: "catppuccin_macchiato",
        name: "Catppuccin Macchiato",
        kind: "Dark",
        ctor: "Theme::catppuccin_macchiato()",
        build: Theme::catppuccin_macchiato,
    },
    ThemeEntry {
        id: "catppuccin_frappe",
        name: "Catppuccin Frappe",
        kind: "Dark",
        ctor: "Theme::catppuccin_frappe()",
        build: Theme::catppuccin_frappe,
    },
    ThemeEntry {
        id: "tokyo_night",
        name: "Tokyo Night",
        kind: "Dark",
        ctor: "Theme::tokyo_night()",
        build: Theme::tokyo_night,
    },
    ThemeEntry {
        id: "solarized_dark",
        name: "Solarized Dark",
        kind: "Dark",
        ctor: "Theme::solarized_dark()",
        build: Theme::solarized_dark,
    },
    ThemeEntry {
        id: "monokai",
        name: "Monokai",
        kind: "Dark",
        ctor: "Theme::monokai()",
        build: Theme::monokai,
    },
    ThemeEntry {
        id: "rose_pine",
        name: "Rose Pine",
        kind: "Dark",
        ctor: "Theme::rose_pine()",
        build: Theme::rose_pine,
    },
    ThemeEntry {
        id: "rose_pine_moon",
        name: "Rose Pine Moon",
        kind: "Dark",
        ctor: "Theme::rose_pine_moon()",
        build: Theme::rose_pine_moon,
    },
    ThemeEntry {
        id: "kanagawa",
        name: "Kanagawa",
        kind: "Dark",
        ctor: "Theme::kanagawa()",
        build: Theme::kanagawa,
    },
    ThemeEntry {
        id: "everforest",
        name: "Everforest",
        kind: "Dark",
        ctor: "Theme::everforest()",
        build: Theme::everforest,
    },
    ThemeEntry {
        id: "flexoki_dark",
        name: "Flexoki Dark",
        kind: "Dark",
        ctor: "Theme::flexoki_dark()",
        build: Theme::flexoki_dark,
    },
    ThemeEntry {
        id: "ayu_dark",
        name: "Ayu Dark",
        kind: "Dark",
        ctor: "Theme::ayu_dark()",
        build: Theme::ayu_dark,
    },
    ThemeEntry {
        id: "ayu_mirage",
        name: "Ayu Mirage",
        kind: "Dark",
        ctor: "Theme::ayu_mirage()",
        build: Theme::ayu_mirage,
    },
    ThemeEntry {
        id: "nightfox",
        name: "Nightfox",
        kind: "Dark",
        ctor: "Theme::nightfox()",
        build: Theme::nightfox,
    },
    ThemeEntry {
        id: "nordfox",
        name: "Nordfox",
        kind: "Dark",
        ctor: "Theme::nordfox()",
        build: Theme::nordfox,
    },
    ThemeEntry {
        id: "night_owl",
        name: "Night Owl",
        kind: "Dark",
        ctor: "Theme::night_owl()",
        build: Theme::night_owl,
    },
    ThemeEntry {
        id: "material_palenight",
        name: "Material Palenight",
        kind: "Dark",
        ctor: "Theme::material_palenight()",
        build: Theme::material_palenight,
    },
    ThemeEntry {
        id: "oxocarbon",
        name: "Oxocarbon",
        kind: "Dark",
        ctor: "Theme::oxocarbon()",
        build: Theme::oxocarbon,
    },
    ThemeEntry {
        id: "zenburn",
        name: "Zenburn",
        kind: "Dark",
        ctor: "Theme::zenburn()",
        build: Theme::zenburn,
    },
    ThemeEntry {
        id: "ansi",
        name: "ANSI",
        kind: "Terminal",
        ctor: "Theme::ansi()",
        build: Theme::ansi,
    },
    ThemeEntry {
        id: "solarized_light",
        name: "Solarized Light",
        kind: "Light",
        ctor: "Theme::solarized_light()",
        build: Theme::solarized_light,
    },
    ThemeEntry {
        id: "gruvbox_light",
        name: "Gruvbox Light",
        kind: "Light",
        ctor: "Theme::gruvbox_light()",
        build: Theme::gruvbox_light,
    },
    ThemeEntry {
        id: "tokyo_night_day",
        name: "Tokyo Night Day",
        kind: "Light",
        ctor: "Theme::tokyo_night_day()",
        build: Theme::tokyo_night_day,
    },
    ThemeEntry {
        id: "catppuccin_latte",
        name: "Catppuccin Latte",
        kind: "Light",
        ctor: "Theme::catppuccin_latte()",
        build: Theme::catppuccin_latte,
    },
    ThemeEntry {
        id: "rose_pine_dawn",
        name: "Rose Pine Dawn",
        kind: "Light",
        ctor: "Theme::rose_pine_dawn()",
        build: Theme::rose_pine_dawn,
    },
    ThemeEntry {
        id: "flexoki_light",
        name: "Flexoki Light",
        kind: "Light",
        ctor: "Theme::flexoki_light()",
        build: Theme::flexoki_light,
    },
    ThemeEntry {
        id: "everforest_light_hard",
        name: "Everforest Light",
        kind: "Light",
        ctor: "Theme::everforest_light_hard()",
        build: Theme::everforest_light_hard,
    },
    ThemeEntry {
        id: "ayu_light",
        name: "Ayu Light",
        kind: "Light",
        ctor: "Theme::ayu_light()",
        build: Theme::ayu_light,
    },
];
