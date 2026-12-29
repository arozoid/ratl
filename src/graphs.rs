//! Graph element rendering: colored shape diagrams, bar charts, and line plots.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{MouseRegion, MouseTarget};
use crate::model::{BarDatum, GraphDirection, LineSeries, ShapeItem, ShapeLayout, Theme};

const EMPTY: Color = Color::Reset;

pub fn shape_graph_height(height: u16, legend: bool, items: &[ShapeItem]) -> u16 {
    let diagram = height.max(1);
    if legend {
        diagram.saturating_add(legend_rows(items.len()))
    } else {
        diagram
    }
}

fn legend_rows(count: usize) -> u16 {
    count.max(1).div_ceil(2) as u16
}

#[allow(clippy::too_many_arguments)]
pub fn render_shape_graph(
    id: Option<&str>,
    height: u16,
    layout: ShapeLayout,
    legend: bool,
    items: &[ShapeItem],
    theme: &Theme,
    background: Color,
    area: Rect,
    buffer: &mut Buffer,
    mouse_regions: &mut Vec<MouseRegion>,
) {
    if area.width == 0 || area.height == 0 || items.is_empty() {
        return;
    }
    let legend_height = if legend {
        legend_rows(items.len()).min(area.height.saturating_sub(1))
    } else {
        0
    };
    let diagram_height = area
        .height
        .saturating_sub(legend_height)
        .min(height.max(1))
        .max(1);
    let diagram = Rect::new(area.x, area.y, area.width, diagram_height);

    let total_weight: f64 = items.iter().map(|item| item.size.max(0.0001)).sum();
    let mut x = diagram.x;
    let mut remaining = diagram.width;
    let count = items.len();

    for (index, item) in items.iter().enumerate() {
        let rect = match layout {
            ShapeLayout::Flow => {
                let left = if index + 1 == count {
                    remaining
                } else {
                    let share = ((item.size.max(0.0001) / total_weight) * f64::from(diagram.width))
                        .round() as u16;
                    let max_share = remaining.saturating_sub((count - index - 1) as u16);
                    share.clamp(1.min(max_share), max_share.max(1))
                };
                let rect = Rect::new(x, diagram.y, left, diagram_height);
                x = x.saturating_add(left);
                remaining = remaining.saturating_sub(left);
                rect
            }
            ShapeLayout::Absolute => {
                let rx = item.x.unwrap_or(0.0).clamp(0.0, 1.0);
                let ry = item.y.unwrap_or(0.0).clamp(0.0, 1.0);
                let rw = item.width.unwrap_or(item.size).clamp(0.0, 1.0);
                let rh = item.height.unwrap_or(1.0).clamp(0.0, 1.0);
                let ix = (rx * f64::from(diagram.width)).round() as u16;
                let iy = (ry * f64::from(diagram_height)).round() as u16;
                let iw = (rw * f64::from(diagram.width)).round() as u16;
                let ih = (rh * f64::from(diagram_height)).round() as u16;
                Rect::new(
                    diagram
                        .x
                        .saturating_add(ix)
                        .min(diagram.right().saturating_sub(1)),
                    diagram
                        .y
                        .saturating_add(iy)
                        .min(diagram.bottom().saturating_sub(1)),
                    iw.max(1).min(diagram.width),
                    ih.max(1).min(diagram_height),
                )
            }
        };
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        let fill = item.color.map_or(theme.accent.0, |color| color.0);
        let text_color = item.text_color.map_or_else(
            || readable_text(fill, theme.focus_foreground.0, background),
            |color| color.0,
        );
        buffer.set_style(rect, Style::default().fg(text_color).bg(fill));
        // A one-cell divider on the right edge separates adjacent blocks of
        // the same colour without consuming an extra row.
        if matches!(layout, ShapeLayout::Flow) && index + 1 < count && rect.width > 1 {
            let divider = Rect::new(rect.right().saturating_sub(1), rect.y, 1, rect.height);
            buffer.set_style(divider, Style::default().bg(background));
        }
        render_shape_label(item, rect, text_color, fill, buffer);
        if let Some(id) = id {
            mouse_regions.push(MouseRegion {
                area: rect,
                target: MouseTarget::GraphItem {
                    id: id.to_owned(),
                    value: item.value.clone().unwrap_or_else(|| item.label.clone()),
                },
            });
        }
    }

    if legend_height > 0 {
        render_shape_legend(
            items,
            theme,
            background,
            Rect::new(
                area.x,
                area.y.saturating_add(diagram_height),
                area.width,
                legend_height,
            ),
            buffer,
        );
    }
}

fn readable_text(fill: Color, dark: Color, light: Color) -> Color {
    match fill {
        Color::Rgb(r, g, b) => {
            let luminance = f64::from(r) * 0.299 + f64::from(g) * 0.587 + f64::from(b) * 0.114;
            if luminance > 140.0 { dark } else { light }
        }
        EMPTY => dark,
        _ => light,
    }
}

fn render_shape_label(item: &ShapeItem, rect: Rect, fg: Color, bg: Color, buffer: &mut Buffer) {
    let lines: Vec<&str> = item.label.lines().collect();
    if lines.is_empty() || rect.width < 3 || rect.height == 0 {
        return;
    }
    let style = Style::default().fg(fg).bg(bg);
    let start_y = rect.y + (rect.height.saturating_sub(lines.len() as u16)) / 2;
    for (offset, line) in lines.iter().enumerate().take(rect.height as usize) {
        let y = start_y.saturating_add(offset as u16);
        if y >= rect.bottom() {
            break;
        }
        let text = truncate(line, rect.width as usize);
        let x = rect.x + (rect.width.saturating_sub(text.width() as u16)) / 2;
        buffer.set_stringn(x, y, &text, rect.width as usize, style);
    }
}

fn render_shape_legend(
    items: &[ShapeItem],
    theme: &Theme,
    background: Color,
    area: Rect,
    buffer: &mut Buffer,
) {
    let col_width = area.width / 2;
    if col_width < 4 {
        return;
    }
    let style = Style::default().fg(theme.label.0).bg(background);
    for (index, item) in items.iter().enumerate().take(area.height as usize * 2) {
        let col = index % 2;
        let row = index / 2;
        if row >= area.height as usize {
            break;
        }
        let x = area.x + (col as u16) * col_width;
        let y = area.y + row as u16;
        let swatch = Style::default()
            .fg(item.color.map_or(theme.accent.0, |c| c.0))
            .bg(background);
        buffer.set_stringn(x, y, "■", 1, swatch);
        let label = item.label.replace('\n', " ");
        let text = truncate(&label, col_width.saturating_sub(2) as usize);
        buffer.set_stringn(
            x.saturating_add(2),
            y,
            &text,
            col_width.saturating_sub(2) as usize,
            style,
        );
    }
}

pub fn bar_graph_height(direction: GraphDirection, height: u16, bars: &[BarDatum]) -> u16 {
    match direction {
        GraphDirection::Vertical => height.max(1).saturating_add(1),
        GraphDirection::Horizontal => (bars.len() as u16).max(1),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_bar_graph(
    direction: GraphDirection,
    height: u16,
    max: Option<f64>,
    bars: &[BarDatum],
    theme: &Theme,
    background: Color,
    area: Rect,
    buffer: &mut Buffer,
) {
    if area.width == 0 || area.height == 0 || bars.is_empty() {
        return;
    }
    let ceiling = max.filter(|value| *value > 0.0).unwrap_or_else(|| {
        bars.iter()
            .map(|bar| bar.value)
            .fold(0.0, f64::max)
            .max(1.0)
    });
    match direction {
        GraphDirection::Vertical => {
            render_vertical_bars(height, ceiling, bars, theme, background, area, buffer)
        }
        GraphDirection::Horizontal => {
            render_horizontal_bars(ceiling, bars, theme, background, area, buffer)
        }
    }
}

fn render_vertical_bars(
    height: u16,
    ceiling: f64,
    bars: &[BarDatum],
    theme: &Theme,
    background: Color,
    area: Rect,
    buffer: &mut Buffer,
) {
    let plot_height = area.height.saturating_sub(1).min(height.max(1));
    if plot_height == 0 {
        return;
    }
    let slot = area.width / bars.len() as u16;
    if slot == 0 {
        return;
    }
    let label_style = Style::default().fg(theme.label.0).bg(background);
    for (index, bar) in bars
        .iter()
        .enumerate()
        .take(area.width as usize / slot.max(1) as usize)
    {
        let x = area.x + index as u16 * slot;
        let bar_width = slot.saturating_sub(2).max(1);
        let bx = x + (slot.saturating_sub(bar_width)) / 2;
        let filled =
            ((bar.value / ceiling).clamp(0.0, 1.0) * f64::from(plot_height)).round() as u16;
        let color = bar.color.map_or(theme.accent.0, |c| c.0);
        let bar_style = Style::default().fg(color).bg(background);
        let top = area.y.saturating_add(plot_height).saturating_sub(filled);
        for dy in 0..filled {
            let y = top.saturating_add(dy);
            if y < area.y + plot_height {
                let row = Rect::new(bx, y, bar_width, 1);
                buffer.set_style(row, bar_style);
                buffer.set_stringn(
                    bx,
                    y,
                    "█".repeat(bar_width as usize),
                    bar_width as usize,
                    bar_style,
                );
            }
        }
        let label = truncate(&bar.label, slot.saturating_sub(1) as usize);
        buffer.set_stringn(
            x,
            area.y.saturating_add(plot_height),
            &label,
            slot as usize,
            label_style,
        );
    }
}

fn render_horizontal_bars(
    ceiling: f64,
    bars: &[BarDatum],
    theme: &Theme,
    background: Color,
    area: Rect,
    buffer: &mut Buffer,
) {
    let label_width = (area.width / 3).clamp(4, 18);
    let value_width = 7_u16.min(area.width.saturating_sub(label_width + 2));
    let track_width = area
        .width
        .saturating_sub(label_width)
        .saturating_sub(value_width)
        .saturating_sub(2);
    let style = Style::default().fg(theme.label.0).bg(background);
    for (index, bar) in bars.iter().enumerate().take(area.height as usize) {
        let y = area.y + index as u16;
        buffer.set_stringn(
            area.x,
            y,
            truncate(&bar.label, label_width as usize),
            label_width as usize,
            style,
        );
        let color = bar.color.map_or(theme.accent.0, |c| c.0);
        let filled =
            ((bar.value / ceiling).clamp(0.0, 1.0) * f64::from(track_width)).round() as u16;
        let bar_style = Style::default().fg(color).bg(background);
        let bx = area.x.saturating_add(label_width).saturating_add(1);
        if filled > 0 {
            buffer.set_stringn(
                bx,
                y,
                "█".repeat(filled as usize),
                filled as usize,
                bar_style,
            );
        }
        if value_width > 0 {
            let value = format!("{:>width$.1}", bar.value, width = value_width as usize);
            let value = truncate(&value, value_width as usize);
            buffer.set_stringn(
                area.right().saturating_sub(value_width),
                y,
                &value,
                value_width as usize,
                style,
            );
        }
    }
}

pub fn line_graph_height(height: u16, label: Option<&str>) -> u16 {
    height
        .max(1)
        .saturating_add(u16::from(label.is_some_and(|text| !text.is_empty())))
}

#[allow(clippy::too_many_arguments)]
pub fn render_line_graph(
    label: Option<&str>,
    height: u16,
    y_min: Option<f64>,
    y_max: Option<f64>,
    axes: bool,
    series: &[LineSeries],
    theme: &Theme,
    background: Color,
    area: Rect,
    buffer: &mut Buffer,
) {
    if area.width == 0 || area.height == 0 || series.is_empty() {
        return;
    }
    let mut y = area.y;
    if let Some(label) = label.filter(|text| !text.is_empty()) {
        let style = Style::default().fg(theme.label.0).bg(background);
        buffer.set_stringn(area.x, y, label, area.width as usize, style);
        y = y.saturating_add(1);
    }
    let plot_height = area.bottom().saturating_sub(y).min(height.max(1));
    if plot_height == 0 {
        return;
    }
    let gutter = if axes { 6_u16.min(area.width / 3) } else { 0 };
    let plot = Rect::new(
        area.x.saturating_add(gutter),
        y,
        area.width.saturating_sub(gutter),
        plot_height,
    );
    if plot.width == 0 || plot.height == 0 {
        return;
    }
    let mut low = y_min.unwrap_or(f64::INFINITY);
    let mut high = y_max.unwrap_or(f64::NEG_INFINITY);
    if !low.is_finite() || !high.is_finite() {
        for point in series.iter().flat_map(|line| line.points.iter()) {
            low = low.min(*point);
            high = high.max(*point);
        }
    }
    if !low.is_finite() {
        low = 0.0;
    }
    if !high.is_finite() || high <= low {
        high = low + 1.0;
    }
    if axes && gutter > 0 {
        let style = Style::default().fg(theme.muted.0).bg(background);
        let top = format!("{:>width$.0}", high, width = gutter as usize);
        let bottom = format!("{:>width$.0}", low, width = gutter as usize);
        buffer.set_stringn(area.x, y, &top, gutter as usize, style);
        buffer.set_stringn(
            area.x,
            y.saturating_add(plot_height).saturating_sub(1),
            &bottom,
            gutter as usize,
            style,
        );
    }

    let cols = (plot.width as usize) * 2;
    let rows = (plot.height as usize) * 4;
    let mut cells = vec![(0_u8, theme.accent.0); cols * rows];
    for line in series {
        if line.points.is_empty() {
            continue;
        }
        let color = line.color.map_or(theme.accent.0, |c| c.0);
        let samples: Vec<f64> = if line.points.len() == 1 {
            vec![line.points[0]; cols]
        } else {
            (0..cols)
                .map(|col| {
                    let pos =
                        (col as f64) * (line.points.len() - 1) as f64 / (cols - 1).max(1) as f64;
                    let base = pos.floor() as usize;
                    let frac = pos - base as f64;
                    let a = line.points[base.min(line.points.len() - 1)];
                    let b = line.points[(base + 1).min(line.points.len() - 1)];
                    a + (b - a) * frac
                })
                .collect()
        };
        for (col, value) in samples.into_iter().enumerate() {
            let norm = ((value - low) / (high - low)).clamp(0.0, 1.0);
            let row = ((1.0 - norm) * (rows - 1) as f64).round() as usize;
            let index = row.min(rows - 1) * cols + col;
            let (bits, _) = &mut cells[index];
            let cell_col = col % 2;
            let cell_row = row % 4;
            let mask = match (cell_col, cell_row) {
                (0, 0) => 0x01,
                (0, 1) => 0x02,
                (0, 2) => 0x04,
                (0, _) => 0x40,
                (_, 0) => 0x08,
                (_, 1) => 0x10,
                (_, 2) => 0x20,
                (_, _) => 0x80,
            };
            *bits |= mask;
            cells[index].1 = color;
        }
    }

    for cy in 0..plot.height as usize {
        for cx in 0..plot.width as usize {
            let mut bits = 0_u8;
            let mut color = theme.accent.0;
            for py in 0..4 {
                for px in 0..2 {
                    let col = cx * 2 + px;
                    let row = cy * 4 + py;
                    if row >= rows || col >= cols {
                        continue;
                    }
                    let (cell_bits, cell_color) = cells[row * cols + col];
                    if cell_bits != 0 {
                        bits = cell_bits;
                        color = cell_color;
                    }
                }
            }
            if bits != 0 {
                let symbol = char::from_u32(0x2800 + u32::from(bits)).unwrap_or('•');
                let x = plot.x + cx as u16;
                let cell_y = plot.y + cy as u16;
                let cell = &mut buffer[(x, cell_y)];
                cell.set_symbol(&symbol.to_string());
                cell.set_style(Style::default().fg(color).bg(background));
            }
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.width() <= max {
        return text.to_owned();
    }
    if max == 1 {
        return "…".to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + width > max - 1 {
            break;
        }
        out.push(ch);
        used += width;
    }
    out.push('…');
    out
}
