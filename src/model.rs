//! JSON data model for ratl dialogs.
//!
//! The model is deliberately declarative: a dialog is a tree of elements plus a
//! small amount of presentation configuration.  Interactive elements carry an
//! `id`; that id is used as the key in the result object printed by the binary.

use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// A colour accepted by the JSON format.
///
/// Accepted forms:
/// * a name such as `"cyan"`, `"dark_gray"`, or `"reset"`
/// * a hex string such as `"#89b4fa"`
/// * an ANSI index such as `12`
/// * an RGB array such as `[137, 180, 250]`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorValue(pub Color);

impl Default for ColorValue {
    fn default() -> Self {
        Self(Color::Reset)
    }
}

impl<'de> Deserialize<'de> for ColorValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let color = match value {
            Value::String(text) => parse_color_name(&text).map_err(D::Error::custom)?,
            Value::Number(number) => {
                let index = number
                    .as_u64()
                    .filter(|index| *index <= u8::MAX as u64)
                    .ok_or_else(|| D::Error::custom("colour index must be between 0 and 255"))?;
                Color::Indexed(index as u8)
            }
            Value::Array(values) => {
                if values.len() != 3 {
                    return Err(D::Error::custom("RGB colours need exactly three values"));
                }
                let mut rgb = [0_u8; 3];
                for (slot, value) in rgb.iter_mut().zip(values) {
                    *slot = value
                        .as_u64()
                        .filter(|component| *component <= u8::MAX as u64)
                        .ok_or_else(|| {
                            D::Error::custom("RGB components must be integers from 0 to 255")
                        })? as u8;
                }
                Color::Rgb(rgb[0], rgb[1], rgb[2])
            }
            _ => {
                return Err(D::Error::custom(
                    "colour must be a name, hex string, ANSI index, or [r, g, b]",
                ));
            }
        };
        Ok(Self(color))
    }
}

pub(crate) fn parse_color_name(raw: &str) -> Result<Color, String> {
    let name = raw.trim();
    if let Some(hex) = name.strip_prefix('#') {
        return parse_hex_color(hex);
    }

    if let Some(inner) = name
        .strip_prefix("rgb(")
        .and_then(|value| value.strip_suffix(')'))
    {
        let components: Vec<&str> = inner.split(',').map(str::trim).collect();
        if components.len() != 3 {
            return Err(format!("invalid RGB colour {raw:?}"));
        }
        let mut rgb = [0_u8; 3];
        for (slot, component) in rgb.iter_mut().zip(components) {
            *slot = component
                .parse::<u8>()
                .map_err(|_| format!("invalid RGB component {component:?}"))?;
        }
        return Ok(Color::Rgb(rgb[0], rgb[1], rgb[2]));
    }

    let normalized = name.to_ascii_lowercase().replace([' ', '-'], "_");
    let color = match normalized.as_str() {
        "reset" | "default" => Color::Reset,
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "dark_gray" | "darkgray" | "dark_grey" | "darkgrey" => Color::DarkGray,
        "light_red" | "lightred" | "bright_red" => Color::LightRed,
        "light_green" | "lightgreen" | "bright_green" => Color::LightGreen,
        "light_yellow" | "lightyellow" | "bright_yellow" => Color::LightYellow,
        "light_blue" | "lightblue" | "bright_blue" => Color::LightBlue,
        "light_magenta" | "lightmagenta" | "bright_magenta" => Color::LightMagenta,
        "light_cyan" | "lightcyan" | "bright_cyan" => Color::LightCyan,
        "white" => Color::White,
        _ => return Err(format!("unknown colour {raw:?}")),
    };
    Ok(color)
}

fn parse_hex_color(hex: &str) -> Result<Color, String> {
    let expanded;
    let hex = match hex.len() {
        3 => {
            expanded = hex
                .chars()
                .flat_map(|character| [character, character])
                .collect::<String>();
            expanded.as_str()
        }
        6 => hex,
        _ => return Err(format!("hex colour #{hex} must have 3 or 6 digits")),
    };

    let red =
        u8::from_str_radix(&hex[0..2], 16).map_err(|_| format!("invalid hex colour #{hex}"))?;
    let green =
        u8::from_str_radix(&hex[2..4], 16).map_err(|_| format!("invalid hex colour #{hex}"))?;
    let blue =
        u8::from_str_radix(&hex[4..6], 16).map_err(|_| format!("invalid hex colour #{hex}"))?;
    Ok(Color::Rgb(red, green, blue))
}

/// Per-element overrides on top of the dialog theme.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StyleSpec {
    pub fg: Option<ColorValue>,
    #[serde(alias = "background")]
    pub bg: Option<ColorValue>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub dim: Option<bool>,
}

/// Behavior and helper text shared by controls and grouping containers.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlMeta {
    pub default: Option<Value>,
    pub readonly: bool,
    pub disabled: bool,
    pub required: bool,
    pub description: Option<String>,
    pub tooltip: Option<String>,
    pub help: Option<String>,
    pub visible_when: Option<String>,
    pub enabled_when: Option<String>,
    pub required_when: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextKind {
    #[default]
    Text,
    Password,
    Textarea,
    File,
    Date,
    Time,
    Color,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Overflow {
    #[default]
    Visible,
    Clip,
    Scroll,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    #[default]
    Visible,
    Hidden,
    Collapsed,
}

impl StyleSpec {
    pub fn apply(&self, mut style: Style) -> Style {
        if let Some(color) = self.fg {
            style = style.fg(color.0);
        }
        if let Some(color) = self.bg {
            style = style.bg(color.0);
        }
        if self.bold == Some(true) {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.italic == Some(true) {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.underlined == Some(true) {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        if self.dim == Some(true) {
            style = style.add_modifier(Modifier::DIM);
        }
        style
    }
}

/// A width expressed either in terminal cells or as a percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Cells(u16),
    Percent(u16),
}

impl Dimension {
    pub fn resolve(self, total: u16) -> u16 {
        match self {
            Self::Cells(cells) => cells,
            Self::Percent(percent) => {
                let percent = u32::from(percent.min(100));
                ((u32::from(total) * percent) / 100) as u16
            }
        }
    }
}

impl Default for Dimension {
    fn default() -> Self {
        Self::Percent(80)
    }
}

impl<'de> Deserialize<'de> for Dimension {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Cells(u16),
            Text(String),
        }

        match Raw::deserialize(deserializer)? {
            Raw::Cells(cells) => Ok(Self::Cells(cells)),
            Raw::Text(text) => {
                let text = text.trim();
                if let Some(percent) = text.strip_suffix('%') {
                    let percent = percent.trim().parse::<u16>().map_err(D::Error::custom)?;
                    if !(1..=100).contains(&percent) {
                        return Err(D::Error::custom("percentage width must be from 1 to 100"));
                    }
                    Ok(Self::Percent(percent))
                } else {
                    Ok(Self::Cells(text.parse::<u16>().map_err(D::Error::custom)?))
                }
            }
        }
    }
}

/// Colours and spacing used by a dialog.
#[derive(Debug, Clone)]
pub struct Theme {
    pub foreground: ColorValue,
    pub background: ColorValue,
    pub label: ColorValue,
    pub muted: ColorValue,
    pub border: ColorValue,
    pub title: ColorValue,
    pub accent: ColorValue,
    pub focus_foreground: ColorValue,
    pub focus_background: ColorValue,
    pub input_foreground: ColorValue,
    pub input_background: ColorValue,
    pub danger: ColorValue,
    pub error: ColorValue,
}

impl Theme {
    pub fn preset(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        let theme = match name.as_str() {
            "forest" => Self::default(),
            "dark" | "slate" => Self {
                foreground: ColorValue(Color::Rgb(226, 232, 240)),
                background: ColorValue(Color::Rgb(15, 23, 42)),
                label: ColorValue(Color::Rgb(226, 232, 240)),
                muted: ColorValue(Color::Rgb(148, 163, 184)),
                border: ColorValue(Color::Rgb(96, 165, 250)),
                title: ColorValue(Color::Rgb(241, 245, 249)),
                accent: ColorValue(Color::Rgb(96, 165, 250)),
                focus_foreground: ColorValue(Color::Rgb(15, 23, 42)),
                focus_background: ColorValue(Color::Rgb(96, 165, 250)),
                input_foreground: ColorValue(Color::Rgb(226, 232, 240)),
                input_background: ColorValue(Color::Rgb(30, 41, 59)),
                danger: ColorValue(Color::Rgb(248, 113, 113)),
                error: ColorValue(Color::Rgb(248, 113, 113)),
            },
            "catppuccin" | "mocha" => Self {
                foreground: ColorValue(Color::Rgb(205, 214, 244)),
                background: ColorValue(Color::Rgb(30, 30, 46)),
                label: ColorValue(Color::Rgb(205, 214, 244)),
                muted: ColorValue(Color::Rgb(108, 112, 134)),
                border: ColorValue(Color::Rgb(137, 180, 250)),
                title: ColorValue(Color::Rgb(180, 190, 254)),
                accent: ColorValue(Color::Rgb(166, 227, 161)),
                focus_foreground: ColorValue(Color::Rgb(30, 30, 46)),
                focus_background: ColorValue(Color::Rgb(137, 180, 250)),
                input_foreground: ColorValue(Color::Rgb(205, 214, 244)),
                input_background: ColorValue(Color::Rgb(49, 50, 68)),
                danger: ColorValue(Color::Rgb(243, 139, 168)),
                error: ColorValue(Color::Rgb(243, 139, 168)),
            },
            "nord" => Self {
                foreground: ColorValue(Color::Rgb(216, 222, 233)),
                background: ColorValue(Color::Rgb(46, 52, 64)),
                label: ColorValue(Color::Rgb(236, 239, 244)),
                muted: ColorValue(Color::Rgb(129, 161, 193)),
                border: ColorValue(Color::Rgb(136, 192, 208)),
                title: ColorValue(Color::Rgb(236, 239, 244)),
                accent: ColorValue(Color::Rgb(163, 190, 140)),
                focus_foreground: ColorValue(Color::Rgb(46, 52, 64)),
                focus_background: ColorValue(Color::Rgb(136, 192, 208)),
                input_foreground: ColorValue(Color::Rgb(236, 239, 244)),
                input_background: ColorValue(Color::Rgb(59, 66, 82)),
                danger: ColorValue(Color::Rgb(191, 97, 106)),
                error: ColorValue(Color::Rgb(191, 97, 106)),
            },
            "light" => Self {
                foreground: ColorValue(Color::Rgb(30, 41, 59)),
                background: ColorValue(Color::Rgb(248, 250, 252)),
                label: ColorValue(Color::Rgb(30, 41, 59)),
                muted: ColorValue(Color::Rgb(100, 116, 139)),
                border: ColorValue(Color::Rgb(59, 130, 246)),
                title: ColorValue(Color::Rgb(15, 23, 42)),
                accent: ColorValue(Color::Rgb(37, 99, 235)),
                focus_foreground: ColorValue(Color::Rgb(255, 255, 255)),
                focus_background: ColorValue(Color::Rgb(37, 99, 235)),
                input_foreground: ColorValue(Color::Rgb(15, 23, 42)),
                input_background: ColorValue(Color::Rgb(226, 232, 240)),
                danger: ColorValue(Color::Rgb(220, 38, 38)),
                error: ColorValue(Color::Rgb(220, 38, 38)),
            },
            "mono" | "high_contrast" => Self {
                foreground: ColorValue(Color::White),
                background: ColorValue(Color::Black),
                label: ColorValue(Color::White),
                muted: ColorValue(Color::Gray),
                border: ColorValue(Color::White),
                title: ColorValue(Color::White),
                accent: ColorValue(Color::Cyan),
                focus_foreground: ColorValue(Color::Black),
                focus_background: ColorValue(Color::Cyan),
                input_foreground: ColorValue(Color::White),
                input_background: ColorValue(Color::DarkGray),
                danger: ColorValue(Color::LightRed),
                error: ColorValue(Color::LightRed),
            },
            _ => return None,
        };
        Some(theme)
    }
}

impl Default for Theme {
    fn default() -> Self {
        // Forest green, matching rstl.sway's foot theme and sway borders.
        // Explicit RGB colours keep the dialog readable even when the
        // terminal's palette does not define a pleasant green.
        Self {
            foreground: ColorValue(Color::Reset),
            background: ColorValue(Color::Reset),
            label: ColorValue(Color::Reset),
            muted: ColorValue(Color::Rgb(101, 155, 117)),
            border: ColorValue(Color::Rgb(118, 168, 130)),
            title: ColorValue(Color::Rgb(232, 245, 234)),
            accent: ColorValue(Color::Rgb(131, 179, 148)),
            focus_foreground: ColorValue(Color::Rgb(0, 0, 0)),
            focus_background: ColorValue(Color::Rgb(118, 168, 130)),
            input_foreground: ColorValue(Color::Rgb(224, 230, 224)),
            input_background: ColorValue(Color::Rgb(37, 40, 37)),
            danger: ColorValue(Color::LightRed),
            error: ColorValue(Color::Red),
        }
    }
}

impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum ThemeDef {
            Name(String),
            Full {
                #[serde(default)]
                preset: Option<String>,
                #[serde(default)]
                name: Option<String>,
                #[serde(default)]
                foreground: Option<ColorValue>,
                #[serde(default)]
                background: Option<ColorValue>,
                #[serde(default)]
                label: Option<ColorValue>,
                #[serde(default)]
                muted: Option<ColorValue>,
                #[serde(default)]
                border: Option<ColorValue>,
                #[serde(default)]
                title: Option<ColorValue>,
                #[serde(default)]
                accent: Option<ColorValue>,
                #[serde(default)]
                focus_foreground: Option<ColorValue>,
                #[serde(default)]
                focus_background: Option<ColorValue>,
                #[serde(default)]
                input_foreground: Option<ColorValue>,
                #[serde(default)]
                input_background: Option<ColorValue>,
                #[serde(default)]
                danger: Option<ColorValue>,
                #[serde(default)]
                error: Option<ColorValue>,
            },
        }

        match ThemeDef::deserialize(deserializer)? {
            ThemeDef::Name(name) => Theme::preset(&name)
                .ok_or_else(|| D::Error::custom(format!("unknown theme preset {name:?}"))),
            ThemeDef::Full {
                preset,
                name,
                foreground,
                background,
                label,
                muted,
                border,
                title,
                accent,
                focus_foreground,
                focus_background,
                input_foreground,
                input_background,
                danger,
                error,
            } => {
                let base_name = preset.or(name);
                let base = match base_name {
                    Some(name) => Theme::preset(&name).ok_or_else(|| {
                        D::Error::custom(format!("unknown theme preset {name:?}"))
                    })?,
                    None => Theme::default(),
                };
                Ok(Theme {
                    foreground: foreground.unwrap_or(base.foreground),
                    background: background.unwrap_or(base.background),
                    label: label.unwrap_or(base.label),
                    muted: muted.unwrap_or(base.muted),
                    border: border.unwrap_or(base.border),
                    title: title.unwrap_or(base.title),
                    accent: accent.unwrap_or(base.accent),
                    focus_foreground: focus_foreground.unwrap_or(base.focus_foreground),
                    focus_background: focus_background.unwrap_or(base.focus_background),
                    input_foreground: input_foreground.unwrap_or(base.input_foreground),
                    input_background: input_background.unwrap_or(base.input_background),
                    danger: danger.unwrap_or(base.danger),
                    error: error.unwrap_or(base.error),
                })
            }
        }
    }
}

impl Theme {
    pub fn base(&self) -> Style {
        Style::default().fg(self.foreground.0).bg(self.background.0)
    }

    // Content styles leave the background unset so panels and layouts with
    // their own background color show through their children.
    pub fn label(&self) -> Style {
        Style::default().fg(self.label.0)
    }

    pub fn muted(&self) -> Style {
        Style::default().fg(self.muted.0)
    }

    pub fn focus(&self) -> Style {
        Style::default()
            .fg(self.focus_foreground.0)
            .bg(self.focus_background.0)
            .add_modifier(Modifier::BOLD)
    }

    pub fn input(&self) -> Style {
        Style::default()
            .fg(self.input_foreground.0)
            .bg(self.input_background.0)
    }

    pub fn accent(&self) -> Style {
        Style::default().fg(self.accent.0)
    }

    pub fn border(&self) -> Style {
        Style::default().fg(self.border.0)
    }

    pub fn title(&self) -> Style {
        Style::default()
            .fg(self.title.0)
            .add_modifier(Modifier::BOLD)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Column,
    Row,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Edge where a `<footer>` is pinned.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FooterPosition {
    Top,
    #[default]
    Bottom,
}

impl Align {
    pub fn as_ratatui(self) -> ratatui::layout::Alignment {
        match self {
            Self::Left => ratatui::layout::Alignment::Left,
            Self::Center => ratatui::layout::Alignment::Center,
            Self::Right => ratatui::layout::Alignment::Right,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CrossAlign {
    #[default]
    Stretch,
    Start,
    Center,
    End,
}

/// How an image is fitted into the space its element was given.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    /// Preserve the aspect ratio and leave empty space around the image.
    #[default]
    Contain,
    /// Preserve the aspect ratio and crop the image to fill the space.
    Cover,
    /// Stretch the image to the exact size of the element.
    Stretch,
}

/// Vertical placement of an image inside its element.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlign {
    Top,
    #[default]
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    #[default]
    #[serde(alias = "curved")]
    Rounded,
    #[serde(alias = "square")]
    Plain,
    Double,
    Thick,
    #[serde(
        alias = "square_dashed",
        alias = "double_dashed",
        alias = "light_double_dashed"
    )]
    Dashed,
    #[serde(
        alias = "rounded_dashed",
        alias = "curved_dashed",
        alias = "dashed_curved"
    )]
    CurvedDashed,
    #[serde(alias = "triple_dashed", alias = "light_triple_dashed")]
    Triple,
    #[serde(alias = "quadruple_dashed", alias = "light_quadruple_dashed")]
    Quadruple,
    #[serde(alias = "heavy_dashed", alias = "heavy_double_dashed")]
    HeavyDashed,
    #[serde(alias = "heavy_triple_dashed")]
    HeavyTriple,
    #[serde(alias = "heavy_quadruple_dashed")]
    HeavyQuadruple,
    Left,
    None,
}

/// Per-side spacing. A scalar applies to every side; an object can override
/// individual sides, for example `padding: {left: 1, right: 2}`.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(untagged)]
pub enum Spacing {
    #[default]
    Zero,
    Uniform(u16),
    Sides(SpacingSides),
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpacingSides {
    #[serde(default)]
    pub top: u16,
    #[serde(default)]
    pub right: u16,
    #[serde(default)]
    pub bottom: u16,
    #[serde(default)]
    pub left: u16,
}

impl Spacing {
    pub fn edges(self) -> SpacingSides {
        match self {
            Self::Zero => SpacingSides::default(),
            Self::Uniform(value) => SpacingSides {
                top: value,
                right: value,
                bottom: value,
                left: value,
            },
            Self::Sides(sides) => sides,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TableBorders {
    #[default]
    None,
    All,
    Horizontal,
    Vertical,
    Top,
    Right,
    Bottom,
    Left,
}

impl TableBorders {
    pub fn as_borders(self) -> ratatui::widgets::Borders {
        use ratatui::widgets::Borders;
        match self {
            Self::None => Borders::NONE,
            Self::All => Borders::ALL,
            Self::Horizontal => Borders::TOP | Borders::BOTTOM,
            Self::Vertical => Borders::LEFT | Borders::RIGHT,
            Self::Top => Borders::TOP,
            Self::Right => Borders::RIGHT,
            Self::Bottom => Borders::BOTTOM,
            Self::Left => Borders::LEFT,
        }
    }
}

impl BorderStyle {
    /// Border glyphs for this style. Ratatui 0.29 only provides the solid
    /// single/double/heavy sets, so the dashed variants are declared here.
    pub fn as_border_set(self) -> ratatui::symbols::border::Set {
        use ratatui::symbols::border::Set;
        match self {
            Self::Plain | Self::Left | Self::None => ratatui::symbols::border::PLAIN,
            Self::Rounded => ratatui::symbols::border::ROUNDED,
            Self::Double => ratatui::symbols::border::DOUBLE,
            Self::Thick => ratatui::symbols::border::THICK,
            Self::Dashed => Set {
                top_left: "┌",
                top_right: "┐",
                bottom_left: "└",
                bottom_right: "┘",
                vertical_left: "╎",
                vertical_right: "╎",
                horizontal_top: "╌",
                horizontal_bottom: "╌",
            },
            Self::CurvedDashed => Set {
                top_left: "╭",
                top_right: "╮",
                bottom_left: "╰",
                bottom_right: "╯",
                vertical_left: "╎",
                vertical_right: "╎",
                horizontal_top: "╌",
                horizontal_bottom: "╌",
            },
            Self::Triple => Set {
                top_left: "┌",
                top_right: "┐",
                bottom_left: "└",
                bottom_right: "┘",
                vertical_left: "┆",
                vertical_right: "┆",
                horizontal_top: "┄",
                horizontal_bottom: "┄",
            },
            Self::Quadruple => Set {
                top_left: "┌",
                top_right: "┐",
                bottom_left: "└",
                bottom_right: "┘",
                vertical_left: "┊",
                vertical_right: "┊",
                horizontal_top: "┈",
                horizontal_bottom: "┈",
            },
            Self::HeavyDashed => Set {
                top_left: "┏",
                top_right: "┓",
                bottom_left: "┗",
                bottom_right: "┛",
                vertical_left: "╏",
                vertical_right: "╏",
                horizontal_top: "╍",
                horizontal_bottom: "╍",
            },
            Self::HeavyTriple => Set {
                top_left: "┏",
                top_right: "┓",
                bottom_left: "┗",
                bottom_right: "┛",
                vertical_left: "┇",
                vertical_right: "┇",
                horizontal_top: "┅",
                horizontal_bottom: "┅",
            },
            Self::HeavyQuadruple => Set {
                top_left: "┏",
                top_right: "┓",
                bottom_left: "┗",
                bottom_right: "┛",
                vertical_left: "┋",
                vertical_right: "┋",
                horizontal_top: "┉",
                horizontal_bottom: "┉",
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ButtonAction {
    #[default]
    Submit,
    Cancel,
    /// Reset every control in the dialog to its declared default.
    Reset,
    /// Reset a single control to its declared default (`reset:<id>`).
    ResetControl(String),
    /// Reset every control inside a named box (`reset_box:<id>`).
    ResetBox(String),
    /// Move keyboard focus to a control (`focus:<id>`).
    Focus(String),
    /// Scroll the dialog content to bring an element into view (`scroll:<id>`).
    Scroll(String),
    /// Move focus to an element and scroll it into view (`move:<id>`).
    Move(String),
    /// Bring an element into view, focusing it when focusable (`navigate:<id>`).
    Navigate(String),
    FocusNext,
    FocusPrevious,
    SubmitSection(String),
    Toggle(String),
    /// Move a choice control's selection to the next option.
    ChoiceNext(String),
    /// Move a choice control's selection to the previous option.
    ChoicePrevious(String),
}

impl<'de> Deserialize<'de> for ButtonAction {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawAction {
            Simple(String),
            Detailed {
                #[serde(default)]
                action: Option<String>,
                #[serde(default)]
                reset: Option<String>,
                #[serde(default)]
                reset_box: Option<String>,
                #[serde(default)]
                focus: Option<String>,
                #[serde(default)]
                navigate: Option<String>,
            },
        }
        match RawAction::deserialize(deserializer)? {
            RawAction::Simple(text) => parse_button_action(&text).map_err(D::Error::custom),
            RawAction::Detailed {
                action,
                reset,
                reset_box,
                focus,
                navigate,
            } => {
                if let Some(id) = reset {
                    return Ok(Self::ResetControl(id));
                }
                if let Some(id) = reset_box {
                    return Ok(Self::ResetBox(id));
                }
                if let Some(id) = focus {
                    return Ok(Self::Focus(id));
                }
                if let Some(id) = navigate {
                    return Ok(Self::Navigate(id));
                }
                parse_button_action(action.as_deref().unwrap_or("submit")).map_err(D::Error::custom)
            }
        }
    }
}

fn parse_button_action(text: &str) -> Result<ButtonAction, String> {
    let text = text.trim();
    match text {
        "submit" | "return" | "save" => Ok(ButtonAction::Submit),
        "cancel" | "quit" | "exit" => Ok(ButtonAction::Cancel),
        "reset" => Ok(ButtonAction::Reset),
        "focus-next" => Ok(ButtonAction::FocusNext),
        "focus-previous" => Ok(ButtonAction::FocusPrevious),
        _ => {
            for (prefix, label, build) in [
                (
                    "reset:",
                    "reset",
                    ButtonAction::ResetControl as fn(String) -> ButtonAction,
                ),
                (
                    "reset_box:",
                    "reset_box",
                    ButtonAction::ResetBox as fn(String) -> ButtonAction,
                ),
                (
                    "focus:",
                    "focus",
                    ButtonAction::Focus as fn(String) -> ButtonAction,
                ),
                (
                    "scroll:",
                    "scroll",
                    ButtonAction::Scroll as fn(String) -> ButtonAction,
                ),
                (
                    "move:",
                    "move",
                    ButtonAction::Move as fn(String) -> ButtonAction,
                ),
                (
                    "navigate:",
                    "navigate",
                    ButtonAction::Navigate as fn(String) -> ButtonAction,
                ),
                (
                    "submit:",
                    "submit",
                    ButtonAction::SubmitSection as fn(String) -> ButtonAction,
                ),
                (
                    "toggle:",
                    "toggle",
                    ButtonAction::Toggle as fn(String) -> ButtonAction,
                ),
                (
                    "choice-next:",
                    "choice-next",
                    ButtonAction::ChoiceNext as fn(String) -> ButtonAction,
                ),
                (
                    "choice-previous:",
                    "choice-previous",
                    ButtonAction::ChoicePrevious as fn(String) -> ButtonAction,
                ),
            ] {
                if let Some(id) = text.strip_prefix(prefix) {
                    let id = id.trim();
                    if id.is_empty() {
                        return Err(format!("{label} target must not be empty"));
                    }
                    return Ok(build(id.to_owned()));
                }
            }
            Err(format!("unknown button action {text:?}"))
        }
    }
}

/// A keyboard combination declared in `<hotkeys>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyCombo {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let tokens: Vec<&str> = raw.split('+').map(str::trim).collect();
        let last = tokens.last().copied().unwrap_or("");
        if last.is_empty() {
            return Err("hotkey key must not be empty".to_owned());
        }
        let mut modifiers = KeyModifiers::NONE;
        for token in &tokens[..tokens.len().saturating_sub(1)] {
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= KeyModifiers::CONTROL,
                "alt" => modifiers |= KeyModifiers::ALT,
                "shift" => modifiers |= KeyModifiers::SHIFT,
                "super" | "cmd" | "meta" => modifiers |= KeyModifiers::SUPER,
                other => return Err(format!("unknown hotkey modifier {other:?}")),
            }
        }
        let code = match last.to_ascii_lowercase().as_str() {
            "esc" | "escape" => KeyCode::Esc,
            "enter" | "return" => KeyCode::Enter,
            "tab" if modifiers.contains(KeyModifiers::SHIFT) => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            "tab" => KeyCode::Tab,
            "backtab" => KeyCode::BackTab,
            "space" | " " => KeyCode::Char(' '),
            "backspace" => KeyCode::Backspace,
            "delete" | "del" => KeyCode::Delete,
            "insert" | "ins" => KeyCode::Insert,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "pageup" | "page-up" | "pgup" => KeyCode::PageUp,
            "pagedown" | "page-down" | "pgdn" => KeyCode::PageDown,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            other if other.starts_with('f') && other.len() > 1 && other.len() <= 3 => {
                let number = other[1..]
                    .parse::<u8>()
                    .map_err(|_| format!("unknown hotkey {raw:?}"))?;
                if !(1..=12).contains(&number) {
                    return Err(format!("unknown hotkey {raw:?}"));
                }
                KeyCode::F(number)
            }
            other => {
                let mut chars = other.chars();
                let (Some(character), None) = (chars.next(), chars.next()) else {
                    return Err(format!("unknown hotkey {raw:?}"));
                };
                if character.is_uppercase() {
                    modifiers |= KeyModifiers::SHIFT;
                }
                KeyCode::Char(character)
            }
        };
        Ok(Self { code, modifiers })
    }

    /// Plain character hotkeys are ignored while the user is typing into a
    /// text control, so bindings like `q` do not break form entry.
    pub fn is_plain_char(&self) -> bool {
        matches!(self.code, KeyCode::Char(_)) && self.modifiers.is_empty()
    }

    pub fn matches(&self, event: KeyEvent) -> bool {
        self.code == event.code && self.modifiers == event.modifiers
    }
}

/// One global keyboard shortcut declared by the dialog.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotkeySpec {
    pub key: String,
    pub action: String,
    #[serde(default)]
    pub id: Option<String>,
    /// Allow a plain-character hotkey to fire while a text control is focused.
    #[serde(default)]
    pub while_typing: bool,
}

impl HotkeySpec {
    pub fn resolve(&self) -> Result<(KeyCombo, ButtonAction), String> {
        let combo = KeyCombo::parse(&self.key)?;
        let action = self.action.trim();
        let target = self
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let resolved = match action {
            "quit" | "exit" | "cancel" => ButtonAction::Cancel,
            "return" | "save" | "submit" => ButtonAction::Submit,
            "reset" => match target {
                Some(id) => ButtonAction::ResetControl(id.to_owned()),
                None => ButtonAction::Reset,
            },
            "focus" | "scroll" | "move" | "navigate" | "choice-next" | "choice-previous" => {
                let id = target
                    .ok_or_else(|| format!("hotkey action {action:?} requires an id attribute"))?;
                match action {
                    "focus" => ButtonAction::Focus(id.to_owned()),
                    "scroll" => ButtonAction::Scroll(id.to_owned()),
                    "navigate" => ButtonAction::Navigate(id.to_owned()),
                    "choice-next" => ButtonAction::ChoiceNext(id.to_owned()),
                    "choice-previous" => ButtonAction::ChoicePrevious(id.to_owned()),
                    _ => ButtonAction::Move(id.to_owned()),
                }
            }
            _ => parse_button_action(action).map_err(|error| {
                if target.is_some() {
                    format!("hotkey action {action:?} does not accept an id")
                } else {
                    error
                }
            })?,
        };
        Ok((combo, resolved))
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ButtonKind {
    #[default]
    Normal,
    Primary,
    Danger,
}

/// Which mouse button opens a button's dropdown menu.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DropdownTrigger {
    Left,
    #[default]
    Right,
    Both,
}

impl DropdownTrigger {
    pub fn opens_on(self, button: crossterm::event::MouseButton) -> bool {
        use crossterm::event::MouseButton;
        match self {
            Self::Left => button == MouseButton::Left,
            Self::Right => button == MouseButton::Right,
            Self::Both => matches!(button, MouseButton::Left | MouseButton::Right),
        }
    }

    pub fn keyboard_enter_opens(self) -> bool {
        matches!(self, Self::Left | Self::Both)
    }
}

/// One selectable item in a button's dropdown menu.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub action: MenuItemAction,
    #[serde(default)]
    pub kind: ButtonKind,
}

impl MenuItem {
    pub fn value(&self) -> &str {
        self.value.as_deref().unwrap_or(&self.label)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MenuItemAction {
    #[default]
    Submit,
    Cancel,
}

/// Layout used by a shape graph.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShapeLayout {
    /// Proportional rectangles laid out left to right, filling `height` rows.
    #[default]
    Flow,
    /// Rectangles placed with explicit normalized `x`, `y`, `width`, `height`.
    Absolute,
}

/// One colored rectangle in a shape graph.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeItem {
    pub label: String,
    /// Relative weight (or normalized width in absolute layout).
    #[serde(default = "default_shape_size")]
    pub size: f64,
    /// Normalized position/size for absolute layout (0.0..=1.0).
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub color: Option<ColorValue>,
    #[serde(default)]
    pub text_color: Option<ColorValue>,
    /// Value reported as `__graph:<id>:<value>` when clicked.
    #[serde(default)]
    pub value: Option<String>,
}

fn default_shape_size() -> f64 {
    1.0
}

/// Direction of a bar graph.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GraphDirection {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarDatum {
    pub label: String,
    #[serde(default)]
    pub value: f64,
    #[serde(default)]
    pub color: Option<ColorValue>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineSeries {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: Option<ColorValue>,
    #[serde(default)]
    pub points: Vec<f64>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    None,
    Fuzzy,
    Contains,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RadioActivation {
    #[default]
    Enter,
    Change,
    Immediate,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OptionNavigation {
    Focus,
    Options,
    #[default]
    OptionsThenFocus,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Symbols {
    pub checkbox_checked: String,
    pub checkbox_unchecked: String,
    pub radio_selected: String,
    pub radio_unselected: String,
    pub radio_cursor: String,
    pub select_selected: String,
    pub select_unselected: String,
    pub slider_left: String,
    pub slider_right: String,
    pub slider_filled: String,
    pub slider_empty: String,
    pub button_left: String,
    pub button_right: String,
    pub scroll_up: String,
    pub scroll_down: String,
    pub text_cursor: String,
    pub separator: String,
}

impl Default for Symbols {
    fn default() -> Self {
        Self {
            checkbox_checked: "[x]".into(),
            checkbox_unchecked: "[ ]".into(),
            radio_selected: "(*)".into(),
            radio_unselected: "( )".into(),
            radio_cursor: ">".into(),
            select_selected: "(*)".into(),
            select_unselected: "( )".into(),
            slider_left: "[".into(),
            slider_right: "]".into(),
            slider_filled: "█".into(),
            slider_empty: "░".into(),
            button_left: "[ ".into(),
            button_right: " ]".into(),
            scroll_up: "↑".into(),
            scroll_down: "↓".into(),
            text_cursor: "▏".into(),
            separator: "─".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonSpec {
    #[serde(default)]
    pub id: Option<String>,
    pub label: String,
    #[serde(default)]
    pub action: ButtonAction,
    #[serde(default)]
    pub kind: ButtonKind,
    /// Optional dropdown items. When set, `dropdown_on` chooses which mouse
    /// button opens the menu while the other mouse button runs `action`.
    #[serde(default)]
    pub menu: Vec<MenuItem>,
    #[serde(default)]
    pub dropdown_on: DropdownTrigger,
    #[serde(default)]
    pub label_style: StyleSpec,
}

impl ButtonSpec {
    pub fn name(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.label)
    }
}

fn default_buttons() -> Vec<ButtonSpec> {
    vec![
        ButtonSpec {
            id: Some("ok".to_owned()),
            label: "OK".to_owned(),
            action: ButtonAction::Submit,
            kind: ButtonKind::Primary,
            menu: Vec::new(),
            dropdown_on: DropdownTrigger::default(),
            label_style: StyleSpec::default(),
        },
        ButtonSpec {
            id: Some("cancel".to_owned()),
            label: "Cancel".to_owned(),
            action: ButtonAction::Cancel,
            kind: ButtonKind::Normal,
            menu: Vec::new(),
            dropdown_on: DropdownTrigger::default(),
            label_style: StyleSpec::default(),
        },
    ]
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ChoiceOptionDef {
    Plain(String),
    Detailed {
        label: String,
        #[serde(default)]
        value: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceOption {
    pub label: String,
    pub value: String,
}

/// One row in a `table` element: aligned `cells` plus an optional result value.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableRow {
    pub cells: Vec<String>,
    #[serde(default)]
    pub value: Option<String>,
}

impl ChoiceOptionDef {
    pub fn into_option(self) -> ChoiceOption {
        match self {
            Self::Plain(label) => ChoiceOption {
                value: label.clone(),
                label,
            },
            Self::Detailed { label, value } => ChoiceOption {
                value: value.unwrap_or_else(|| label.clone()),
                label,
            },
        }
    }
}

/// One element in a dialog tree.
///
/// The JSON discriminator is `type`; for example:
///
/// ```json
/// {"type": "checkbox", "id": "remember", "label": "Remember me"}
/// ```
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Element {
    Label {
        text: String,
        #[serde(default)]
        style: StyleSpec,
        #[serde(default)]
        align: Align,
    },
    Separator {
        #[serde(default)]
        style: StyleSpec,
    },
    Spacer {
        #[serde(default = "default_spacer")]
        height: u16,
        #[serde(default)]
        width: Option<Dimension>,
        #[serde(default)]
        flex: u16,
    },
    Image {
        /// Image file to display. Relative paths are resolved against the
        /// directory that contains the dialog file.
        path: String,
        /// Height in terminal rows.
        #[serde(default = "default_image_height")]
        height: u16,
        /// Maximum width in terminal cells. The image is aligned inside this
        /// width; without it the element uses the full available width.
        #[serde(default)]
        width: Option<Dimension>,
        #[serde(default)]
        fit: ImageFit,
        #[serde(default = "default_image_align")]
        align: Align,
        #[serde(default)]
        valign: VerticalAlign,
        /// Text shown when the image cannot be loaded.
        #[serde(default)]
        alt: Option<String>,
        #[serde(default)]
        style: StyleSpec,
    },
    /// A boundless layout region drawn directly on the terminal canvas.
    /// Top-level layouts replace the centered dialog card and can be positioned
    /// independently; inline `<buttons>` are hoisted into `Dialog.buttons`.
    Layout {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        direction: Direction,
        #[serde(default)]
        border: BorderStyle,
        /// Which border sides to draw; overrides the side shortcuts in `border`.
        #[serde(default)]
        borders: Option<TableBorders>,
        /// Border glyph style, independent of `border` side shortcuts.
        #[serde(default)]
        border_style: Option<BorderStyle>,
        /// Border foreground color; defaults to `style.fg` or the theme border color.
        #[serde(default, alias = "border_fg")]
        border_color: Option<ColorValue>,
        #[serde(default)]
        x: Option<Dimension>,
        #[serde(default)]
        y: Option<Dimension>,
        #[serde(default)]
        width: Option<Dimension>,
        #[serde(default)]
        height: Option<Dimension>,
        #[serde(default)]
        align: Align,
        #[serde(default)]
        justify: Justify,
        #[serde(default)]
        cross_align: CrossAlign,
        #[serde(default)]
        padding: u16,
        #[serde(default)]
        gap: u16,
        /// Clip or locally scroll overflowing layout content (`scroll` needs an id).
        #[serde(default)]
        overflow: Overflow,
        /// Arrange inline layout buttons in a `row` (default) or `column`.
        #[serde(default = "default_buttons_direction")]
        buttons_direction: Direction,
        /// Panel fill color; overrides `style.bg` when set.
        #[serde(default)]
        background: Option<ColorValue>,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
        #[serde(default)]
        buttons: Vec<ButtonSpec>,
        #[serde(skip)]
        button_indices: Vec<usize>,
        #[serde(default)]
        children: Vec<Element>,
    },
    /// A row or block pinned to the top or bottom edge of the canvas.
    Footer {
        #[serde(default)]
        position: FooterPosition,
        #[serde(default)]
        alignment: Align,
        #[serde(default)]
        separator: bool,
        #[serde(default)]
        style: StyleSpec,
        #[serde(default)]
        buttons: Vec<ButtonSpec>,
        #[serde(skip)]
        button_indices: Vec<usize>,
        #[serde(default)]
        children: Vec<Element>,
    },
    Box {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        search: SearchMode,
        /// Optional style for the searchable box's inline search input.
        #[serde(default)]
        search_style: StyleSpec,
        #[serde(default)]
        direction: Direction,
        /// Legacy combined border shortcut and glyph style; `borders` and
        /// `border_style` override the sides and glyphs independently.
        #[serde(default)]
        border: BorderStyle,
        /// Which border sides to draw; overrides the side shortcuts in `border`.
        #[serde(default)]
        borders: Option<TableBorders>,
        /// Border glyph style, independent of `border` side shortcuts.
        #[serde(default)]
        border_style: Option<BorderStyle>,
        /// Border foreground color; defaults to `style.fg` or the theme border color.
        #[serde(default, alias = "border_fg")]
        border_color: Option<ColorValue>,
        /// Fixed width when this box is a direct child of a row. Flexible
        /// siblings share the remaining space.
        #[serde(default)]
        width: Option<Dimension>,
        /// Relative share of spare row width or column height.
        #[serde(default)]
        flex: u16,
        #[serde(default = "default_padding")]
        padding: u16,
        #[serde(default)]
        gap: u16,
        /// Panel fill color; overrides `style.bg` when set.
        #[serde(default)]
        background: Option<ColorValue>,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
        #[serde(default)]
        height: Option<u16>,
        #[serde(default)]
        overflow: Overflow,
        #[serde(default)]
        visibility: Visibility,
        #[serde(default)]
        children: Vec<Element>,
    },
    Row {
        #[serde(default)]
        gap: u16,
        #[serde(default)]
        justify: Justify,
        #[serde(default)]
        align: CrossAlign,
        #[serde(default)]
        wrap: bool,
        #[serde(default)]
        children: Vec<Element>,
    },
    Column {
        #[serde(default)]
        gap: u16,
        #[serde(default)]
        justify: Justify,
        #[serde(default)]
        align: CrossAlign,
        #[serde(default)]
        children: Vec<Element>,
    },
    Grid {
        #[serde(default = "default_columns")]
        columns: u16,
        #[serde(default)]
        column_gap: u16,
        #[serde(default)]
        row_gap: u16,
        #[serde(default)]
        row_height: Option<u16>,
        #[serde(default)]
        children: Vec<Element>,
    },
    /// Colored rectangle diagram (proportional flow or normalized absolute).
    ShapeGraph {
        #[serde(default)]
        id: Option<String>,
        #[serde(default = "default_graph_height")]
        height: u16,
        #[serde(default)]
        layout: ShapeLayout,
        /// List full labels under the diagram in two columns.
        #[serde(default)]
        legend: bool,
        #[serde(default)]
        style: StyleSpec,
        items: Vec<ShapeItem>,
    },
    /// Vertical or horizontal bar chart.
    BarGraph {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default = "default_graph_height")]
        height: u16,
        #[serde(default)]
        direction: GraphDirection,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        style: StyleSpec,
        bars: Vec<BarDatum>,
    },
    /// Braille line chart supporting multiple overlaid series.
    LineGraph {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default = "default_graph_height")]
        height: u16,
        #[serde(default)]
        y_min: Option<f64>,
        #[serde(default)]
        y_max: Option<f64>,
        #[serde(default = "default_true")]
        axes: bool,
        #[serde(default)]
        style: StyleSpec,
        series: Vec<LineSeries>,
    },
    Checkbox {
        id: String,
        label: String,
        #[serde(default)]
        checked: bool,
        #[serde(default)]
        compact: bool,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
    },
    Radio {
        id: String,
        #[serde(default)]
        label: Option<String>,
        options: Vec<ChoiceOptionDef>,
        #[serde(default)]
        selected: usize,
        #[serde(default)]
        default: Option<usize>,
        #[serde(default)]
        navigation: OptionNavigation,
        #[serde(default)]
        activation: RadioActivation,
        #[serde(default)]
        exit_on_enter: bool,
        #[serde(default = "default_start_unselected")]
        start_unselected: bool,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
    },
    Text {
        id: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        value: String,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(default)]
        password: bool,
        #[serde(default)]
        max_length: Option<usize>,
        #[serde(default)]
        min_length: Option<usize>,
        #[serde(default)]
        pattern: Option<String>,
        #[serde(default)]
        kind: TextKind,
        #[serde(default = "default_text_rows")]
        rows: u16,
        /// Filter another control/list by id as this input changes.
        #[serde(default)]
        filter: Option<String>,
        #[serde(default = "default_filter_mode")]
        filter_mode: SearchMode,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
    },
    Select {
        id: String,
        #[serde(default)]
        label: Option<String>,
        options: Vec<ChoiceOptionDef>,
        #[serde(default)]
        selected: usize,
        #[serde(default)]
        default: Option<usize>,
        #[serde(default)]
        navigation: OptionNavigation,
        /// Optional inline filter for long option lists (`contains` or `fuzzy`).
        #[serde(default)]
        search: SearchMode,
        /// Show options as a dropdown popup (opened on focus/click) instead of inline list.
        #[serde(default)]
        dropdown: bool,
        /// Maximum visible option rows.
        #[serde(default)]
        max_items: Option<u16>,
        /// Optional style for the select's inline search input.
        #[serde(default)]
        search_style: StyleSpec,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
    },
    /// Aligned, selectable table with a header row.
    Table {
        id: String,
        #[serde(default = "default_true")]
        interactive: bool,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        headers: Vec<String>,
        #[serde(default)]
        rows: Vec<TableRow>,
        #[serde(default)]
        selected: usize,
        #[serde(default)]
        default: Option<usize>,
        /// Maximum number of visible data rows.
        #[serde(default)]
        height: Option<u16>,
        /// Per-column alignment (`left`, `right`, `center`); defaults to left.
        #[serde(default)]
        align: Vec<Align>,
        #[serde(default)]
        navigation: OptionNavigation,
        /// Border glyph style (solid, curved, or dashed).
        #[serde(default)]
        border: BorderStyle,
        /// Which sides to draw; independent of the glyph style.
        #[serde(default)]
        borders: TableBorders,
        /// Spacing outside the table, as a number or per-side object.
        #[serde(default)]
        margin: Spacing,
        /// Spacing inside the table border, as a number or per-side object.
        #[serde(default)]
        padding: Spacing,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
    },
    /// Lightweight wrapped code text with optional local scrolling and copy.
    Code {
        #[serde(default)]
        id: Option<String>,
        text: String,
        #[serde(default)]
        width: Option<Dimension>,
        #[serde(default)]
        height: Option<u16>,
        #[serde(default)]
        copy: bool,
        #[serde(default)]
        style: StyleSpec,
    },
    Slider {
        id: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        min: i64,
        #[serde(default = "default_slider_max")]
        max: i64,
        #[serde(default = "default_slider_step")]
        step: u32,
        #[serde(default)]
        value: Option<i64>,
        #[serde(default)]
        default: Option<i64>,
        #[serde(default)]
        style: StyleSpec,
        #[serde(flatten)]
        meta: ControlMeta,
    },
    Number {
        id: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        value: i64,
        #[serde(default)]
        default: Option<i64>,
        #[serde(default)]
        min: Option<i64>,
        #[serde(default)]
        max: Option<i64>,
        #[serde(default = "default_slider_step")]
        step: u32,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        tooltip: Option<String>,
        #[serde(default)]
        help: Option<String>,
        #[serde(default)]
        readonly: bool,
        #[serde(default)]
        disabled: bool,
        #[serde(default)]
        required: bool,
        #[serde(default)]
        visible_when: Option<String>,
        #[serde(default)]
        enabled_when: Option<String>,
        #[serde(default)]
        required_when: Option<String>,
        #[serde(default)]
        pattern: Option<String>,
        #[serde(default)]
        style: StyleSpec,
    },
    Progress {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        value: f64,
        #[serde(default = "default_progress_max")]
        max: f64,
        #[serde(default)]
        style: StyleSpec,
    },
}

fn default_start_unselected() -> bool {
    true
}

fn default_spacer() -> u16 {
    1
}
fn default_image_height() -> u16 {
    12
}
fn default_image_align() -> Align {
    Align::Center
}
fn default_padding() -> u16 {
    1
}
fn default_columns() -> u16 {
    2
}
fn default_slider_max() -> i64 {
    100
}
fn default_filter_mode() -> SearchMode {
    SearchMode::Contains
}

fn default_text_rows() -> u16 {
    4
}
fn default_progress_max() -> f64 {
    100.0
}
fn default_slider_step() -> u32 {
    1
}
fn default_graph_height() -> u16 {
    3
}
fn default_true() -> bool {
    true
}

fn default_buttons_direction() -> Direction {
    Direction::Row
}

impl Element {
    pub fn children(&self) -> Option<&[Element]> {
        match self {
            Self::Layout { children, .. }
            | Self::Footer { children, .. }
            | Self::Box { children, .. }
            | Self::Row { children, .. }
            | Self::Column { children, .. }
            | Self::Grid { children, .. } => Some(children),
            _ => None,
        }
    }

    pub fn children_mut(&mut self) -> Option<&mut Vec<Element>> {
        match self {
            Self::Layout { children, .. }
            | Self::Footer { children, .. }
            | Self::Box { children, .. }
            | Self::Row { children, .. }
            | Self::Column { children, .. }
            | Self::Grid { children, .. } => Some(children),
            _ => None,
        }
    }

    pub fn control_id(&self) -> Option<&str> {
        match self {
            Self::Checkbox { id, .. }
            | Self::Radio { id, .. }
            | Self::Text { id, .. }
            | Self::Select { id, .. }
            | Self::Number { id, .. }
            | Self::Slider { id, .. } => Some(id),
            Self::Table {
                id, interactive, ..
            } => interactive.then_some(id),
            _ => None,
        }
    }

    /// Any id that an action or anchor can target: interactive controls,
    /// containers, graphs, code blocks, progress indicators, and tables.
    pub fn target_id(&self) -> Option<&str> {
        match self {
            Self::Layout { id, .. }
            | Self::Box { id, .. }
            | Self::ShapeGraph { id, .. }
            | Self::BarGraph { id, .. }
            | Self::LineGraph { id, .. }
            | Self::Code { id, .. }
            | Self::Progress { id, .. } => id.as_deref(),
            Self::Table { id, .. } => Some(id),
            _ => self.control_id(),
        }
    }

    /// Rows of a `table` expressed as selectable choices (for shared
    /// keyboard/mouse navigation and result reporting).
    pub fn table_options(&self) -> Option<Vec<ChoiceOption>> {
        match self {
            Self::Table { rows, .. } => Some(
                rows.iter()
                    .map(|row| ChoiceOption {
                        label: row.cells.join(" "),
                        value: row.value.clone().unwrap_or_else(|| row.cells.join(" | ")),
                    })
                    .collect(),
            ),
            _ => None,
        }
    }
}

/// Top-level dialog document.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dialog {
    #[serde(rename = "$schema", default)]
    pub schema: Option<String>,
    /// Directory used to resolve relative image paths. This is set by the
    /// loader, not by the JSON document.
    #[serde(skip)]
    pub base_dir: Option<PathBuf>,
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub symbols: Symbols,
    #[serde(default)]
    pub hotkeys: Vec<HotkeySpec>,
    /// Border of the centered dialog card (`none` removes the bounding box).
    #[serde(default)]
    pub border: BorderStyle,
    #[serde(default)]
    pub initial_focus: Option<String>,
    /// Character shortcut that focuses the active searchable box.
    #[serde(default)]
    pub search_shortcut: Option<String>,
    #[serde(default)]
    pub width: Dimension,
    #[serde(default = "default_min_width")]
    pub min_width: u16,
    #[serde(default = "default_max_width")]
    pub max_width: u16,
    #[serde(default = "default_padding")]
    pub padding: u16,
    /// Fill the entire terminal instead of drawing a centered bordered card.
    #[serde(default)]
    pub fullscreen: bool,
    /// Draw vertical scrollbars on overflowing dialog and local scroll views.
    #[serde(default)]
    pub scrollbar: bool,
    /// Multiplier for wheel/keyboard scroll distance and swipe acceleration.
    #[serde(default = "default_scroll_speed")]
    pub scroll_speed: f64,
    /// Allow Enter to submit the dialog or activate its focused button.
    #[serde(default = "default_enter_submits")]
    pub enter_submits: bool,
    /// Vertical gap between top-level children.
    #[serde(default)]
    pub gap: u16,
    /// Horizontal alignment of footer buttons.
    #[serde(default = "default_buttons_align")]
    pub buttons_align: Align,
    #[serde(default)]
    pub children: Vec<Element>,
    #[serde(default = "default_buttons")]
    pub buttons: Vec<ButtonSpec>,
}

fn default_title() -> String {
    "ratl".to_owned()
}
fn default_min_width() -> u16 {
    40
}
fn default_max_width() -> u16 {
    100
}
fn default_enter_submits() -> bool {
    true
}
fn default_scroll_speed() -> f64 {
    0.7
}
fn default_buttons_align() -> Align {
    Align::Right
}

impl Dialog {
    /// Collect `<buttons>` declared inside `<layout>` elements into the single
    /// dialog button list so focus, keyboard activation, and clicks work the
    /// same way as footer buttons.
    pub fn hoist_layout_buttons(&mut self) {
        fn has_inline_buttons(elements: &[Element]) -> bool {
            elements.iter().any(|element| match element {
                Element::Layout { buttons, .. } | Element::Footer { buttons, .. } => {
                    !buttons.is_empty()
                }
                _ => false,
            })
        }

        fn walk(elements: &mut [Element], buttons: &mut Vec<ButtonSpec>) {
            for element in elements {
                match element {
                    Element::Layout {
                        buttons: inline,
                        button_indices,
                        ..
                    }
                    | Element::Footer {
                        buttons: inline,
                        button_indices,
                        ..
                    } if !inline.is_empty() => {
                        button_indices.clear();
                        for button in inline.drain(..) {
                            button_indices.push(buttons.len());
                            buttons.push(button);
                        }
                    }
                    _ => {}
                }
                if let Some(children) = element.children_mut() {
                    walk(children, buttons);
                }
            }
        }
        if has_inline_buttons(&self.children)
            && self.buttons.len() == 2
            && self.buttons[0].id.as_deref() == Some("ok")
            && self.buttons[0].label == "OK"
            && matches!(self.buttons[0].action, ButtonAction::Submit)
            && matches!(self.buttons[0].kind, ButtonKind::Primary)
            && self.buttons[0].menu.is_empty()
            && self.buttons[1].id.as_deref() == Some("cancel")
            && self.buttons[1].label == "Cancel"
            && matches!(self.buttons[1].action, ButtonAction::Cancel)
            && matches!(self.buttons[1].kind, ButtonKind::Normal)
            && self.buttons[1].menu.is_empty()
        {
            self.buttons.clear();
        }
        walk(&mut self.children, &mut self.buttons);
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.min_width == 0 {
            return Err("min_width must be greater than zero".to_owned());
        }
        if self.max_width < self.min_width {
            return Err("max_width must be greater than or equal to min_width".to_owned());
        }
        if self.padding > 20 {
            return Err("padding must not be greater than 20".to_owned());
        }
        if self
            .search_shortcut
            .as_ref()
            .is_some_and(|shortcut| shortcut.chars().count() != 1)
        {
            return Err("search_shortcut must be exactly one character".to_owned());
        }
        if !self.scroll_speed.is_finite() || self.scroll_speed <= 0.0 {
            return Err("scroll_speed must be a positive finite number".to_owned());
        }
        if self.children.is_empty() {
            return Err("dialog children must not be empty".to_owned());
        }

        let mut ids = HashSet::new();
        validate_elements(&self.children, &mut ids)?;

        let mut control_ids = HashSet::new();
        let mut box_ids = HashSet::new();
        let mut target_ids = HashSet::new();
        collect_ids_and_boxes(&self.children, &mut control_ids, &mut box_ids);
        collect_target_ids(&self.children, &mut target_ids);
        validate_filter_targets(&self.children, &control_ids, &box_ids)?;

        let mut button_ids = HashSet::new();
        let mut button_labels = HashSet::new();
        for button in &self.buttons {
            if button.label.trim().is_empty() {
                return Err("button labels must not be empty".to_owned());
            }
            button_ids.insert(button.name().to_owned());
            if let Some(id) = &button.id {
                if id.trim().is_empty() {
                    return Err("button ids must not be empty".to_owned());
                }
                if !button_labels.insert(id.clone()) {
                    return Err(format!("duplicate button id {id:?}"));
                }
            }
            for item in &button.menu {
                if item.label.trim().is_empty() {
                    return Err("dropdown menu item labels must not be empty".to_owned());
                }
            }
            validate_action_target(
                &button.action,
                "button",
                &control_ids,
                &box_ids,
                &target_ids,
                &button_ids,
                &self.children,
            )?;
        }

        let mut keys = HashSet::new();
        for hotkey in &self.hotkeys {
            let (combo, action) = hotkey.resolve()?;
            if !keys.insert(combo) {
                return Err(format!("duplicate hotkey {:?}", hotkey.key));
            }
            validate_action_target(
                &action,
                "hotkey",
                &control_ids,
                &box_ids,
                &target_ids,
                &button_ids,
                &self.children,
            )?;
        }
        Ok(())
    }
}

fn validate_action_target(
    action: &ButtonAction,
    owner: &str,
    control_ids: &HashSet<String>,
    box_ids: &HashSet<String>,
    target_ids: &HashSet<String>,
    button_ids: &HashSet<String>,
    children: &[Element],
) -> Result<(), String> {
    match action {
        ButtonAction::ResetControl(id) => {
            if !control_ids.contains(id) {
                return Err(format!("{owner} reset target {id:?} does not exist"));
            }
        }
        ButtonAction::ResetBox(id) => {
            if !box_ids.contains(id) {
                return Err(format!("{owner} reset_box target {id:?} does not exist"));
            }
        }
        ButtonAction::Focus(id) | ButtonAction::Move(id) => {
            if !control_ids.contains(id) && !button_ids.contains(id) {
                return Err(format!("{owner} focus target {id:?} does not exist"));
            }
        }
        ButtonAction::Scroll(id) => {
            if !target_ids.contains(id) && !button_ids.contains(id) {
                return Err(format!("{owner} scroll target {id:?} does not exist"));
            }
        }
        ButtonAction::Navigate(id) => {
            if !target_ids.contains(id) && !button_ids.contains(id) {
                return Err(format!("{owner} navigate target {id:?} does not exist"));
            }
        }
        ButtonAction::SubmitSection(id) => {
            if !box_ids.contains(id) {
                return Err(format!("{owner} submit target {id:?} does not exist"));
            }
        }
        ButtonAction::Toggle(id) => {
            if !is_boolean_control(children, id) {
                return Err(format!(
                    "{owner} toggle target {id:?} is not a checkbox or switch"
                ));
            }
        }
        ButtonAction::ChoiceNext(id) | ButtonAction::ChoicePrevious(id)
            if !is_choice_control(children, id) =>
        {
            return Err(format!(
                "{owner} choice target {id:?} is not a radio or select"
            ));
        }
        _ => {}
    }
    Ok(())
}

fn validate_filter_targets(
    elements: &[Element],
    control_ids: &HashSet<String>,
    box_ids: &HashSet<String>,
) -> Result<(), String> {
    for element in elements {
        match element {
            Element::Text {
                id,
                filter: Some(target),
                filter_mode,
                ..
            } => {
                if !control_ids.contains(target) && !box_ids.contains(target) {
                    return Err(format!(
                        "text control {id:?} filter target {target:?} does not exist"
                    ));
                }
                if *filter_mode == SearchMode::None {
                    return Err(format!("text control {id:?} filter_mode cannot be none"));
                }
            }
            Element::Select {
                max_items: Some(0), ..
            } => return Err("select max_items must be greater than zero".to_owned()),
            _ => {}
        }
        if let Some(children) = element.children() {
            validate_filter_targets(children, control_ids, box_ids)?;
        }
    }
    Ok(())
}

fn is_boolean_control(elements: &[Element], id: &str) -> bool {
    elements.iter().any(|element| match element {
        Element::Checkbox { id: control_id, .. } => control_id == id,
        _ => element
            .children()
            .is_some_and(|children| is_boolean_control(children, id)),
    })
}

fn is_choice_control(elements: &[Element], id: &str) -> bool {
    elements.iter().any(|element| match element {
        Element::Radio { id: control_id, .. } | Element::Select { id: control_id, .. } => {
            control_id == id
        }
        _ => element
            .children()
            .is_some_and(|children| is_choice_control(children, id)),
    })
}

fn collect_ids_and_boxes(
    elements: &[Element],
    control_ids: &mut HashSet<String>,
    box_ids: &mut HashSet<String>,
) {
    for element in elements {
        if let Some(id) = element.control_id() {
            control_ids.insert(id.to_owned());
        }
        match element {
            Element::Layout { id: Some(id), .. } => {
                box_ids.insert(id.clone());
            }
            Element::Box {
                id: Some(id),
                search,
                ..
            } => {
                box_ids.insert(id.clone());
                if *search != SearchMode::None {
                    control_ids.insert(format!("__ratl_search_{id}"));
                }
            }
            Element::ShapeGraph { id: Some(id), .. }
            | Element::BarGraph { id: Some(id), .. }
            | Element::LineGraph { id: Some(id), .. } => {
                control_ids.insert(id.clone());
            }
            _ => {}
        }
        if let Some(children) = element.children() {
            collect_ids_and_boxes(children, control_ids, box_ids);
        }
    }
}

fn collect_target_ids(elements: &[Element], target_ids: &mut HashSet<String>) {
    for element in elements {
        if let Some(id) = element.target_id() {
            target_ids.insert(id.to_owned());
        }
        if let Some(children) = element.children() {
            collect_target_ids(children, target_ids);
        }
    }
}

fn validate_elements(elements: &[Element], ids: &mut HashSet<String>) -> Result<(), String> {
    for element in elements {
        if let Some(id) = element.control_id() {
            if id.trim().is_empty() {
                return Err("control ids must not be empty".to_owned());
            }
            if !ids.insert(id.to_owned()) {
                return Err(format!("duplicate control id {id:?}"));
            }
        }
        let graph_id = match element {
            Element::ShapeGraph { id, .. }
            | Element::BarGraph { id, .. }
            | Element::LineGraph { id, .. } => id.as_deref(),
            _ => None,
        };
        if let Some(id) = graph_id {
            if id.trim().is_empty() {
                return Err("graph ids must not be empty".to_owned());
            }
            if !ids.insert(id.to_owned()) {
                return Err(format!("duplicate control id {id:?}"));
            }
        }

        match element {
            Element::Layout {
                id,
                width,
                height,
                padding,
                overflow,
                ..
            } => {
                if *padding > 20 {
                    return Err("layout padding must not be greater than 20".to_owned());
                }
                for (name, value) in [("width", width), ("height", height)] {
                    if matches!(value, Some(Dimension::Cells(0))) {
                        return Err(format!("layout {name} must be greater than zero"));
                    }
                }
                if *overflow == Overflow::Scroll
                    && id.as_deref().is_none_or(|id| id.trim().is_empty())
                {
                    return Err("scrollable layouts need an id".to_owned());
                }
            }
            Element::Box {
                id,
                search,
                height,
                width,
                overflow,
                ..
            } => {
                if *height == Some(0) {
                    return Err("box height must be greater than zero".to_owned());
                }
                if matches!(width, Some(Dimension::Cells(0))) {
                    return Err("box width must be greater than zero".to_owned());
                }
                if *overflow == Overflow::Scroll
                    && id.as_deref().is_none_or(|id| id.trim().is_empty())
                {
                    return Err("scrollable boxes need an id".to_owned());
                }
                if *search == SearchMode::None {
                    // Search-specific IDs are only introduced for searchable boxes.
                } else {
                    let id = id
                        .as_deref()
                        .filter(|id| !id.trim().is_empty())
                        .ok_or_else(|| "searchable boxes must have a non-empty id".to_owned())?;
                    let search_id = format!("__ratl_search_{id}");
                    if !ids.insert(search_id.clone()) {
                        return Err(format!("duplicate search control id {search_id:?}"));
                    }
                }
            }
            Element::Radio {
                id,
                options,
                selected,
                default,
                ..
            }
            | Element::Select {
                id,
                options,
                selected,
                default,
                ..
            } => {
                if options.is_empty() {
                    return Err(format!("control {id:?} must have at least one option"));
                }
                if *selected >= options.len() {
                    return Err(format!(
                        "control {id:?} has selected index {selected}, but only {} option(s) exist",
                        options.len()
                    ));
                }
                if default.is_some_and(|index| index >= options.len()) {
                    return Err(format!(
                        "control {id:?} has a default index outside its option list"
                    ));
                }
            }
            Element::Table {
                id,
                headers,
                rows,
                selected,
                default,
                height,
                align,
                ..
            } => {
                if headers.is_empty() {
                    return Err(format!("table {id:?} must have at least one header"));
                }
                if align.len() > headers.len() {
                    return Err(format!(
                        "table {id:?} has {} alignment entries but only {} column(s)",
                        align.len(),
                        headers.len()
                    ));
                }
                if *height == Some(0) {
                    return Err(format!("table {id:?} height must be greater than zero"));
                }
                for (index, row) in rows.iter().enumerate() {
                    if row.cells.len() != headers.len() {
                        return Err(format!(
                            "table {id:?} row {index} has {} cell(s), expected {}",
                            row.cells.len(),
                            headers.len()
                        ));
                    }
                }
                if !rows.is_empty() && *selected >= rows.len() {
                    return Err(format!(
                        "table {id:?} has selected index {selected}, but only {} row(s) exist",
                        rows.len()
                    ));
                }
                if default.is_some_and(|index| !rows.is_empty() && index >= rows.len()) {
                    return Err(format!(
                        "table {id:?} default index is outside its row list"
                    ));
                }
            }
            Element::Text {
                id,
                value,
                max_length,
                min_length,
                pattern,
                meta,
                ..
            } => {
                if *max_length == Some(0) {
                    return Err(format!("text control {id:?} has max_length 0"));
                }
                if let Some(max_length) = max_length
                    && value.chars().count() > *max_length
                {
                    return Err(format!(
                        "text control {id:?} has a value longer than max_length {max_length}"
                    ));
                }
                if let Some(default) = meta.default.as_ref().and_then(Value::as_str)
                    && max_length.is_some_and(|max_length| default.chars().count() > max_length)
                {
                    return Err(format!(
                        "text control {id:?} default is longer than max_length"
                    ));
                }
                if let Some(min_length) = min_length
                    && *min_length == 0
                {
                    return Err(format!("text control {id:?} has min_length 0"));
                }
                if let Some(pattern) = pattern {
                    regex::Regex::new(pattern).map_err(|error| {
                        format!("text control {id:?} has an invalid pattern: {error}")
                    })?;
                }
            }
            Element::Number {
                id,
                value,
                min,
                max,
                step,
                pattern,
                default,
                ..
            } => {
                if *step == 0 {
                    return Err(format!("number control {id:?} has step 0"));
                }
                if min.zip(*max).is_some_and(|(min, max)| min > max) {
                    return Err(format!("number control {id:?} has min greater than max"));
                }
                if min.is_some_and(|min| *value < min) || max.is_some_and(|max| *value > max) {
                    return Err(format!("number control {id:?} value is outside its bounds"));
                }
                if default.is_some_and(|value| {
                    min.is_some_and(|min| value < min) || max.is_some_and(|max| value > max)
                }) {
                    return Err(format!(
                        "number control {id:?} default is outside its bounds"
                    ));
                }
                if let Some(pattern) = pattern {
                    regex::Regex::new(pattern).map_err(|error| {
                        format!("number control {id:?} has an invalid pattern: {error}")
                    })?;
                }
            }
            Element::Slider {
                id,
                min,
                max,
                step,
                value,
                default,
                ..
            } => {
                if min > max {
                    return Err(format!("slider {id:?} has min greater than max"));
                }
                if *step == 0 {
                    return Err(format!("slider {id:?} has step 0"));
                }
                if let Some(value) = value
                    && (*value < *min || *value > *max)
                {
                    return Err(format!(
                        "slider {id:?} value {value} is outside {min}..={max}"
                    ));
                }
                if default.is_some_and(|value| value < *min || value > *max) {
                    return Err(format!("slider {id:?} default is outside {min}..={max}"));
                }
            }
            Element::Image {
                path,
                height,
                width,
                ..
            } => {
                if path.trim().is_empty() {
                    return Err("image path must not be empty".to_owned());
                }
                if *height == 0 {
                    return Err("image height must be greater than zero".to_owned());
                }
                if matches!(width, Some(Dimension::Cells(0))) {
                    return Err("image width must be greater than zero".to_owned());
                }
            }
            Element::Grid { columns: 0, .. } => {
                return Err("grid columns must be greater than zero".to_owned());
            }
            Element::ShapeGraph {
                id,
                height,
                layout,
                items,
                ..
            } => {
                if *height == 0 {
                    return Err("shape_graph height must be greater than zero".to_owned());
                }
                if items.is_empty() {
                    return Err("shape_graph items must not be empty".to_owned());
                }
                for item in items {
                    if !item.size.is_finite() || item.size <= 0.0 {
                        return Err(format!(
                            "shape_graph {} item {:?} has non-positive size",
                            id.as_deref().unwrap_or(""),
                            item.label
                        ));
                    }
                    if *layout == ShapeLayout::Absolute {
                        for (field, coord) in [
                            ("x", item.x),
                            ("y", item.y),
                            ("width", item.width),
                            ("height", item.height),
                        ] {
                            if let Some(value) = coord
                                && (!value.is_finite() || !(0.0..=1.0).contains(&value))
                            {
                                return Err(format!(
                                    "shape_graph item {:?} has {field} outside 0.0..=1.0",
                                    item.label
                                ));
                            }
                        }
                    }
                }
            }
            Element::BarGraph {
                id,
                height,
                max,
                bars,
                ..
            } => {
                if *height == 0 {
                    return Err("bar_graph height must be greater than zero".to_owned());
                }
                if bars.is_empty() {
                    return Err("bar_graph bars must not be empty".to_owned());
                }
                if max.is_some_and(|max| !max.is_finite() || max <= 0.0) {
                    return Err(format!("bar_graph {id:?} has non-positive max"));
                }
                for bar in bars {
                    if !bar.value.is_finite() || bar.value < 0.0 {
                        return Err(format!(
                            "bar_graph {id:?} bar {:?} has negative value",
                            bar.label
                        ));
                    }
                }
            }
            Element::LineGraph {
                id,
                height,
                y_min,
                y_max,
                series,
                ..
            } => {
                if *height == 0 {
                    return Err("line_graph height must be greater than zero".to_owned());
                }
                if series.is_empty() {
                    return Err("line_graph series must not be empty".to_owned());
                }
                if let (Some(min), Some(max)) = (y_min, y_max)
                    && min >= max
                {
                    return Err(format!("line_graph {id:?} has y_min >= y_max"));
                }
                for line in series {
                    if line.points.iter().any(|point| !point.is_finite()) {
                        return Err(format!("line_graph {id:?} has non-finite points"));
                    }
                }
            }
            _ => {}
        }

        if let Some(children) = element.children() {
            validate_elements(children, ids)?;
        }
    }
    Ok(())
}

/// Human-readable count used by `--validate`.
pub fn control_count(elements: &[Element]) -> usize {
    elements
        .iter()
        .map(|element| {
            usize::from(element.control_id().is_some())
                + element.children().map_or(0, control_count)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Dialog {
        crate::ratml::parse_dialog(include_str!("../ratl.ratml")).expect("demo parses")
    }

    #[test]
    fn demo_is_valid_and_has_controls() {
        let dialog = demo();
        dialog.validate().expect("demo validates");
        assert_eq!(control_count(&dialog.children), 9);
        assert_eq!(dialog.buttons.len(), 3);
    }

    #[test]
    fn invalid_filter_and_max_items_are_rejected() {
        let bad_target: Dialog =
            serde_json::from_str(r#"{"children":[{"type":"text","id":"q","filter":"missing"}]}"#)
                .unwrap();
        assert!(
            bad_target
                .validate()
                .is_err_and(|err| err.contains("filter target"))
        );

        let zero_items: Dialog = serde_json::from_str(
            r#"{"children":[{"type":"select","id":"s","max_items":0,"options":["one"]}]}"#,
        )
        .unwrap();
        assert!(
            zero_items
                .validate()
                .is_err_and(|err| err.contains("max_items"))
        );
    }

    #[test]
    fn navigate_action_parses_and_validates_targets() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl>
                <progress id="load" value="10" max="100"/>
                <code id="snippet">hello</code>
                <table id="rows" interactive="false" headers="a"><row><cell>x</cell></row></table>
                <box id="panel"><label>panel</label></box>
                <buttons>
                    <button id="go" label="go" action="navigate:rows"/>
                    <button id="go2" label="go2" action="navigate:load"/>
                    <button id="go3" label="go3" action="navigate:panel"/>
                </buttons>
            </ratl>"#,
        )
        .unwrap();
        dialog.validate().unwrap();
        let json: Dialog = serde_json::from_value(serde_json::json!({
            "children": [{"type": "label", "text": "x"}],
            "buttons": [
                {"label": "Go", "action": {"navigate": "panel"}},
                {"label": "Go2", "action": "navigate:snippet"}
            ]
        }))
        .unwrap();
        assert_eq!(
            json.buttons[0].action,
            ButtonAction::Navigate("panel".into())
        );
        assert_eq!(
            json.buttons[1].action,
            ButtonAction::Navigate("snippet".into())
        );

        let bad: Dialog = serde_json::from_value(serde_json::json!({
            "children": [{"type": "label", "text": "x"}],
            "buttons": [{"label": "Bad", "action": "navigate:missing"}]
        }))
        .unwrap();
        assert!(bad.validate().unwrap_err().contains("navigate target"));
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"same"},
                    {"type":"checkbox","id":"same","label":"Duplicate"}
                ]
            }"#,
        )
        .unwrap();
        let error = dialog.validate().unwrap_err();
        assert!(error.contains("duplicate control id"));
    }

    #[test]
    fn color_forms_parse() {
        let name: ColorValue = serde_json::from_str("\"dark_gray\"").unwrap();
        assert_eq!(name.0, Color::DarkGray);

        let hex: ColorValue = serde_json::from_str("\"#89b4fa\"").unwrap();
        assert_eq!(hex.0, Color::Rgb(0x89, 0xb4, 0xfa));

        let indexed: ColorValue = serde_json::from_str("12").unwrap();
        assert_eq!(indexed.0, Color::Indexed(12));

        let rgb: ColorValue = serde_json::from_str("[137, 180, 250]").unwrap();
        assert_eq!(rgb.0, Color::Rgb(137, 180, 250));
    }

    #[test]
    fn percentage_dimensions_resolve() {
        let dimension: Dimension = serde_json::from_str("\"75%\"").unwrap();
        assert_eq!(dimension.resolve(80), 60);
        let cells: Dimension = serde_json::from_str("42").unwrap();
        assert_eq!(cells.resolve(80), 42);
    }

    #[test]
    fn invalid_slider_range_is_rejected() {
        let dialog: Dialog =
            serde_json::from_str(r#"{"children":[{"type":"slider","id":"s","min":10,"max":0}]}"#)
                .unwrap();
        assert!(
            dialog
                .validate()
                .unwrap_err()
                .contains("min greater than max")
        );
    }

    #[test]
    fn search_shortcut_must_be_one_character() {
        let dialog: Dialog = serde_json::from_str(
            r#"{"search_shortcut":"search","children":[{"type":"label","text":"test"}]}"#,
        )
        .unwrap();
        assert!(
            dialog
                .validate()
                .unwrap_err()
                .contains("search_shortcut must be exactly one character")
        );
    }

    #[test]
    fn image_defaults_parse_and_validate() {
        let dialog: Dialog =
            serde_json::from_str(r#"{"children":[{"type":"image","path":"preview.png"}]}"#)
                .unwrap();
        let Element::Image {
            height,
            width,
            fit,
            align,
            valign,
            ..
        } = &dialog.children[0]
        else {
            panic!("expected an image element");
        };
        assert_eq!(*height, 12);
        assert_eq!(*width, None);
        assert_eq!(*fit, ImageFit::Contain);
        assert_eq!(*align, Align::Center);
        assert_eq!(*valign, VerticalAlign::Center);
        dialog.validate().unwrap();
    }

    #[test]
    fn empty_image_path_is_rejected() {
        let dialog: Dialog =
            serde_json::from_str(r#"{"children":[{"type":"image","path":""}]}"#).unwrap();
        assert!(dialog.validate().unwrap_err().contains("path"));
    }

    #[test]
    fn graph_elements_parse_and_validate() {
        let dialog: Dialog = serde_yaml::from_str(
            r##"
            children:
              - type: shape_graph
                id: map
                height: 2
                legend: true
                items:
                  - label: "300 MiB\nESP"
                    size: 300
                    color: "#659bd5"
                  - label: "free"
                    size: 1
                    color: "#2a2a2a"
              - type: bar_graph
                label: usage
                height: 6
                bars:
                  - label: root
                    value: 42
                    color: "#6aa84f"
              - type: line_graph
                label: load
                height: 5
                series:
                  - name: cpu
                    color: "#76b7ff"
                    points: [1, 3, 2, 5]
            buttons:
              - label: Reset map
                action: reset:map
            "##,
        )
        .unwrap();
        dialog.validate().unwrap();
        assert!(matches!(dialog.children[0], Element::ShapeGraph { .. }));
        assert!(matches!(dialog.children[1], Element::BarGraph { .. }));
        assert!(matches!(dialog.children[2], Element::LineGraph { .. }));
    }

    #[test]
    fn absolute_shape_coords_are_bounded() {
        let dialog: Dialog = serde_yaml::from_str(
            r#"
            children:
              - type: shape_graph
                layout: absolute
                height: 3
                items:
                  - label: too-wide
                    size: 1
                    x: 0.1
                    width: 1.5
            "#,
        )
        .unwrap();
        assert!(dialog.validate().unwrap_err().contains("outside 0.0..=1.0"));
    }

    #[test]
    fn button_actions_parse_all_forms() {
        let dialog: Dialog = serde_yaml::from_str(
            r#"
            children:
              - type: text
                id: name
              - type: box
                id: pane
                children:
                  - type: text
                    id: inside
            buttons:
              - label: All
                action: reset
              - label: One
                action: reset:name
              - label: Box
                action: reset_box:pane
              - label: Focus
                action: focus:inside
            "#,
        )
        .unwrap();
        dialog.validate().unwrap();
        assert_eq!(dialog.buttons[0].action, ButtonAction::Reset);
        assert_eq!(
            dialog.buttons[1].action,
            ButtonAction::ResetControl("name".into())
        );
        assert_eq!(
            dialog.buttons[2].action,
            ButtonAction::ResetBox("pane".into())
        );
        assert_eq!(
            dialog.buttons[3].action,
            ButtonAction::Focus("inside".into())
        );
    }

    #[test]
    fn unknown_button_action_is_rejected() {
        let error = serde_yaml::from_str::<Dialog>(
            r#"
            children: [{"type":"label","text":"hi"}]
            buttons: [{"label":"Bad","action":"explode"}]
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("unknown button action"));
    }

    #[test]
    fn table_parses_and_validates() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "children": [{
                "type": "table",
                "id": "parts",
                "headers": ["#", "Path", "Size"],
                "align": ["right", "left", "right"],
                "height": 6,
                "selected": 1,
                "rows": [
                    {"cells": ["1", "/dev/sda1", "300 MiB"], "value": "part:1"},
                    {"cells": ["2", "/dev/sda2", "1.00 GiB"], "value": "part:2"}
                ]
            }],
            "buttons": [{"label": "Reset", "action": "reset:parts"}]
        }))
        .unwrap();
        dialog.validate().unwrap();
        let Element::Table { rows, .. } = &dialog.children[0] else {
            panic!("expected table");
        };
        assert_eq!(rows[0].value.as_deref(), Some("part:1"));

        let bad = |value: serde_json::Value| {
            let dialog: Dialog = serde_json::from_value(value).unwrap();
            dialog.validate().unwrap_err().to_string()
        };
        assert!(bad(serde_json::json!({
            "children": [{"type": "table", "id": "t", "headers": ["A"], "rows": [{"cells": []}]}],
        })).contains("0 cell(s), expected 1"));
        assert!(
            bad(serde_json::json!({
                "children": [{"type": "table", "id": "t", "headers": [], "rows": []}],
            }))
            .contains("at least one header")
        );
        assert!(bad(serde_json::json!({
            "children": [{"type": "table", "id": "t", "headers": ["A"], "height": 0, "rows": []}],
        })).contains("height must be greater than zero"));
        assert!(
            bad(serde_json::json!({
                "children": [{"type": "table", "id": "t", "headers": ["A"], "selected": 2,
                    "rows": [{"cells": ["x"]}]}],
            }))
            .contains("selected index 2")
        );
    }

    #[test]
    fn hotkeys_parse_and_validate() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl title="hotkeys">
                <hotkeys>
                    <hotkey key="q" action="quit"/>
                    <hotkey key="enter" action="return"/>
                    <hotkey key="ctrl+s" action="save"/>
                    <hotkey key="ctrl+r" action="reset"/>
                    <hotkey key="f2" action="focus" id="name"/>
                    <hotkey key="f3" action="scroll" id="fields"/>
                    <hotkey key="f4" action="move" id="volume"/>
                    <hotkey key="shift+tab" action="focus-previous"/>
                </hotkeys>
                <box id="fields">
                    <text id="name" value="Ada"/>
                    <slider id="volume" value="50"/>
                </box>
            </ratl>"#,
        )
        .unwrap();
        dialog.validate().unwrap();
        assert_eq!(dialog.hotkeys.len(), 8);
        assert_eq!(dialog.hotkeys[0].resolve().unwrap().1, ButtonAction::Cancel);
        assert_eq!(dialog.hotkeys[1].resolve().unwrap().1, ButtonAction::Submit);
        assert_eq!(
            dialog.hotkeys[4].resolve().unwrap(),
            (
                KeyCombo {
                    code: KeyCode::F(2),
                    modifiers: KeyModifiers::NONE
                },
                ButtonAction::Focus("name".into())
            )
        );
        assert_eq!(
            dialog.hotkeys[5].resolve().unwrap().1,
            ButtonAction::Scroll("fields".into())
        );
        assert_eq!(
            dialog.hotkeys[6].resolve().unwrap().1,
            ButtonAction::Move("volume".into())
        );
        assert_eq!(
            dialog.hotkeys[7].resolve().unwrap().0.code,
            KeyCode::BackTab
        );

        let duplicate = serde_json::json!({
            "children": [{"type":"label","text":"hi"}],
            "hotkeys": [
                {"key":"q","action":"quit"},
                {"key":"q","action":"return"}
            ]
        });
        let dialog: Dialog = serde_json::from_value(duplicate).unwrap();
        assert!(dialog.validate().unwrap_err().contains("duplicate hotkey"));

        let missing_target = serde_json::json!({
            "children": [{"type":"label","text":"hi"}],
            "hotkeys": [{"key":"f2","action":"focus","id":"nope"}]
        });
        let dialog: Dialog = serde_json::from_value(missing_target).unwrap();
        assert!(dialog.validate().unwrap_err().contains("focus target"));
    }

    #[test]
    fn plain_f_hotkey_parses_as_character_not_function_key() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "hotkeys": [
                {"key": "f", "action": "return", "while_typing": true},
                {"key": "f2", "action": "focus", "id": "query"}
            ],
            "children": [{"type": "text", "id": "query"}]
        }))
        .unwrap();
        dialog.validate().unwrap();
        assert_eq!(
            dialog.hotkeys[0].resolve().unwrap().0,
            KeyCombo {
                code: KeyCode::Char('f'),
                modifiers: KeyModifiers::NONE
            }
        );
        assert_eq!(
            dialog.hotkeys[1].resolve().unwrap().0,
            KeyCombo {
                code: KeyCode::F(2),
                modifiers: KeyModifiers::NONE
            }
        );
    }

    #[test]
    fn hotkey_while_typing_parses() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl>
                <hotkeys>
                    <hotkey key="r" action="return" while-typing="true"/>
                </hotkeys>
                <text id="query"/>
            </ratl>"#,
        )
        .unwrap();
        dialog.validate().unwrap();
        assert!(dialog.hotkeys[0].while_typing);
        let json: Dialog = serde_json::from_value(serde_json::json!({
            "hotkeys": [{"key": "r", "action": "return", "while_typing": true}],
            "children": [{"type": "text", "id": "query"}]
        }))
        .unwrap();
        assert!(json.hotkeys[0].while_typing);
    }

    #[test]
    fn hotkey_choice_navigation_requires_choice_target() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl>
                <hotkeys>
                    <hotkey key="j" action="choice-next" id="pick" while-typing="true"/>
                    <hotkey key="k" action="choice-previous" id="pick" while-typing="true"/>
                </hotkeys>
                <radio id="pick">
                    <option>one</option>
                    <option>two</option>
                </radio>
            </ratl>"#,
        )
        .unwrap();
        dialog.validate().unwrap();
        assert_eq!(
            dialog.hotkeys[0].resolve().unwrap().1,
            ButtonAction::ChoiceNext("pick".into())
        );
        assert_eq!(
            dialog.hotkeys[1].resolve().unwrap().1,
            ButtonAction::ChoicePrevious("pick".into())
        );

        let invalid: Dialog = serde_json::from_value(serde_json::json!({
            "hotkeys": [{"key":"j","action":"choice-next","id":"query","while_typing":true}],
            "children": [{"type":"text","id":"query"}]
        }))
        .unwrap();
        assert!(invalid.validate().unwrap_err().contains("radio or select"));
    }

    #[test]
    fn dialog_border_style_parses_and_defaults() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "border": "none",
            "children": [{"type":"label","text":"hi"}]
        }))
        .unwrap();
        assert_eq!(dialog.border, BorderStyle::None);
        let default: Dialog = serde_json::from_value(serde_json::json!({
            "children": [{"type":"label","text":"hi"}]
        }))
        .unwrap();
        assert_eq!(default.border, BorderStyle::Rounded);
    }

    #[test]
    fn layout_borders_colors_and_background_parse() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r##"<ratl>
                <layout id="panel" x="0" y="0" width="50%" height="40%"
                        borders="bottom" border-style="dashed"
                        border-color="#ff8800" background="#112233">
                    <label>content</label>
                </layout>
            </ratl>"##,
        )
        .unwrap();
        dialog.validate().unwrap();
        match &dialog.children[0] {
            Element::Layout {
                border_style,
                borders,
                border_color,
                background,
                ..
            } => {
                assert_eq!(*borders, Some(TableBorders::Bottom));
                assert_eq!(*border_style, Some(BorderStyle::Dashed));
                assert_eq!(
                    border_color.map(|color| color.0),
                    Some(Color::Rgb(0xff, 0x88, 0x00))
                );
                assert_eq!(
                    background.map(|color| color.0),
                    Some(Color::Rgb(0x11, 0x22, 0x33))
                );
            }
            other => panic!("expected layout, got {other:?}"),
        }

        let json: Dialog = serde_json::from_value(serde_json::json!({
            "children": [{
                "type": "layout",
                "id": "panel",
                "borders": "right",
                "border_style": "double",
                "border_color": "red",
                "background": "#010203",
                "style": {"background": "#445566"},
                "children": [{"type": "label", "text": "content"}]
            }]
        }))
        .unwrap();
        json.validate().unwrap();
        match &json.children[0] {
            Element::Layout {
                border_style,
                borders,
                border_color,
                background,
                style,
                ..
            } => {
                assert_eq!(*borders, Some(TableBorders::Right));
                assert_eq!(*border_style, Some(BorderStyle::Double));
                assert_eq!(border_color.map(|color| color.0), Some(Color::Red));
                assert_eq!(
                    background.map(|color| color.0),
                    Some(Color::Rgb(0x01, 0x02, 0x03))
                );
                assert_eq!(
                    style.bg.map(|color| color.0),
                    Some(Color::Rgb(0x44, 0x55, 0x66))
                );
            }
            other => panic!("expected layout, got {other:?}"),
        }
    }

    #[test]
    fn layout_and_footer_ratml_parse_and_hoist_buttons() {
        let mut dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl>
                <layout id="side" x="0" y="0" width="30%" border="left" padding="1">
                    <label>side</label>
                    <buttons><button label="Close" action="cancel"/></buttons>
                </layout>
                <layout id="main" x="30%" width="70%" border="none">
                    <label>main</label>
                </layout>
                <footer position="bottom" alignment="center" separator="true">
                    <buttons><button label="Done" action="submit"/></buttons>
                </footer>
            </ratl>"#,
        )
        .unwrap();
        assert_eq!(dialog.buttons.len(), 2);
        assert_eq!(dialog.buttons[0].label, "Close");
        assert_eq!(dialog.buttons[1].label, "Done");
        // Hoisting is idempotent; repeated calls keep inline button mappings.
        dialog.hoist_layout_buttons();
        assert_eq!(dialog.buttons.len(), 2);
        match &dialog.children[0] {
            Element::Layout {
                button_indices,
                border,
                width,
                ..
            } => {
                assert_eq!(button_indices, &vec![0]);
                assert_eq!(*border, BorderStyle::Left);
                assert_eq!(*width, Some(Dimension::Percent(30)));
            }
            other => panic!("expected layout, got {other:?}"),
        }
        match &dialog.children[2] {
            Element::Footer {
                position,
                alignment,
                separator,
                button_indices,
                ..
            } => {
                assert_eq!(*position, FooterPosition::Bottom);
                assert_eq!(*alignment, Align::Center);
                assert!(*separator);
                assert_eq!(button_indices, &vec![1]);
            }
            other => panic!("expected footer, got {other:?}"),
        }
        dialog.validate().unwrap();
    }
}
