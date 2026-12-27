//! Lightweight inline text styling for labels and option text.
//!
//! `<color ...>text</color>` supports foreground/background colours and common
//! terminal modifiers. Unknown or unterminated tags are rendered literally.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use unicode_width::UnicodeWidthStr;

use crate::model::parse_color_name;

const OPEN: &str = "<color";
const CLOSE: &str = "</color>";
const ESC_OPEN: &str = r"\<color";
const ESC_CLOSE: &str = r"\</color>";

#[derive(Debug, Clone, Copy, Default)]
struct Patch {
    fg: Option<Color>,
    bg: Option<Color>,
    add: Modifier,
}

impl Patch {
    fn merge(self, other: Self) -> Self {
        Self {
            fg: other.fg.or(self.fg),
            bg: other.bg.or(self.bg),
            add: self.add | other.add,
        }
    }
}

fn apply_style(mut style: Style, patch: Patch) -> Style {
    if let Some(fg) = patch.fg {
        style = style.fg(fg);
    }
    if let Some(bg) = patch.bg {
        style = style.bg(bg);
    }
    style.add_modifier(patch.add)
}

fn split_tokens(input: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for character in input.chars() {
        match quote {
            Some(delimiter) if character == delimiter => quote = None,
            Some(_) => current.push(character),
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None => current.push(character),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Some(tokens)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "" | "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_open_tag(input: &str) -> Option<(Patch, usize)> {
    let rest = input.strip_prefix(OPEN)?;
    let first = rest.chars().next()?;
    if !(first.is_whitespace() || first == '=' || first == '>') {
        return None;
    }
    let mut quote = None;
    let end = rest.char_indices().find_map(|(index, character)| {
        match quote {
            Some(delimiter) if character == delimiter => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '>' => return Some(index),
            None => {}
        }
        None
    })?;
    let inner = &rest[..end];
    if inner.trim_end().ends_with('/') {
        return None;
    }
    let inner = inner.trim();
    let attr_text = if let Some(value) = inner.strip_prefix('=') {
        format!("color={}", value.trim())
    } else {
        inner.to_owned()
    };
    let tokens = split_tokens(&attr_text)?;
    let mut patch = Patch::default();
    let mut bare_colors = 0;
    for token in tokens {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((key, value)) = token.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "fg" | "foreground" | "color" | "colour" => {
                    patch.fg = Some(parse_color_name(value).ok()?);
                }
                "bg" | "background" => {
                    patch.bg = Some(parse_color_name(value).ok()?);
                }
                "bold" | "b" => {
                    if parse_bool(value)? {
                        patch.add |= Modifier::BOLD;
                    }
                }
                "italic" | "i" => {
                    if parse_bool(value)? {
                        patch.add |= Modifier::ITALIC;
                    }
                }
                "underline" | "underlined" | "u" => {
                    if parse_bool(value)? {
                        patch.add |= Modifier::UNDERLINED;
                    }
                }
                "dim" => {
                    if parse_bool(value)? {
                        patch.add |= Modifier::DIM;
                    }
                }
                "reverse" | "reversed" | "highlight" | "highlighted" => {
                    if let Some(enabled) = parse_bool(value) {
                        if enabled {
                            patch.add |= Modifier::REVERSED;
                        }
                    } else {
                        patch.bg = Some(parse_color_name(value).ok()?);
                    }
                }
                _ => return None,
            }
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "bold" | "b" => patch.add |= Modifier::BOLD,
            "italic" | "i" => patch.add |= Modifier::ITALIC,
            "underline" | "underlined" | "u" => patch.add |= Modifier::UNDERLINED,
            "dim" => patch.add |= Modifier::DIM,
            "reverse" | "reversed" | "highlight" | "highlighted" => patch.add |= Modifier::REVERSED,
            _ => {
                let color = parse_color_name(token).ok()?;
                if patch.fg.is_none() && bare_colors == 0 {
                    patch.fg = Some(color);
                } else if patch.bg.is_none() && bare_colors == 1 {
                    patch.bg = Some(color);
                } else {
                    return None;
                }
                bare_colors += 1;
            }
        }
    }
    Some((patch, OPEN.len() + end + 1))
}

fn next_special(input: &str) -> Option<usize> {
    input.char_indices().skip(1).find_map(|(index, character)| {
        if character == '<' {
            return Some(index);
        }
        if character == '\\' {
            let rest = &input[index..];
            if rest.starts_with(ESC_OPEN) || rest.starts_with(ESC_CLOSE) {
                return Some(index);
            }
        }
        None
    })
}

/// Find the closing tag matching an already-consumed opening tag.
fn find_matching_close(input: &str) -> Option<usize> {
    let mut depth = 1_usize;
    let mut index = 0_usize;
    while index < input.len() {
        let rest = &input[index..];
        if rest.starts_with(ESC_OPEN) {
            index += ESC_OPEN.len();
            continue;
        }
        if rest.starts_with(ESC_CLOSE) {
            index += ESC_CLOSE.len();
            continue;
        }
        if rest.starts_with(CLOSE) {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
            index += CLOSE.len();
            continue;
        }
        if let Some((_, len)) = parse_open_tag(rest) {
            depth += 1;
            index += len;
            continue;
        }
        match next_special(rest) {
            Some(offset) => index += offset,
            None => return None,
        }
    }
    None
}

fn push_segment(out: &mut Vec<(String, Patch)>, text: &str, patch: Patch) {
    if text.is_empty() {
        return;
    }
    if let Some((last, last_patch)) = out.last_mut()
        && last_patch.fg == patch.fg
        && last_patch.bg == patch.bg
        && last_patch.add == patch.add
    {
        last.push_str(text);
        return;
    }
    out.push((text.to_owned(), patch));
}

fn parse_into(input: &str, patch: Patch, out: &mut Vec<(String, Patch)>) {
    let mut index = 0_usize;
    while index < input.len() {
        let rest = &input[index..];
        if rest.starts_with(ESC_OPEN) {
            push_segment(out, OPEN, patch);
            index += ESC_OPEN.len();
            continue;
        }
        if rest.starts_with(ESC_CLOSE) {
            push_segment(out, CLOSE, patch);
            index += ESC_CLOSE.len();
            continue;
        }
        if let Some((inner_patch, len)) = parse_open_tag(rest) {
            let after = &rest[len..];
            if let Some(close) = find_matching_close(after) {
                let inner = &after[..close];
                parse_into(inner, patch.merge(inner_patch), out);
                index += len + close + CLOSE.len();
                continue;
            }
        }
        let end = match next_special(rest) {
            Some(offset) => index + offset,
            None => input.len(),
        };
        push_segment(out, &input[index..end], patch);
        index = end;
    }
}

fn parse_segments(input: &str) -> Vec<(String, Patch)> {
    let mut segments = Vec::new();
    parse_into(input, Patch::default(), &mut segments);
    segments
}

/// Render markup into a styled ratatui text block, splitting on newlines.
pub fn styled_text(input: &str, base: Style) -> Text<'static> {
    let mut lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    for (text, patch) in parse_segments(input) {
        let style = apply_style(base, patch);
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                lines.push(Vec::new());
            }
            if !part.is_empty() {
                lines
                    .last_mut()
                    .expect("markup has a line")
                    .push(Span::styled(part.to_owned(), style));
            }
        }
    }
    Text::from(lines.into_iter().map(Line::from).collect::<Vec<_>>())
}

/// Render one line of markup, dropping anything after a newline.
pub fn styled_line(input: &str, base: Style) -> Line<'static> {
    let mut spans = Vec::new();
    for (text, patch) in parse_segments(input) {
        let style = apply_style(base, patch);
        if let Some((before, _)) = text.split_once('\n') {
            if !before.is_empty() {
                spans.push(Span::styled(before.to_owned(), style));
            }
            break;
        }
        if !text.is_empty() {
            spans.push(Span::styled(text, style));
        }
    }
    Line::from(spans)
}

/// The visible text with markup tags removed.
pub fn strip_markup(input: &str) -> String {
    parse_segments(input)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// Display width of the visible text, ignoring markup tags.
pub fn visible_width(input: &str) -> usize {
    strip_markup(input)
        .split('\n')
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn parses_colors_modifiers_and_nesting() {
        let base = Style::default().fg(Color::White).bg(Color::Black);
        let text = styled_text(
            "a <color red>red <color bold>bold</color></color> <color bg=blue highlight>hit</color>",
            base,
        );
        let spans: Vec<_> = text.lines[0].spans.clone();
        assert_eq!(spans[0].content, "a ");
        assert_eq!(spans[0].style.fg, Some(Color::White));
        assert_eq!(spans[1].content, "red ");
        assert_eq!(spans[1].style.fg, Some(Color::Red));
        assert_eq!(spans[2].content, "bold");
        assert_eq!(spans[2].style.fg, Some(Color::Red));
        assert!(spans[2].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[3].content, " ");
        assert_eq!(spans[4].content, "hit");
        assert_eq!(spans[4].style.bg, Some(Color::Blue));
        assert!(spans[4].style.add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn malformed_or_unmatched_tags_stay_literal() {
        let plain = "press <color> for the color input";
        assert_eq!(strip_markup(plain), plain);
        assert_eq!(
            strip_markup("x <color nope>y</color>"),
            "x <color nope>y</color>"
        );
        assert_eq!(strip_markup("<color green>ok</color>"), "ok");
    }

    #[test]
    fn escaped_tags_render_literally_and_do_not_break_nesting() {
        assert_eq!(
            strip_markup(r"\<color red>literal\</color>"),
            "<color red>literal</color>"
        );
        let base = Style::default();
        let text = styled_text(r"<color green>a \</color> b</color>", base);
        let spans = &text.lines[0].spans;
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content, "a </color> b");
        assert_eq!(spans[0].style.fg, Some(Color::Green));
    }

    #[test]
    fn fg_color_bg_highlight_and_bold_aliases_parse() {
        let base = Style::default();
        let text = styled_text(
            r##"<color fg="#6aa84f" bold>r</color> <color color=cyan highlight=#223344>hit</color>"##,
            base,
        );
        let spans = &text.lines[0].spans;
        assert_eq!(spans[0].content, "r");
        assert_eq!(spans[0].style.fg, Some(Color::Rgb(0x6a, 0xa8, 0x4f)));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[2].content, "hit");
        assert_eq!(spans[2].style.fg, Some(Color::Cyan));
        assert_eq!(spans[2].style.bg, Some(Color::Rgb(0x22, 0x33, 0x44)));
    }

    #[test]
    fn visible_width_ignores_tags() {
        assert_eq!(visible_width(" <color fg=\"#6aa84f\">ab</color>cd"), 5);
    }
}
