use tui_lipan::prelude::*;

use super::choice::ChoiceDemo;
use super::{PreviewHooks, PropControl, PropSpec, WidgetDemo, WidgetId, WidgetMeta};

pub(super) const BIG_TEXT: WidgetMeta = WidgetMeta {
    id: WidgetId::BigText,
    name: "BigText",
    category: "Display",
    summary: "Heading with pixel and FIGlet fonts and a narrow fallback",
    keywords: "big-text art ascii banner",
    create: || {
        ChoiceDemo::boxed(
            ("Heading", "Lipan"),
            "Font",
            &["Quadrant", "Pixel", "Small"],
            &[BigFont::Quadrant, BigFont::Pixel, BigFont::Small],
            6,
            |text, font| {
                BigText::new()
                    .text(text.to_owned())
                    .font(font)
                    .plain_fallback()
            },
            |text, font| {
                format!(
                    "BigText::new()\n    .text({text:?})\n    .font(BigFont::{font:?})\n    .plain_fallback()"
                )
            },
        )
    },
};

// A 3×2 four-color GIF. Keep the copied builder independent of files and codecs.
const SWATCH: &[u8] = &[
    71, 73, 70, 56, 57, 97, 3, 0, 2, 0, 129, 0, 0, 31, 52, 93, 50, 196, 182, 255, 177, 70, 214, 64,
    100, 44, 0, 0, 0, 0, 3, 0, 2, 0, 0, 2, 5, 4, 67, 113, 12, 81, 0, 59,
];

pub(super) const IMAGE: WidgetMeta = WidgetMeta {
    id: WidgetId::Image,
    name: "Image",
    category: "Display",
    summary: "Fit an in-memory color swatch using half blocks",
    keywords: "image gif fit crop scale graphics alt",
    create: || {
        ChoiceDemo::boxed(
            ("Alt text", "Color swatch"),
            "Fit",
            &["Scale", "Cover"],
            &[ImageFit::Scale, ImageFit::Cover],
            8,
            |alt, fit| {
                Image::from_bytes(SWATCH)
                    .protocol(tui_lipan::ImageProtocol::Halfblocks)
                    .fit(fit)
                    .alt(alt)
                    .width(Length::Flex(1))
                    .height(Length::Flex(1))
                    .into()
            },
            |alt, fit| {
                let bytes = SWATCH
                    .chunks(10)
                    .map(|row| {
                        format!(
                            "    {},\n",
                            row.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
                        )
                    })
                    .collect::<String>();
                format!(
                    "Image::from_bytes([\n{bytes}])\n    .protocol(tui_lipan::ImageProtocol::Halfblocks)\n    .fit(ImageFit::{fit:?})\n    .alt({alt:?})\n    .width(Length::Flex(1))\n    .height(Length::Flex(1))"
                )
            },
        )
    },
};

pub(super) const QR_CODE: WidgetMeta = WidgetMeta {
    id: WidgetId::QrCode,
    name: "QrCode",
    category: "Display",
    summary: "QR payload and colors. Allow 29×15 cells for the sample",
    keywords: "qr-code barcode scan encode",
    create: || Box::new(QrDemo::default()),
};

#[derive(Debug)]
struct QrDemo {
    payload: String,
    inverted: bool,
}

impl Default for QrDemo {
    fn default() -> Self {
        Self {
            payload: "tui-lipan".into(),
            inverted: false,
        }
    }
}

const QR_FALLBACK: &str = "QR won't fit. Enlarge the view or shorten the payload.";

impl WidgetDemo for QrDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "text",
                label: "Payload",
                control: PropControl::Text(self.payload.clone()),
            },
            PropSpec {
                id: "variant",
                label: "Colors",
                control: PropControl::Choice {
                    selected: usize::from(self.inverted),
                    options: &["Normal", "Inverted"],
                },
            },
        ]
    }

    fn set_text(&mut self, id: &str, value: String) {
        if id == "text" {
            self.payload = value;
        }
    }

    fn cycle_choice(&mut self, id: &str, delta: isize) {
        if id == "variant" && delta % 2 != 0 {
            self.toggle_primary_variant();
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.inverted = !self.inverted;
    }

    fn preferred_preview_height(&self) -> u16 {
        QrCode::new(self.payload.as_str())
            .size()
            .map_or(15, |(_, h)| h)
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let qr = QrCode::new(self.payload.as_str())
            .fit_within(hooks.stage_size)
            .fallback(Text::new(QR_FALLBACK));
        if self.inverted {
            qr.invert().into()
        } else {
            qr.into()
        }
    }

    fn emit_widget_code(&self) -> String {
        self.code((29, 15))
    }

    fn emit_for_stage(&self, size: (u16, u16)) -> Option<String> {
        Some(self.code(size))
    }
}

impl QrDemo {
    fn code(&self, size: (u16, u16)) -> String {
        let mut code = format!(
            "QrCode::new({:?})\n    .fit_within({size:?})\n    .fallback(Text::new({QR_FALLBACK:?}))",
            self.payload
        );
        if self.inverted {
            code.push_str("\n    .invert()");
        }
        code
    }
}

pub(super) const DIFF_VIEW: WidgetMeta = WidgetMeta {
    id: WidgetId::DiffView,
    name: "DiffView",
    category: "Input",
    summary: "Compare a line in split or unified mode",
    keywords: "diff-view code changes before after",
    create: || {
        ChoiceDemo::boxed(
            ("After", "jobs = 8"),
            "Mode",
            &["Unified", "Split"],
            &[DiffViewMode::Unified, DiffViewMode::Split],
            6,
            |after, mode| {
                let diff = DiffView::with_content("jobs = 2", after);
                if mode == DiffViewMode::Unified {
                    diff.mode(mode).into()
                } else {
                    diff.into()
                }
            },
            |after, mode| {
                let mut code = format!("DiffView::with_content(\"jobs = 2\", {after:?})");
                if mode == DiffViewMode::Unified {
                    code.push_str("\n    .mode(DiffViewMode::Unified)");
                }
                code
            },
        )
    },
};

pub(super) const TERMINAL: WidgetMeta = WidgetMeta {
    id: WidgetId::Terminal,
    name: "Terminal",
    category: "Terminal",
    summary: "Static terminal output without a shell",
    keywords: "terminal vt console output",
    create: || {
        ChoiceDemo::boxed(
            ("Output", "Build complete"),
            "Border",
            &["On", "Off"],
            &[true, false],
            5,
            |output, border| {
                let terminal = Terminal::new()
                    .content(output)
                    .focusable(false)
                    .show_cursor(false);
                if border {
                    terminal.border(true).into()
                } else {
                    terminal.into()
                }
            },
            |output, border| {
                let mut code = format!(
                    "Terminal::new()\n    .content({output:?})\n    .focusable(false)\n    .show_cursor(false)"
                );
                if border {
                    code.push_str("\n    .border(true)");
                }
                code
            },
        )
    },
};

pub(super) const MANAGED_TERMINAL: WidgetMeta = WidgetMeta {
    id: WidgetId::ManagedTerminal,
    name: "ManagedTerminal",
    category: "Terminal",
    summary: "Idle terminal with manual start. No process runs",
    keywords: "terminal pty placeholder",
    create: || {
        ChoiceDemo::boxed(
            ("Placeholder", "Waiting for launch"),
            "Idle label",
            &["Custom", "Default"],
            &[true, false],
            5,
            |text, custom| {
                let terminal = ManagedTerminal::new().auto_start(false);
                if custom {
                    terminal.placeholder(text).into()
                } else {
                    terminal.into()
                }
            },
            |text, custom| {
                let mut code = "ManagedTerminal::new()\n    .auto_start(false)".to_owned();
                if custom {
                    code.push_str(&format!("\n    .placeholder({text:?})"));
                }
                code
            },
        )
    },
};
