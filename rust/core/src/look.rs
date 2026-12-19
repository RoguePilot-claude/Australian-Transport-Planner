//! The looks Settings offers, and the colours the home-screen widgets take in each, so the
//! widgets match the app. The app's own colours for each look are in the `Look` global in
//! rust/android/ui/app.slint; the widgets' are picked from the same ones.

/// The looks in the order Settings lists them, by the name `look.txt` keeps; app.slint
/// numbers them the same way.
/// Never rename or remove one: the name is what `look.txt` keeps. New looks go on the end.
pub const LOOKS: [&str; 12] =
    ["navy", "board", "mapfirst", "aurora", "bottom", "home", "old", "purple", "rusty", "auckland", "sydney", "queensland"];

/// The look to open with: the one saved, else the layout tried before looks came (Map first
/// and One home screen carry over, Tabs at the bottom too), else Network Navy, the default.
pub fn look_from(saved_look: &str, saved_layout: &str) -> usize {
    if let Some(i) = LOOKS.iter().position(|l| *l == saved_look.trim()) {
        return i;
    }
    let name = match saved_layout.trim() {
        "1" => "bottom",
        "2" => "mapfirst",
        "3" => "home",
        _ => "navy",
    };
    LOOKS.iter().position(|l| *l == name).unwrap_or(0)
}

/// A widget's colours, as 0xAARRGGBB. `key` names the backgrounds and the plain badge the
/// widget's Java code picks from its drawables (`widget_bg_<key>`, `widget_row_<key>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetLook {
    /// "navy", "board", "mapfirst", "aurora", "purple", "rusty", "auckland", "sydney",
    /// "queensland", "qldnight", "light" or "dark".
    pub key: &'static str,
    /// The widget's background, and the card each train sits on over it (for checking that
    /// text reads; the drawables draw them).
    pub page: u32,
    pub row: u32,
    /// The trip's name at the top.
    pub title: u32,
    /// Times and the pinned trip's next step.
    pub ink: u32,
    /// Each train's way to change.
    pub label: u32,
    /// Arrival times, platforms and other small print.
    pub faint: u32,
    /// The ⇄ and ↻ buttons.
    pub button: u32,
    /// "Worked out at 08:00".
    pub footer: u32,
    /// Badges with no live news, and the "PINNED" tag.
    pub plain: u32,
    /// Live news: on time, running late, cancelled or another problem.
    pub good: u32,
    pub late: u32,
    pub bad: u32,
    /// Capitals, as on a station's departure board.
    pub caps: bool,
}

// Live-news colours that read on dark and on light backgrounds, as the app's `Tone` has them.
const GOOD_DARK: u32 = 0xFF81C784;
const LATE_DARK: u32 = 0xFFFFB74D;
const BAD_DARK: u32 = 0xFFEF9A9A;
const GOOD_LIGHT: u32 = 0xFF2E7D32;
const LATE_LIGHT: u32 = 0xFFB45309;
const BAD_LIGHT: u32 = 0xFFC62828;

/// The widgets' colours in the look named `look` (one of [LOOKS]; anything else is Network
/// Navy). The two looks that follow the phone's light or dark colours do so here too, by
/// `night`; the Old look keeps the widget as it first was, dark.
pub fn widget_look(look: &str, night: bool) -> WidgetLook {
    match look {
        "board" => WidgetLook {
            key: "board",
            page: 0xFF000000,
            row: 0xFF141414,
            title: 0xFFFFB300,
            ink: 0xFFF2F2F2,
            label: 0xFFE0E0E0,
            faint: 0xFF9A9A9A,
            button: 0xFFFFB300,
            footer: 0xFF8A8A8A,
            plain: 0xFFFFB300,
            good: GOOD_DARK,
            late: LATE_DARK,
            bad: BAD_DARK,
            caps: true,
        },
        "mapfirst" => WidgetLook {
            key: "mapfirst",
            page: 0xFFFFFFFF,
            row: 0xFFF3F5F4,
            title: 0xFF1D2522,
            ink: 0xFF1D2522,
            label: 0xFF2B3532,
            faint: 0xFF5A6662,
            button: 0xFF00796B,
            footer: 0xFF6B7773,
            plain: 0xFF00796B,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
        "aurora" => WidgetLook {
            key: "aurora",
            // The middle of the gradient, with each card a little lighter.
            page: 0xFF1E1B4B,
            row: 0xFF302E5C,
            title: 0xFFFFFFFF,
            ink: 0xFFEEF2FF,
            label: 0xFFE0E7FF,
            faint: 0xFFA5B4FC,
            button: 0xFFC7D2FE,
            footer: 0xFF9AA5E8,
            plain: 0xFF4FE3C1,
            good: GOOD_DARK,
            late: LATE_DARK,
            bad: BAD_DARK,
            caps: false,
        },
        // Purple Train, from the purple app icon: lavender page, deep purple ink, violet.
        "purple" => WidgetLook {
            key: "purple",
            page: 0xFFF4F0FF,
            row: 0xFFFFFFFF,
            title: 0xFF3B1785,
            ink: 0xFF1E0B45,
            label: 0xFF2D1660,
            faint: 0xFF6B5A92,
            button: 0xFF7C3AED,
            footer: 0xFF6B5A92,
            plain: 0xFF7C3AED,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
        // Rusty Robot, from the rusty app icon: charcoal, cream lettering and rust orange.
        "rusty" => WidgetLook {
            key: "rusty",
            page: 0xFF1F1918,
            row: 0xFF2C2321,
            title: 0xFFF08A32,
            ink: 0xFFF1E4C8,
            label: 0xFFE6D7B8,
            faint: 0xFFA8998A,
            button: 0xFFF08A32,
            footer: 0xFF9A8B7C,
            plain: 0xFFF08A32,
            good: GOOD_DARK,
            late: LATE_DARK,
            bad: BAD_DARK,
            caps: false,
        },
        // Auckland style, after the AT Mobile app's colours: deep navy, ocean blue, white cards.
        "auckland" => WidgetLook {
            key: "auckland",
            page: 0xFFF2F5F8,
            row: 0xFFFFFFFF,
            title: 0xFF041E42,
            ink: 0xFF041E42,
            label: 0xFF16324F,
            faint: 0xFF566579,
            button: 0xFF0068AF,
            footer: 0xFF566579,
            plain: 0xFF0068AF,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
        // Sydney style, after the Opal Travel app's colours: NSW navy on light grey.
        "sydney" => WidgetLook {
            key: "sydney",
            page: 0xFFF2F2F2,
            row: 0xFFFFFFFF,
            title: 0xFF002664,
            ink: 0xFF22272B,
            label: 0xFF22272B,
            faint: 0xFF5B6166,
            button: 0xFF002664,
            footer: 0xFF5B6166,
            plain: 0xFF002664,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
        // Queensland style, after the Translink app's colours: charcoal and orange, light or
        // dark with the phone as that app is.
        "queensland" if !night => WidgetLook {
            key: "queensland",
            page: 0xFFF5F4F3,
            row: 0xFFFFFFFF,
            title: 0xFF231F20,
            ink: 0xFF231F20,
            label: 0xFF3A3536,
            faint: 0xFF655F60,
            button: 0xFFB34D00,
            footer: 0xFF655F60,
            plain: 0xFFB34D00,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
        "queensland" => WidgetLook {
            key: "qldnight",
            page: 0xFF1A1818,
            row: 0xFF262323,
            title: 0xFFFFFFFF,
            ink: 0xFFF2EEEE,
            label: 0xFFE4DEDE,
            faint: 0xFFB0A8A9,
            button: 0xFFFF9A3C,
            footer: 0xFF9C9495,
            plain: 0xFFFF9A3C,
            good: GOOD_DARK,
            late: LATE_DARK,
            bad: BAD_DARK,
            caps: false,
        },
        "bottom" | "home" if !night => WidgetLook {
            key: "light",
            page: 0xFFF7F8FA,
            row: 0xFFEBEEF2,
            title: 0xFF1B1E23,
            ink: 0xFF1B1E23,
            label: 0xFF2A2F37,
            faint: 0xFF5F6670,
            button: 0xFF4B5563,
            footer: 0xFF6B7280,
            plain: 0xFF0072CE,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
        "bottom" | "home" | "old" => WidgetLook {
            key: "dark",
            page: 0xFF1B1E23,
            row: 0xFF26292E,
            title: 0xFFFFFFFF,
            ink: 0xFFFFFFFF,
            label: 0xF2FFFFFF,
            faint: 0xA6FFFFFF,
            button: 0xB3FFFFFF,
            footer: 0x80FFFFFF,
            plain: 0xFF64B5F6,
            good: GOOD_DARK,
            late: LATE_DARK,
            bad: BAD_DARK,
            caps: false,
        },
        // Network Navy, the default: PTV's navy on a pale page with white cards.
        _ => WidgetLook {
            key: "navy",
            page: 0xFFEEF1F6,
            row: 0xFFFFFFFF,
            title: 0xFF13254A,
            ink: 0xFF13233F,
            label: 0xFF1F2F4D,
            faint: 0xFF5B6680,
            button: 0xFF0072CE,
            footer: 0xFF5B6680,
            plain: 0xFF0072CE,
            good: GOOD_LIGHT,
            late: LATE_LIGHT,
            bad: BAD_LIGHT,
            caps: false,
        },
    }
}

impl WidgetLook {
    /// The look for the widget's Java code, split by U+001F: key, then title, ink, label,
    /// faint, button, footer, plain, good, late and bad as "#AARRGGBB", then "1" or "0" for
    /// capitals.
    pub fn encode(&self) -> String {
        let mut parts = vec![self.key.to_string()];
        for c in [self.title, self.ink, self.label, self.faint, self.button, self.footer, self.plain, self.good, self.late, self.bad] {
            parts.push(format!("#{c:08X}"));
        }
        parts.push(if self.caps { "1" } else { "0" }.to_string());
        parts.join("\u{1f}")
    }
}

/// Whether a colour is dark enough that white reads better on it than black (WCAG relative
/// luminance under 0.179): for the phone's status-bar icons over the app's colours.
pub fn is_dark(r: u8, g: u8, b: u8) -> bool {
    let ch = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b) < 0.179
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fg` drawn over the solid `bg`.
    fn over(fg: u32, bg: u32) -> u32 {
        let a = (fg >> 24) as f64 / 255.0;
        let mix = |s: u32| -> u32 {
            let f = ((fg >> s) & 0xFF) as f64;
            let b = ((bg >> s) & 0xFF) as f64;
            ((f * a + b * (1.0 - a)).round() as u32) << s
        };
        0xFF00_0000 | mix(16) | mix(8) | mix(0)
    }

    /// WCAG's contrast ratio between two solid colours.
    fn contrast(a: u32, b: u32) -> f64 {
        let lum = |c: u32| {
            let ch = |s: u32| {
                let v = ((c >> s) & 0xFF) as f64 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn widget_text_reads_in_every_look() {
        for look in LOOKS {
            for night in [false, true] {
                let w = widget_look(look, night);
                for bg in [w.page, w.row] {
                    let check = |name: &str, c: u32, min: f64| {
                        let ratio = contrast(over(c, bg), bg);
                        assert!(ratio >= min, "{look} (night {night}): {name} {c:08X} on {bg:08X} is only {ratio:.2}");
                    };
                    for (name, c) in [("title", w.title), ("ink", w.ink), ("label", w.label)] {
                        check(name, c, 4.5);
                    }
                    for (name, c) in [("faint", w.faint), ("button", w.button), ("plain", w.plain), ("good", w.good), ("late", w.late), ("bad", w.bad)] {
                        check(name, c, 3.0);
                    }
                    check("footer", w.footer, 2.5);
                }
            }
        }
    }

    #[test]
    fn looks_that_follow_the_phone_do_so_and_the_rest_dont() {
        assert_eq!(widget_look("bottom", false).key, "light");
        assert_eq!(widget_look("home", true).key, "dark");
        assert_eq!(widget_look("old", false).key, "dark");
        assert_eq!(widget_look("queensland", false).key, "queensland");
        assert_eq!(widget_look("queensland", true).key, "qldnight");
        for look in ["navy", "board", "mapfirst", "aurora", "purple", "rusty", "auckland", "sydney"] {
            assert_eq!(widget_look(look, false), widget_look(look, true));
            assert_eq!(widget_look(look, true).key, look);
        }
        assert_eq!(widget_look("nonsense", true).key, "navy");
        assert!(widget_look("board", false).caps);
    }

    #[test]
    fn looks_carry_over_from_the_old_layout_setting() {
        assert_eq!(LOOKS[look_from("aurora\n", "2")], "aurora");
        assert_eq!(LOOKS[look_from("", "2")], "mapfirst");
        assert_eq!(LOOKS[look_from("", "1")], "bottom");
        assert_eq!(LOOKS[look_from("", "")], "navy");
        assert_eq!(LOOKS[look_from("rusty", "1")], "rusty");
        assert_eq!(LOOKS[look_from("queensland", "")], "queensland");
    }

    /// Settings and app.slint number the looks by their place here, and look.txt keeps
    /// their names, so the ones already shipped stay where they are.
    #[test]
    fn shipped_looks_keep_their_place() {
        let shipped = ["navy", "board", "mapfirst", "aurora", "bottom", "home", "old", "purple", "rusty", "auckland", "sydney", "queensland"];
        assert_eq!(&LOOKS[..shipped.len()], &shipped[..]);
    }

    #[test]
    fn the_look_encodes_for_the_widget() {
        let parts: Vec<String> = widget_look("board", false).encode().split('\u{1f}').map(String::from).collect();
        assert_eq!(parts.len(), 12);
        assert_eq!(parts[0], "board");
        assert_eq!(parts[1], "#FFFFB300");
        assert_eq!(parts[11], "1");
    }

    #[test]
    fn dark_colours_get_light_icons() {
        // Network Navy's header, Purple Train's, black: light icons. White, Network Navy's page,
        // Queensland style's light page: dark icons.
        assert!(is_dark(0x13, 0x25, 0x4a) && is_dark(0x8e, 0x3c, 0xf2) && is_dark(0, 0, 0));
        assert!(!is_dark(0xff, 0xff, 0xff) && !is_dark(0xf5, 0xf4, 0xf3) && !is_dark(0xee, 0xf1, 0xf6));
    }
}
