//! Rendering and layout for declarative dialogs.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use image::RgbaImage;
use image::imageops::{self, FilterType};
use ratatui::Frame;
use ratatui::buffer::{Buffer, Cell as BufferCell};
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{
    App, ControlState, LoadedImage, MouseRegion, MouseTarget, OpenMenu, ScrollContainerInfo,
    ScrollTargetInfo,
};
use crate::graphs;
use crate::markup;
use crate::model::{
    Align, BorderStyle, ButtonKind, CrossAlign, Dimension, Direction, Element, ImageFit, Justify,
    SearchMode, Spacing, SpacingSides, StyleSpec, TableBorders, TextKind, VerticalAlign,
};

/// A select shows a scrolling window instead of the whole list. Eight options
/// fits the settings dialogs comfortably and still makes it obvious that there
/// is more than the current value.
const SELECT_VISIBLE_OPTIONS: usize = 8;

thread_local! {
    /// Rendered content buffers for local scroll containers, reused across
    /// frames. Only the visible viewport slice is reset before each draw.
    static SCROLL_BUFFERS: RefCell<HashMap<String, Buffer>> = RefCell::new(HashMap::new());
    /// Memoization for element heights. Layout passes measure the same
    /// elements repeatedly (natural height, positioning, metadata, painting).
    static HEIGHT_CACHE: RefCell<Option<HashMap<(usize, u16), u16>>> = const { RefCell::new(None) };
    /// Set when the current draw measured filtered/cloned elements, whose
    /// addresses must not persist into later frames.
    static HEIGHT_CACHE_DISCARD: Cell<bool> = const { Cell::new(false) };
}

fn clear_height_cache() {
    HEIGHT_CACHE_DISCARD.with(|discard| discard.set(true));
    HEIGHT_CACHE.with(|cache| {
        if let Some(entries) = cache.borrow_mut().as_mut() {
            entries.clear();
        }
    });
}

fn select_limit(max_items: Option<u16>) -> usize {
    max_items.unwrap_or(SELECT_VISIBLE_OPTIONS as u16).max(1) as usize
}
/// Default maximum number of visible rows in a `table` element.
const TABLE_VISIBLE_ROWS: usize = 10;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let cache = std::mem::take(&mut app.height_cache);
    HEIGHT_CACHE.with(|slot| {
        *slot.borrow_mut() = Some(cache);
    });
    HEIGHT_CACHE_DISCARD.with(|discard| discard.set(false));
    draw_inner(frame, app);
    let cache = HEIGHT_CACHE.with(|slot| slot.borrow_mut().take().unwrap_or_default());
    app.height_cache = if HEIGHT_CACHE_DISCARD.with(Cell::get) {
        HashMap::new()
    } else {
        cache
    };
}

fn draw_inner(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let theme = app.dialog.theme.clone();
    frame.buffer_mut().set_style(area, theme.base());
    if app
        .dialog
        .children
        .iter()
        .any(|element| matches!(element, Element::Layout { .. }))
    {
        draw_boundless(frame, app);
        return;
    }

    let fullscreen = app.dialog.fullscreen;
    let framed = !fullscreen && app.dialog.border != BorderStyle::None;
    let width = if fullscreen {
        area.width
    } else {
        dialog_width(app, area.width)
    };
    let padding = app.dialog.padding;
    let frame_width = if !framed {
        0
    } else if app.dialog.border == BorderStyle::Left {
        1
    } else {
        2
    };
    let frame_height = if framed && app.dialog.border != BorderStyle::Left {
        2
    } else {
        0
    };
    let mut content_width = width
        .saturating_sub(frame_width)
        .saturating_sub(padding.saturating_mul(2))
        .max(1);
    let scrollbar_gutter = app.dialog.scrollbar && content_width > 1;
    if scrollbar_gutter {
        content_width -= 1;
    }
    let mut prefiltered_options = HashMap::new();
    let visible = visible_elements(&app.dialog.children, app, content_width);
    let filtered = apply_text_filters(&visible, app, &mut prefiltered_options);
    let filtered_children = apply_select_searches(&filtered, app, &mut prefiltered_options);
    let sync_needed = app.filter_sync_needed(&prefiltered_options);
    if !matches!(&visible, Cow::Borrowed(_))
        || !matches!(&filtered, Cow::Borrowed(_))
        || !matches!(&filtered_children, Cow::Borrowed(_))
        || sync_needed
    {
        clear_height_cache();
    }
    let synced_children;
    let filtered_children: &[Element] = if sync_needed {
        synced_children = filtered_children.into_owned();
        app.sync_filtered_selections(&prefiltered_options);
        &synced_children
    } else {
        &filtered_children
    };

    // Top-level footers are pinned to the terminal edges outside the dialog
    // card, just like in boundless mode. Other children stay in the card.
    let mut top_footers: Vec<&Element> = Vec::new();
    let mut bottom_footers: Vec<&Element> = Vec::new();
    let mut visible_children = Vec::new();
    for child in filtered_children.iter() {
        match child {
            Element::Footer { position, .. } => match position {
                crate::model::FooterPosition::Top => top_footers.push(child),
                crate::model::FooterPosition::Bottom => bottom_footers.push(child),
            },
            other => visible_children.push(other.clone()),
        }
    }
    let top_height: u16 = top_footers
        .iter()
        .map(|footer| element_height(footer, area.width))
        .fold(0_u16, u16::saturating_add);
    let bottom_height: u16 = bottom_footers
        .iter()
        .map(|footer| element_height(footer, area.width))
        .fold(0_u16, u16::saturating_add);
    let canvas = Rect::new(
        area.x,
        area.y.saturating_add(top_height),
        area.width,
        area.height
            .saturating_sub(top_height)
            .saturating_sub(bottom_height),
    );

    let natural_height = children_height(
        &visible_children,
        content_width,
        Direction::Column,
        app.dialog.gap,
    );
    let footer_buttons =
        first_inline_button_index(&app.dialog.children).unwrap_or(app.dialog.buttons.len());
    let footer_height = if footer_buttons == 0 { 0 } else { 2 };
    let desired_height = natural_height
        .saturating_add(frame_height)
        .saturating_add(padding.saturating_mul(2))
        .saturating_add(footer_height);
    let max_height = if fullscreen || !framed {
        canvas.height.max(1)
    } else {
        canvas.height.saturating_sub(2).max(1)
    };
    let height = if fullscreen {
        canvas.height
    } else {
        desired_height
            .min(max_height)
            .max(5.min(canvas.height))
            .min(canvas.height)
    };
    let dialog_area = if fullscreen {
        canvas
    } else {
        center_rect_within(area, canvas, width, height)
    };

    let inner = if !framed {
        frame.buffer_mut().set_style(dialog_area, theme.base());
        Clear.render(dialog_area, frame.buffer_mut());
        dialog_area
    } else {
        let sides = match app.dialog.border {
            BorderStyle::Left => Borders::LEFT,
            _ => Borders::ALL,
        };
        let mut block = Block::default()
            .borders(sides)
            .border_set(app.dialog.border.as_border_set())
            .border_style(theme.border())
            .style(theme.base());
        if !app.dialog.title.is_empty() {
            block = block.title(Line::from(Span::styled(
                format!(" {} ", app.dialog.title),
                theme.title(),
            )));
        }
        let inner = block.inner(dialog_area);
        Clear.render(dialog_area, frame.buffer_mut());
        block.render(dialog_area, frame.buffer_mut());
        inner
    };
    let inner = inner.inner(Margin {
        horizontal: padding,
        vertical: padding,
    });
    let footer_height = if footer_buttons == 0 { 0 } else { 2 };
    let content_height = inner.height.saturating_sub(footer_height);
    let content_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: content_height,
    };
    let footer_area = Rect {
        x: inner.x,
        y: inner.y.saturating_add(content_height).saturating_add(1),
        width: inner.width,
        height: 1,
    };

    let buffer_height = natural_height.max(content_height).max(1);
    let mut content_buffer = Buffer::empty(Rect::new(0, 0, content_width, buffer_height));
    content_buffer.set_style(content_buffer.area, theme.base());

    let focused_control = app.focused_control().map(str::to_owned);
    let frame_area = frame.area();
    let mut context = RenderContext {
        app,
        focused_control: focused_control.as_deref(),
        focus_rects: HashMap::new(),
        mouse_regions: Vec::new(),
        visible_options: prefiltered_options,
        menu_anchor: None,
        menu_anchor_screen: false,
        scroll_targets: HashMap::new(),
        scroll_containers: HashMap::new(),
        current_scroll_parent: None,
        inherited_base: theme.base(),
        clip: None,
    };
    render_children(
        &mut context,
        &visible_children,
        Rect::new(0, 0, content_width, buffer_height),
        Direction::Column,
        app.dialog.gap,
        &mut content_buffer,
    );

    let focus_rect = focused_control
        .as_deref()
        .and_then(|id| context.focus_rects.get(id).copied());
    let replacement_focus = if focused_control
        .as_deref()
        .is_some_and(|id| !context.focus_rects.contains_key(id))
    {
        app.focusables.iter().position(|target| match target {
            crate::app::FocusTarget::Control(id) => {
                context.focus_rects.contains_key(id)
                    && context.app.control_visible(id)
                    && context.app.control_enabled(id)
            }
            crate::app::FocusTarget::Button(_) => true,
        })
    } else {
        None
    };
    let scroll = if app.manual_scroll {
        app.scroll
    } else {
        focus_rect.map_or(app.scroll, |rect| {
            let mut scroll = app.scroll;
            if rect.y < scroll {
                scroll = rect.y;
            }
            if rect.bottom() > scroll.saturating_add(content_height) {
                scroll = rect.bottom().saturating_sub(content_height);
            }
            scroll
        })
    };
    let max_scroll = natural_height.saturating_sub(content_height);
    let final_scroll = scroll.min(max_scroll);

    if content_height > 0 {
        let view_height = content_height.min(content_buffer.area.height);
        let view_width = content_area.width.min(content_buffer.area.width);
        for row in 0..view_height {
            let source_y = final_scroll.saturating_add(row);
            if source_y >= content_buffer.area.height {
                break;
            }
            for column in 0..view_width {
                let cell = content_buffer[(column, source_y)].clone();
                frame.buffer_mut()[(content_area.x + column, content_area.y + row)] = cell;
            }
        }
        if scrollbar_gutter {
            let gutter = Rect::new(
                content_area.x.saturating_add(content_width),
                content_area.y,
                1,
                content_height,
            );
            frame.buffer_mut().set_style(gutter, theme.base());
            if max_scroll > 0 {
                draw_scrollbar(
                    frame.buffer_mut(),
                    gutter,
                    final_scroll,
                    natural_height,
                    theme.muted(),
                    theme.accent(),
                );
            }
        }
    }

    let content_mouse_regions = context.mouse_regions.len();
    render_pinned_footers(
        &mut context,
        area,
        &top_footers,
        &bottom_footers,
        frame.buffer_mut(),
    );

    let visible_options = std::mem::take(&mut context.visible_options);
    let mut mouse_regions = std::mem::take(&mut context.mouse_regions);
    let focus_rects = std::mem::take(&mut context.focus_rects);
    let scroll_targets = std::mem::take(&mut context.scroll_targets);
    let scroll_containers = std::mem::take(&mut context.scroll_containers);
    let menu_anchor = context.menu_anchor;
    let menu_anchor_screen = context.menu_anchor_screen;
    drop(context);
    if let Some(position) = replacement_focus {
        app.focus = position;
    }
    app.visible_options = visible_options;
    app.focus_rects = focus_rects;
    app.scroll_targets = scroll_targets;
    app.scroll_containers = scroll_containers;
    app.content_height = content_height;
    app.scroll = final_scroll;
    let mapped_footer_regions =
        mouse_regions.split_off(content_mouse_regions.min(mouse_regions.len()));
    let mut mapped_content_regions: Vec<MouseRegion> = mouse_regions
        .into_iter()
        .filter_map(|mut region| {
            let top =
                i32::from(content_area.y) + i32::from(region.area.y) - i32::from(final_scroll);
            let bottom = top + i32::from(region.area.height);
            let clipped_top = top.max(i32::from(content_area.y));
            let clipped_bottom = bottom.min(i32::from(content_area.bottom()));
            if clipped_top >= clipped_bottom {
                return None;
            }
            region.area = Rect::new(
                content_area.x.saturating_add(region.area.x),
                clipped_top as u16,
                region.area.width.min(content_area.width),
                (clipped_bottom - clipped_top) as u16,
            );
            Some(region)
        })
        .collect();
    mapped_content_regions.extend(mapped_footer_regions);
    let mut mouse_regions = mapped_content_regions;

    if let Some(error) = &app.validation_error
        && content_area.height > 0
    {
        let row = Rect::new(
            content_area.x,
            content_area.bottom().saturating_sub(1),
            content_area.width,
            1,
        );
        let style = Style::default()
            .fg(theme.error.0)
            .add_modifier(Modifier::BOLD);
        frame.buffer_mut().set_style(row, style);
        frame.buffer_mut().set_stringn(
            row.x,
            row.y,
            format!("! {error}"),
            row.width as usize,
            style,
        );
    }

    if let Some(anchor) = menu_anchor
        && let Some(open) = app.menu.clone()
    {
        let frame_anchor = if menu_anchor_screen {
            Some(anchor)
        } else {
            let top = i32::from(content_area.y) + i32::from(anchor.y) - i32::from(final_scroll);
            let clipped_top = top.max(i32::from(content_area.y));
            if top < i32::from(content_area.bottom()) {
                Some(Rect::new(
                    content_area.x.saturating_add(anchor.x),
                    clipped_top as u16,
                    anchor.width.min(content_area.width),
                    (i32::from(content_area.bottom()) - clipped_top)
                        .min(i32::from(anchor.height))
                        .max(1) as u16,
                ))
            } else {
                None
            }
        };
        if let Some(frame_anchor) = frame_anchor {
            draw_button_menu(
                frame.buffer_mut(),
                frame_area,
                frame_anchor,
                app,
                &open,
                &mut mouse_regions,
            );
        }
    }

    if footer_buttons > 0 {
        draw_buttons(
            frame.buffer_mut(),
            frame_area,
            footer_area,
            app,
            focused_control.is_none(),
            &mut mouse_regions,
        );
    }
    draw_dropdown_popup(frame, app, &mut mouse_regions);
    app.mouse_regions = mouse_regions;
}

fn first_inline_button_index(children: &[Element]) -> Option<usize> {
    fn walk(children: &[Element], first: &mut Option<usize>) {
        for element in children {
            match element {
                Element::Layout {
                    button_indices,
                    children,
                    ..
                }
                | Element::Footer {
                    button_indices,
                    children,
                    ..
                } => {
                    if let Some(&index) = button_indices.first() {
                        *first = Some(first.map_or(index, |current| current.min(index)));
                    }
                    walk(children, first);
                }
                _ => {
                    if let Some(children) = element.children() {
                        walk(children, first);
                    }
                }
            }
        }
    }
    let mut first = None;
    walk(children, &mut first);
    first
}

fn render_pinned_footers(
    context: &mut RenderContext<'_>,
    area: Rect,
    top_footers: &[&Element],
    bottom_footers: &[&Element],
    buffer: &mut Buffer,
) {
    let mut top_y = area.y;
    for footer in top_footers {
        let footer = *footer;
        let height = element_height(footer, area.width);
        if height == 0 {
            continue;
        }
        let height = height.min(area.bottom().saturating_sub(top_y));
        if height == 0 {
            break;
        }
        let rect = Rect::new(area.x, top_y, area.width, height);
        render_element(context, footer, rect, buffer);
        top_y = top_y.saturating_add(height);
    }
    let mut bottom_edge = area.bottom();
    for footer in bottom_footers.iter().rev() {
        let footer = *footer;
        let height = element_height(footer, area.width);
        if height == 0 {
            continue;
        }
        let height = height.min(bottom_edge.saturating_sub(area.y));
        if height == 0 {
            break;
        }
        let y = bottom_edge.saturating_sub(height);
        let rect = Rect::new(area.x, y, area.width, height);
        render_element(context, footer, rect, buffer);
        bottom_edge = y;
    }
}

fn draw_boundless(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let base_style = app.dialog.theme.base();
    let error_color = app.dialog.theme.error.0;
    {
        let buffer = frame.buffer_mut();
        buffer.set_style(area, base_style);
    }
    Clear.render(area, frame.buffer_mut());

    let mut prefiltered_options = HashMap::new();
    let visible = visible_elements(&app.dialog.children, app, area.width);
    let filtered = apply_text_filters(&visible, app, &mut prefiltered_options);
    let visible_children = apply_select_searches(&filtered, app, &mut prefiltered_options);
    let sync_needed = app.filter_sync_needed(&prefiltered_options);
    if !matches!(&visible, Cow::Borrowed(_))
        || !matches!(&filtered, Cow::Borrowed(_))
        || !matches!(&visible_children, Cow::Borrowed(_))
        || sync_needed
    {
        clear_height_cache();
    }
    let synced_children;
    let visible_children: &[Element] = if sync_needed {
        synced_children = visible_children.into_owned();
        app.sync_filtered_selections(&prefiltered_options);
        &synced_children
    } else {
        &visible_children
    };

    let mut top_footers: Vec<&Element> = Vec::new();
    let mut bottom_footers: Vec<&Element> = Vec::new();
    let mut flow = Vec::new();
    let mut layouts: Vec<&Element> = Vec::new();
    for child in visible_children.iter() {
        match child {
            Element::Footer { position, .. } => match position {
                crate::model::FooterPosition::Top => top_footers.push(child),
                crate::model::FooterPosition::Bottom => bottom_footers.push(child),
            },
            Element::Layout { .. } => layouts.push(child),
            other => flow.push(other.clone()),
        }
    }
    let top_height: u16 = top_footers
        .iter()
        .map(|footer| element_height(footer, area.width))
        .fold(0_u16, u16::saturating_add);
    let bottom_height: u16 = bottom_footers
        .iter()
        .map(|footer| element_height(footer, area.width))
        .fold(0_u16, u16::saturating_add);
    let canvas = Rect::new(
        area.x,
        area.y.saturating_add(top_height),
        area.width,
        area.height
            .saturating_sub(top_height)
            .saturating_sub(bottom_height),
    );

    // Resolve layout rectangles relative to the scrollable canvas.
    let mut layout_rects: Vec<(usize, Rect)> = Vec::new();
    let mut content_bottom =
        children_height(&flow, canvas.width, Direction::Column, app.dialog.gap);
    for (index, layout) in layouts.iter().enumerate() {
        let Element::Layout {
            x,
            y,
            width,
            height,
            align,
            justify,
            overflow,
            ..
        } = layout
        else {
            continue;
        };
        if canvas.width == 0 {
            break;
        }
        let resolved_width = width
            .map(|value| value.resolve(canvas.width))
            .unwrap_or(canvas.width)
            .clamp(1, canvas.width);
        let resolved_height = match height {
            Some(value) => value.resolve(canvas.height).clamp(1, canvas.height),
            None => {
                let natural = layout_natural_height(layout, resolved_width).max(1);
                if *overflow == crate::model::Overflow::Scroll {
                    natural.min(canvas.height).max(1)
                } else {
                    natural
                }
            }
        };
        let resolved_x = match x {
            Some(value) => value.resolve(canvas.width),
            None => match align {
                Align::Center => {
                    let ideal = area.x + area.width.saturating_sub(resolved_width) / 2;
                    let max_x = canvas.right().saturating_sub(resolved_width);
                    ideal.clamp(canvas.x, max_x).saturating_sub(canvas.x)
                }
                Align::Right => canvas.width.saturating_sub(resolved_width),
                Align::Left => 0,
            },
        }
        .min(canvas.width.saturating_sub(resolved_width));
        let resolved_y = match y {
            Some(value) => value.resolve(canvas.height),
            None => match justify {
                Justify::Center => {
                    if resolved_height <= canvas.height {
                        let ideal = area.y + area.height.saturating_sub(resolved_height) / 2;
                        let max_y = canvas.bottom().saturating_sub(resolved_height);
                        ideal.clamp(canvas.y, max_y).saturating_sub(canvas.y)
                    } else {
                        0
                    }
                }
                Justify::End => canvas.height.saturating_sub(resolved_height),
                _ => 0,
            },
        };
        let bottom = resolved_y.saturating_add(resolved_height);
        content_bottom = content_bottom.max(bottom);
        layout_rects.push((
            index,
            Rect::new(resolved_x, resolved_y, resolved_width, resolved_height),
        ));
    }
    let content_height = content_bottom.max(canvas.height).max(1);
    let mut content_buffer = Buffer::empty(Rect::new(0, 0, canvas.width.max(1), content_height));
    content_buffer.set_style(content_buffer.area, base_style);

    let focused_control = app.focused_control().map(str::to_owned);
    let mut context = RenderContext {
        app,
        focused_control: focused_control.as_deref(),
        focus_rects: HashMap::new(),
        mouse_regions: Vec::new(),
        visible_options: prefiltered_options,
        menu_anchor: None,
        menu_anchor_screen: false,
        scroll_targets: HashMap::new(),
        scroll_containers: HashMap::new(),
        current_scroll_parent: None,
        inherited_base: base_style,
        clip: None,
    };
    if !flow.is_empty() && canvas.width > 0 && canvas.height > 0 {
        render_children(
            &mut context,
            &flow,
            Rect::new(0, 0, canvas.width, content_height),
            Direction::Column,
            app.dialog.gap,
            &mut content_buffer,
        );
    }
    for (index, rect) in &layout_rects {
        if *index >= layouts.len() || rect.width == 0 || rect.height == 0 {
            continue;
        }
        render_element(&mut context, layouts[*index], *rect, &mut content_buffer);
    }
    let content_mouse_regions = context.mouse_regions.len();

    // Footers stay pinned to the top/bottom edges of the terminal.
    render_pinned_footers(
        &mut context,
        area,
        &top_footers,
        &bottom_footers,
        frame.buffer_mut(),
    );

    let focus_rect = focused_control
        .as_deref()
        .and_then(|id| context.focus_rects.get(id).copied());
    let replacement_focus = if focused_control
        .as_deref()
        .is_some_and(|id| !context.focus_rects.contains_key(id))
    {
        app.focusables.iter().position(|target| match target {
            crate::app::FocusTarget::Control(id) => {
                context.focus_rects.contains_key(id)
                    && context.app.control_visible(id)
                    && context.app.control_enabled(id)
            }
            crate::app::FocusTarget::Button(_) => true,
        })
    } else {
        None
    };
    let scroll = if app.manual_scroll {
        app.scroll
    } else {
        focus_rect.map_or(app.scroll, |rect| {
            let mut scroll = app.scroll;
            if rect.y < scroll {
                scroll = rect.y;
            }
            if rect.bottom() > scroll.saturating_add(canvas.height) {
                scroll = rect.bottom().saturating_sub(canvas.height);
            }
            scroll
        })
    };
    let max_scroll = content_height.saturating_sub(canvas.height);
    let scroll = scroll.min(max_scroll);
    let visible_options = std::mem::take(&mut context.visible_options);
    let mut mouse_regions = std::mem::take(&mut context.mouse_regions);
    let focus_rects = std::mem::take(&mut context.focus_rects);
    let scroll_targets = std::mem::take(&mut context.scroll_targets);
    let scroll_containers = std::mem::take(&mut context.scroll_containers);
    let menu_anchor = context.menu_anchor;
    let menu_anchor_screen = context.menu_anchor_screen;
    drop(context);
    if let Some(position) = replacement_focus {
        app.focus = position;
    }
    app.visible_options = visible_options;
    app.focus_rects = focus_rects;
    app.scroll_targets = scroll_targets;
    app.scroll_containers = scroll_containers;
    app.content_height = canvas.height;
    app.scroll = scroll;

    let mut footer_mouse_regions =
        mouse_regions.split_off(content_mouse_regions.min(mouse_regions.len()));
    let mut mapped_regions: Vec<MouseRegion> = mouse_regions
        .into_iter()
        .filter_map(|mut region| {
            let top = i32::from(canvas.y) + i32::from(region.area.y) - i32::from(scroll);
            let bottom = top + i32::from(region.area.height);
            let clipped_top = top.max(i32::from(canvas.y));
            let clipped_bottom = bottom.min(i32::from(canvas.bottom()));
            let left = i32::from(canvas.x) + i32::from(region.area.x);
            let right = left + i32::from(region.area.width);
            let clipped_left = left.max(i32::from(canvas.x));
            let clipped_right = right.min(i32::from(canvas.right()));
            if clipped_top >= clipped_bottom || clipped_left >= clipped_right {
                return None;
            }
            region.area = Rect::new(
                clipped_left as u16,
                clipped_top as u16,
                (clipped_right - clipped_left) as u16,
                (clipped_bottom - clipped_top) as u16,
            );
            Some(region)
        })
        .collect();
    mapped_regions.append(&mut footer_mouse_regions);
    let mut mouse_regions = mapped_regions;

    if canvas.height > 0 {
        let view_height = canvas.height.min(content_buffer.area.height);
        let view_width = canvas.width.min(content_buffer.area.width);
        for row in 0..view_height {
            let source_y = scroll.saturating_add(row);
            if source_y >= content_buffer.area.height {
                break;
            }
            for column in 0..view_width {
                let cell = content_buffer[(column, source_y)].clone();
                frame.buffer_mut()[(canvas.x + column, canvas.y + row)] = cell;
            }
        }
        if app.dialog.scrollbar && content_height > canvas.height {
            let track_style = app.dialog.theme.muted();
            let thumb_style = app.dialog.theme.accent();
            draw_scrollbar(
                frame.buffer_mut(),
                Rect::new(
                    canvas.x.saturating_add(canvas.width.saturating_sub(1)),
                    canvas.y,
                    1,
                    canvas.height,
                ),
                scroll,
                content_height,
                track_style,
                thumb_style,
            );
        }
    }

    if let Some(anchor) = menu_anchor
        && let Some(open) = app.menu.clone()
    {
        let frame_anchor = if menu_anchor_screen {
            Some(anchor)
        } else {
            let top = i32::from(canvas.y) + i32::from(anchor.y) - i32::from(scroll);
            let clipped_top = top.max(i32::from(canvas.y));
            if top < i32::from(canvas.bottom()) {
                Some(Rect::new(
                    canvas.x.saturating_add(anchor.x),
                    clipped_top as u16,
                    anchor.width.min(canvas.width),
                    (i32::from(canvas.bottom()) - clipped_top)
                        .min(i32::from(anchor.height))
                        .max(1) as u16,
                ))
            } else {
                None
            }
        };
        if let Some(frame_anchor) = frame_anchor {
            draw_button_menu(
                frame.buffer_mut(),
                area,
                frame_anchor,
                app,
                &open,
                &mut mouse_regions,
            );
        }
    }

    if let Some(error) = &app.validation_error
        && canvas.height > 0
    {
        let row = Rect::new(canvas.x, canvas.bottom().saturating_sub(1), canvas.width, 1);
        let style = Style::default()
            .fg(error_color)
            .add_modifier(Modifier::BOLD);
        let buffer = frame.buffer_mut();
        buffer.set_style(row, style);
        buffer.set_stringn(
            row.x,
            row.y,
            format!("! {error}"),
            row.width as usize,
            style,
        );
    }

    let footer_buttons =
        first_inline_button_index(&app.dialog.children).unwrap_or(app.dialog.buttons.len());
    if footer_buttons > 0 && canvas.height > 0 {
        let row = Rect::new(canvas.x, canvas.bottom().saturating_sub(1), canvas.width, 1);
        draw_buttons(
            frame.buffer_mut(),
            area,
            row,
            app,
            focused_control.is_none(),
            &mut mouse_regions,
        );
    }
    draw_dropdown_popup(frame, app, &mut mouse_regions);
    app.mouse_regions = mouse_regions;
}

fn draw_dropdown_popup(frame: &mut Frame, app: &mut App, mouse_regions: &mut Vec<MouseRegion>) {
    let Some(id) = app.dropdown.clone() else {
        return;
    };
    let Some(element) = App::find_select_element(&app.dialog.children, &id).cloned() else {
        return;
    };
    let Element::Select {
        label: _,
        options,
        search,
        max_items,
        ..
    } = &element
    else {
        return;
    };
    let query = match app.state(&format!("__ratl_search_{id}")) {
        Some(ControlState::Text { value, .. }) => value.clone(),
        _ => String::new(),
    };
    let mut kept: Vec<usize> = (0..options.len()).collect();
    let mut popup = if !query.trim().is_empty() && *search != crate::model::SearchMode::None {
        let mut filtered_visible = HashMap::new();
        let filtered = filter_search_element(&element, &[query], *search, &mut filtered_visible)
            .unwrap_or_else(|| empty_filter_shell(&element));
        kept = filtered_visible.remove(&id).unwrap_or_default();
        filtered
    } else {
        element.clone()
    };
    let limit = select_limit(*max_items).min(kept.len());
    let Element::Select {
        dropdown,
        search: popup_search,
        label: popup_label,
        options,
        ..
    } = &mut popup
    else {
        return;
    };
    // The collapsed field already acts as the search box; the popup only
    // contains option rows, and never repeats the field's label or search bar.
    *dropdown = false;
    *popup_search = crate::model::SearchMode::None;
    *popup_label = None;
    options.truncate(limit);
    kept.truncate(limit);

    let screen = frame.area();
    let theme = &app.dialog.theme;
    let search_id = format!("__ratl_search_{id}");
    let anchor = app
        .mouse_regions
        .iter()
        .find(|region| {
            matches!(&region.target, MouseTarget::Control(control) if control == &id || control == &search_id)
        })
        .map(|region| region.area)
        .unwrap_or(screen);
    let width = anchor
        .width
        .max(24.min(screen.width))
        .min(screen.width.saturating_sub(2).max(1));
    let inner_width = width.saturating_sub(2).max(1);
    let needed = children_height(
        std::slice::from_ref(&popup),
        inner_width,
        Direction::Column,
        0,
    )
    .saturating_add(2);
    let height = needed.min(screen.height).max(3.min(screen.height));
    let x = anchor
        .x
        .min(screen.right().saturating_sub(width).max(screen.x));
    let y = if anchor.bottom().saturating_add(height) <= screen.bottom() {
        anchor.bottom()
    } else {
        anchor.y.saturating_sub(height).max(screen.y)
    };
    let popup_area = Rect::new(x, y, width, height);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(BorderStyle::Rounded.as_border_set())
        .border_style(theme.border())
        .style(theme.base());
    let local_area = Rect::new(0, 0, width, height);
    let inner = block.inner(local_area);
    let mut popup_buffer = Buffer::empty(local_area);
    Clear.render(popup_area, frame.buffer_mut());
    block.render(local_area, &mut popup_buffer);

    let focused = app.focused_control().map(str::to_owned);
    let mut popup_ctx = RenderContext {
        app,
        focused_control: focused.as_deref(),
        focus_rects: HashMap::new(),
        mouse_regions: Vec::new(),
        visible_options: HashMap::from([(id.clone(), kept)]),
        menu_anchor: None,
        menu_anchor_screen: false,
        scroll_targets: HashMap::new(),
        scroll_containers: HashMap::new(),
        current_scroll_parent: None,
        inherited_base: app.dialog.theme.base(),
        clip: None,
    };
    render_children(
        &mut popup_ctx,
        std::slice::from_ref(&popup),
        inner,
        Direction::Column,
        0,
        &mut popup_buffer,
    );
    for row in 0..popup_area.height {
        for column in 0..popup_area.width {
            frame.buffer_mut()[(x + column, y + row)] = popup_buffer[(column, row)].clone();
        }
    }
    let RenderContext {
        visible_options,
        mouse_regions: popup_mouse_regions,
        ..
    } = popup_ctx;
    drop(focused);
    app.visible_options.extend(visible_options);
    for mut region in popup_mouse_regions {
        region.area = Rect::new(
            popup_area
                .x
                .saturating_add(inner.x)
                .saturating_add(region.area.x),
            popup_area
                .y
                .saturating_add(inner.y)
                .saturating_add(region.area.y),
            region.area.width.min(inner.width),
            region.area.height.min(inner.height),
        );
        mouse_regions.push(region);
    }
}

fn visible_elements<'a>(elements: &'a [Element], app: &App, width: u16) -> Cow<'a, [Element]> {
    if !needs_visibility_filter(elements, app) {
        return Cow::Borrowed(elements);
    }
    let mut result = Vec::new();
    for element in elements {
        match element {
            Element::Box {
                meta,
                visibility,
                children,
                ..
            } => {
                let condition_visible = meta
                    .visible_when
                    .as_deref()
                    .is_none_or(|condition| app.condition_matches(condition));
                if *visibility == crate::model::Visibility::Collapsed
                    || (!condition_visible && *visibility != crate::model::Visibility::Hidden)
                {
                    continue;
                }
                if *visibility == crate::model::Visibility::Hidden || !condition_visible {
                    result.push(Element::Spacer {
                        height: element_height(element, width),
                        width: None,
                        flex: 0,
                    });
                    continue;
                }
                let mut cloned = element.clone();
                if let Element::Box {
                    children: cloned_children,
                    ..
                } = &mut cloned
                {
                    *cloned_children = visible_elements(children, app, width).into_owned();
                }
                result.push(cloned);
            }
            Element::Row { children, .. }
            | Element::Column { children, .. }
            | Element::Grid { children, .. } => {
                let mut cloned = element.clone();
                match &mut cloned {
                    Element::Row {
                        children: cloned_children,
                        ..
                    }
                    | Element::Column {
                        children: cloned_children,
                        ..
                    }
                    | Element::Grid {
                        children: cloned_children,
                        ..
                    } => *cloned_children = visible_elements(children, app, width).into_owned(),
                    _ => unreachable!(),
                }
                result.push(cloned);
            }
            Element::Text { meta, .. }
            | Element::Checkbox { meta, .. }
            | Element::Radio { meta, .. }
            | Element::Select { meta, .. }
            | Element::Table { meta, .. }
            | Element::Slider { meta, .. } => {
                if meta
                    .visible_when
                    .as_deref()
                    .is_none_or(|condition| app.condition_matches(condition))
                {
                    let mut cloned = element.clone();
                    if let Element::Text {
                        id,
                        kind: TextKind::Date,
                        rows,
                        ..
                    } = &mut cloned
                    {
                        *rows = if app.open_date.as_deref() == Some(id.as_str()) {
                            8
                        } else {
                            1
                        };
                    }
                    result.push(cloned);
                }
            }
            Element::Number { visible_when, .. } => {
                if visible_when
                    .as_deref()
                    .is_none_or(|condition| app.condition_matches(condition))
                {
                    result.push(element.clone());
                }
            }
            Element::Layout { meta, children, .. } => {
                if meta
                    .visible_when
                    .as_deref()
                    .is_none_or(|condition| app.condition_matches(condition))
                {
                    let mut cloned = element.clone();
                    if let Element::Layout {
                        children: cloned_children,
                        ..
                    } = &mut cloned
                    {
                        *cloned_children = visible_elements(children, app, width).into_owned();
                    }
                    result.push(cloned);
                }
            }
            Element::Footer { children, .. } => {
                let mut cloned = element.clone();
                if let Element::Footer {
                    children: cloned_children,
                    ..
                } = &mut cloned
                {
                    *cloned_children = visible_elements(children, app, width).into_owned();
                }
                result.push(cloned);
            }
            _ => result.push(element.clone()),
        }
    }
    Cow::Owned(result)
}

fn needs_visibility_filter(elements: &[Element], app: &App) -> bool {
    for element in elements {
        match element {
            Element::Box {
                meta,
                visibility,
                children,
                ..
            } => {
                if *visibility != crate::model::Visibility::Visible
                    || meta
                        .visible_when
                        .as_deref()
                        .is_some_and(|condition| !app.condition_matches(condition))
                    || needs_visibility_filter(children, app)
                {
                    return true;
                }
            }
            Element::Layout { meta, children, .. } => {
                if meta
                    .visible_when
                    .as_deref()
                    .is_some_and(|condition| !app.condition_matches(condition))
                    || needs_visibility_filter(children, app)
                {
                    return true;
                }
            }
            Element::Row { children, .. }
            | Element::Column { children, .. }
            | Element::Grid { children, .. }
            | Element::Footer { children, .. } => {
                if needs_visibility_filter(children, app) {
                    return true;
                }
            }
            Element::Text {
                id,
                kind: TextKind::Date,
                rows,
                meta,
                ..
            } => {
                let wanted = if app.open_date.as_deref() == Some(id.as_str()) {
                    8
                } else {
                    1
                };
                if *rows != wanted
                    || meta
                        .visible_when
                        .as_deref()
                        .is_some_and(|condition| !app.condition_matches(condition))
                {
                    return true;
                }
            }
            Element::Text { meta, .. }
            | Element::Checkbox { meta, .. }
            | Element::Radio { meta, .. }
            | Element::Select { meta, .. }
            | Element::Table { meta, .. }
            | Element::Slider { meta, .. } => {
                if meta
                    .visible_when
                    .as_deref()
                    .is_some_and(|condition| !app.condition_matches(condition))
                {
                    return true;
                }
            }
            Element::Number { visible_when, .. }
                if visible_when
                    .as_deref()
                    .is_some_and(|condition| !app.condition_matches(condition)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}
fn parse_date(value: &str) -> Option<(i32, i32, i32)> {
    let mut parts = value.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    (parts.next().is_none()
        && (1..=12).contains(&month)
        && (1..=crate::app::days_in_month(year, month)).contains(&day))
    .then_some((year, month, day))
}

fn parse_hex_rgb(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    Some((
        u8::from_str_radix(&hex[0..2], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[4..6], 16).ok()?,
    ))
}

fn weekday_sunday0(year: i32, month: i32, day: i32) -> u8 {
    let mut year = year;
    let offsets = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if month < 3 {
        year -= 1;
    }
    ((year + year / 4 - year / 100 + year / 400 + offsets[(month - 1) as usize] + day) % 7) as u8
}

fn dialog_width(app: &App, terminal_width: u16) -> u16 {
    let available = terminal_width.saturating_sub(2).max(1);
    let requested = app.dialog.width.resolve(available);
    requested
        .max(app.dialog.min_width)
        .min(app.dialog.max_width)
        .min(available)
        .max(10.min(available))
}

fn filter_search_children(
    children: &[Element],
    queries: &[String],
    mode: SearchMode,
    visible: &mut HashMap<String, Vec<usize>>,
) -> Vec<Element> {
    if queries.is_empty() || lower_queries(queries).is_empty() || mode == SearchMode::None {
        return children.to_vec();
    }
    children
        .iter()
        .filter_map(|child| filter_search_element(child, queries, mode, visible))
        .collect()
}

/// Keep only matching children. Choice controls filter their options instead
/// of disappearing as a whole, so a search box can narrow a long radio/select
/// list (settings categories, themes, ...) while the control stays usable.
fn filter_search_element(
    element: &Element,
    queries: &[String],
    mode: SearchMode,
    visible: &mut HashMap<String, Vec<usize>>,
) -> Option<Element> {
    match element {
        Element::Radio {
            id,
            label,
            options,
            selected,
            default,
            navigation,
            activation,
            exit_on_enter,
            start_unselected,
            style,
            meta,
        } => {
            let kept: Vec<usize> = options
                .iter()
                .enumerate()
                .filter(|(_, option)| option_matches_any(option, queries, mode))
                .map(|(index, _)| index)
                .collect();
            visible.insert(id.clone(), kept.clone());
            if kept.is_empty() {
                return None;
            }
            let filtered: Vec<_> = kept.iter().map(|&index| options[index].clone()).collect();
            let selected = if kept.contains(selected) {
                *selected
            } else {
                kept[0]
            };
            Some(Element::Radio {
                id: id.clone(),
                label: label.clone(),
                options: filtered,
                selected,
                default: *default,
                navigation: *navigation,
                activation: *activation,
                exit_on_enter: *exit_on_enter,
                start_unselected: *start_unselected,
                style: style.clone(),
                meta: meta.clone(),
            })
        }
        Element::Select {
            id,
            label,
            options,
            selected,
            default,
            navigation,
            search,
            dropdown,
            max_items,
            search_style,
            style,
            meta,
        } => {
            let kept: Vec<usize> = options
                .iter()
                .enumerate()
                .filter(|(_, option)| option_matches_any(option, queries, mode))
                .map(|(index, _)| index)
                .collect();
            visible.insert(id.clone(), kept.clone());
            if kept.is_empty() {
                return None;
            }
            let filtered: Vec<_> = kept.iter().map(|&index| options[index].clone()).collect();
            let selected = if kept.contains(selected) {
                *selected
            } else {
                kept[0]
            };
            Some(Element::Select {
                id: id.clone(),
                label: label.clone(),
                options: filtered,
                selected,
                default: *default,
                navigation: *navigation,
                search: *search,
                dropdown: *dropdown,
                max_items: *max_items,
                search_style: search_style.clone(),
                style: style.clone(),
                meta: meta.clone(),
            })
        }
        Element::Table {
            id,
            interactive,
            label,
            headers,
            rows,
            selected,
            default,
            height,
            align,
            navigation,
            border,
            borders,
            margin,
            padding,
            style,
            meta,
        } => {
            let kept: Vec<usize> = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    text_matches_any(&row.cells.join(" "), queries, mode)
                        || row
                            .value
                            .as_deref()
                            .is_some_and(|value| text_matches_any(value, queries, mode))
                })
                .map(|(index, _)| index)
                .collect();
            if kept.is_empty() {
                return None;
            }
            let filtered: Vec<_> = kept.iter().map(|&index| rows[index].clone()).collect();
            let selected = if kept.contains(selected) {
                kept.iter()
                    .position(|&index| index == *selected)
                    .unwrap_or(0)
            } else {
                0
            };
            visible.insert(id.clone(), kept);
            Some(Element::Table {
                id: id.clone(),
                interactive: *interactive,
                label: label.clone(),
                headers: headers.clone(),
                rows: filtered,
                selected,
                default: *default,
                height: *height,
                align: align.clone(),
                navigation: *navigation,
                border: *border,
                borders: *borders,
                margin: *margin,
                padding: *padding,
                style: style.clone(),
                meta: meta.clone(),
            })
        }
        Element::Box {
            id,
            title,
            search,
            search_style,
            direction,
            border,
            borders,
            border_style,
            border_color,
            width,
            flex,
            padding,
            gap,
            background,
            style,
            meta,
            height,
            overflow,
            visibility,
            children,
        } => {
            let filtered = filter_search_children(children, queries, mode, visible);
            if filtered.is_empty() {
                return None;
            }
            Some(Element::Box {
                id: id.clone(),
                title: title.clone(),
                search: *search,
                search_style: search_style.clone(),
                direction: *direction,
                border: *border,
                borders: *borders,
                border_style: *border_style,
                border_color: *border_color,
                width: *width,
                flex: *flex,
                padding: *padding,
                gap: *gap,
                background: *background,
                style: style.clone(),
                meta: meta.clone(),
                height: *height,
                overflow: *overflow,
                visibility: *visibility,
                children: filtered,
            })
        }
        Element::Row {
            gap,
            justify,
            align,
            wrap,
            children,
        } => {
            let filtered = filter_search_children(children, queries, mode, visible);
            if filtered.is_empty() {
                return None;
            }
            Some(Element::Row {
                gap: *gap,
                justify: *justify,
                align: *align,
                wrap: *wrap,
                children: filtered,
            })
        }
        Element::Column {
            gap,
            justify,
            align,
            children,
        } => {
            let filtered = filter_search_children(children, queries, mode, visible);
            if filtered.is_empty() {
                return None;
            }
            Some(Element::Column {
                gap: *gap,
                justify: *justify,
                align: *align,
                children: filtered,
            })
        }
        Element::Grid {
            columns,
            column_gap,
            row_gap,
            row_height,
            children,
        } => {
            let filtered = filter_search_children(children, queries, mode, visible);
            if filtered.is_empty() {
                return None;
            }
            Some(Element::Grid {
                columns: *columns,
                column_gap: *column_gap,
                row_gap: *row_gap,
                row_height: *row_height,
                children: filtered,
            })
        }
        Element::Layout { .. } | Element::Footer { .. } => {
            let filtered =
                filter_search_children(element.children().unwrap_or(&[]), queries, mode, visible);
            if filtered.is_empty() {
                return None;
            }
            let mut cloned = element.clone();
            if let Some(children) = cloned.children_mut() {
                *children = filtered;
            }
            Some(cloned)
        }
        _ => element_matches(element, queries, mode).then(|| element.clone()),
    }
}

/// Apply connected `text.filter = "<id>"` links across the element tree.
/// Multiple filter inputs targeting the same control are combined by taking
/// the first non-empty query (later inputs refine earlier ones).
fn apply_text_filters<'a>(
    elements: &'a [Element],
    app: &App,
    visible: &mut HashMap<String, Vec<usize>>,
) -> Cow<'a, [Element]> {
    let mut filters: Vec<(String, Vec<String>, SearchMode)> = Vec::new();
    collect_filter_inputs(elements, app, &mut filters);
    if !filters
        .iter()
        .any(|(_, queries, mode)| *mode != SearchMode::None && !lower_queries(queries).is_empty())
    {
        return Cow::Borrowed(elements);
    }
    let mut current = elements.to_vec();
    for (target, queries, mode) in filters {
        if lower_queries(&queries).is_empty() || mode == SearchMode::None {
            continue;
        }
        current = apply_one_filter(&current, &target, &queries, mode, visible);
    }
    Cow::Owned(current)
}
/// Apply each searchable select's own inline `__ratl_search_<id>` query to its
/// options, keeping the search input visible even when nothing matches.
fn apply_select_searches<'a>(
    elements: &'a [Element],
    app: &App,
    visible: &mut HashMap<String, Vec<usize>>,
) -> Cow<'a, [Element]> {
    if !has_active_select_search(elements, app) {
        return Cow::Borrowed(elements);
    }
    Cow::Owned(
        elements
            .iter()
            .map(|element| {
                let mut cloned = element.clone();
                if let Element::Select {
                    id,
                    search,
                    dropdown,
                    ..
                } = &cloned
                    && !*dropdown
                    && *search != SearchMode::None
                {
                    let query = match app.state(&format!("__ratl_search_{id}")) {
                        Some(ControlState::Text { value, .. }) => value.clone(),
                        _ => String::new(),
                    };
                    if !query.trim().is_empty() {
                        cloned = filter_search_element(&cloned, &[query], *search, visible)
                            .unwrap_or_else(|| empty_filter_shell(&cloned));
                    }
                }
                if let Some(children) = cloned.children_mut() {
                    *children = apply_select_searches(children, app, visible).into_owned();
                }
                cloned
            })
            .collect(),
    )
}

fn has_active_select_search(elements: &[Element], app: &App) -> bool {
    elements.iter().any(|element| {
        if let Element::Select {
            id,
            search,
            dropdown: false,
            ..
        } = element
            && *search != SearchMode::None
            && app
                .state(&format!("__ratl_search_{id}"))
                .is_some_and(|state| {
                    matches!(state, ControlState::Text { value, .. } if !value.trim().is_empty())
                })
        {
            return true;
        }
        element
            .children()
            .is_some_and(|children| has_active_select_search(children, app))
    })
}
fn collect_filter_inputs(
    elements: &[Element],
    app: &App,
    filters: &mut Vec<(String, Vec<String>, SearchMode)>,
) {
    for element in elements {
        if let Element::Text {
            id,
            filter: Some(target),
            filter_mode,
            ..
        } = element
        {
            let value = match app.state(id) {
                Some(ControlState::Text { value, .. }) => value.clone(),
                _ => String::new(),
            };
            let queries: Vec<String> = value
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
            filters.push((target.clone(), queries, *filter_mode));
        }
        if let Some(children) = element.children() {
            collect_filter_inputs(children, app, filters);
        }
    }
}

fn apply_one_filter(
    elements: &[Element],
    target: &str,
    queries: &[String],
    mode: SearchMode,
    visible: &mut HashMap<String, Vec<usize>>,
) -> Vec<Element> {
    elements
        .iter()
        .map(|element| {
            let id = match element {
                Element::Box { id, .. } | Element::Layout { id, .. } => id.clone(),
                _ => element.control_id().map(str::to_owned),
            };
            if id.as_deref() == Some(target) {
                return filter_search_element(element, queries, mode, visible)
                    .unwrap_or_else(|| empty_filter_shell(element));
            }
            let mut cloned = element.clone();
            if let Some(children) = cloned.children_mut() {
                *children = apply_one_filter(children, target, queries, mode, visible);
            }
            cloned
        })
        .collect()
}

fn empty_filter_shell(element: &Element) -> Element {
    match element {
        Element::Box { .. }
        | Element::Layout { .. }
        | Element::Footer { .. }
        | Element::Row { .. }
        | Element::Column { .. }
        | Element::Grid { .. } => {
            let mut cloned = element.clone();
            if let Some(children) = cloned.children_mut() {
                children.clear();
            }
            cloned
        }
        Element::Radio { .. } | Element::Select { .. } => {
            let mut cloned = element.clone();
            match &mut cloned {
                Element::Radio { options, .. } | Element::Select { options, .. } => options.clear(),
                _ => unreachable!(),
            }
            cloned
        }
        Element::Table { .. } => {
            let mut cloned = element.clone();
            if let Element::Table { rows, .. } = &mut cloned {
                rows.clear();
            }
            cloned
        }
        _ => element.clone(),
    }
}

fn lower_queries(queries: &[String]) -> Vec<String> {
    queries
        .iter()
        .map(|query| query.trim().to_lowercase())
        .filter(|query| !query.is_empty())
        .collect()
}

fn option_matches_any(
    option: &crate::model::ChoiceOptionDef,
    queries: &[String],
    mode: SearchMode,
) -> bool {
    let option = option.clone().into_option();
    text_matches_any(&option.label, queries, mode)
        || (option.value != option.label && text_matches_any(&option.value, queries, mode))
}

fn text_matches_any(field: &str, queries: &[String], mode: SearchMode) -> bool {
    let field = markup::strip_markup(field).to_lowercase();
    let queries = lower_queries(queries);
    queries
        .iter()
        .any(|needle| text_matches(&field, needle, mode))
}

fn text_matches(field: &str, needle: &str, mode: SearchMode) -> bool {
    let field = field.to_lowercase();
    match mode {
        SearchMode::None => true,
        SearchMode::Contains => field.contains(needle),
        SearchMode::Fuzzy => {
            let mut chars = field.chars();
            needle
                .chars()
                .all(|needle_char| chars.by_ref().any(|ch| ch == needle_char))
        }
    }
}

fn element_matches(element: &Element, queries: &[String], mode: SearchMode) -> bool {
    let mut fields = Vec::new();
    collect_search_text(element, &mut fields);
    fields
        .iter()
        .any(|field| text_matches_any(field, queries, mode))
}

fn collect_search_text(element: &Element, fields: &mut Vec<String>) {
    match element {
        Element::Label { text, .. } => fields.push(text.clone()),
        Element::Code { text, id, .. } => {
            fields.push(text.clone());
            fields.extend(id.iter().cloned());
        }
        Element::Table { headers, rows, .. } => {
            fields.extend(headers.iter().cloned());
            for row in rows {
                fields.push(row.cells.join(" "));
                if let Some(value) = &row.value {
                    fields.push(value.clone());
                }
            }
        }
        Element::Layout {
            id,
            title,
            children,
            ..
        }
        | Element::Box {
            id,
            title,
            children,
            ..
        } => {
            if let Some(title) = title {
                fields.push(title.clone());
            }
            if let Some(id) = id {
                fields.push(id.clone());
            }
            for child in children {
                collect_search_text(child, fields);
            }
        }
        Element::Footer { children, .. } => {
            for child in children {
                collect_search_text(child, fields);
            }
        }
        Element::Checkbox { id, label, .. } => {
            fields.push(id.clone());
            fields.push(label.clone());
        }
        Element::Radio {
            id, label, options, ..
        }
        | Element::Select {
            id, label, options, ..
        } => {
            fields.push(id.clone());
            if let Some(label) = label {
                fields.push(label.clone());
            }
            for option in options {
                fields.push(option.clone().into_option().label);
            }
        }
        Element::Text {
            id,
            label,
            placeholder,
            ..
        } => {
            fields.push(id.clone());
            if let Some(label) = label {
                fields.push(label.clone());
            }
            if let Some(placeholder) = placeholder {
                fields.push(placeholder.clone());
            }
        }
        Element::Slider { id, label, .. } => {
            fields.push(id.clone());
            if let Some(label) = label {
                fields.push(label.clone());
            }
        }
        Element::Number { id, label, .. }
        | Element::Progress {
            id: Some(id),
            label,
            ..
        } => {
            fields.push(id.clone());
            if let Some(label) = label {
                fields.push(label.clone());
            }
        }
        Element::Progress {
            id: None, label, ..
        } => {
            if let Some(label) = label {
                fields.push(label.clone());
            }
        }
        Element::Image { alt, path, .. } => {
            fields.push(path.clone());
            if let Some(alt) = alt {
                fields.push(alt.clone());
            }
        }
        Element::ShapeGraph { id, items, .. } => {
            if let Some(id) = id {
                fields.push(id.clone());
            }
            for item in items {
                fields.push(item.label.clone());
            }
        }
        Element::BarGraph {
            id, label, bars, ..
        } => {
            if let Some(id) = id {
                fields.push(id.clone());
            }
            if let Some(label) = label {
                fields.push(label.clone());
            }
            for bar in bars {
                fields.push(bar.label.clone());
            }
        }
        Element::LineGraph {
            id, label, series, ..
        } => {
            if let Some(id) = id {
                fields.push(id.clone());
            }
            if let Some(label) = label {
                fields.push(label.clone());
            }
            for line in series {
                fields.push(line.name.clone());
            }
        }
        Element::Row { children, .. }
        | Element::Column { children, .. }
        | Element::Grid { children, .. } => {
            for child in children {
                collect_search_text(child, fields);
            }
        }
        Element::Separator { .. } | Element::Spacer { .. } => {}
    }
}

fn center_rect_within(full: Rect, bounds: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(bounds.width);
    let height = height.min(bounds.height);
    let ideal_x = full.x + full.width.saturating_sub(width) / 2;
    let ideal_y = full.y + full.height.saturating_sub(height) / 2;
    let max_x = bounds.right().saturating_sub(width);
    let max_y = bounds.bottom().saturating_sub(height);
    Rect {
        x: ideal_x.clamp(bounds.x, max_x),
        y: ideal_y.clamp(bounds.y, max_y),
        width,
        height,
    }
}

struct RenderContext<'a> {
    app: &'a App,
    focused_control: Option<&'a str>,
    focus_rects: HashMap<String, Rect>,
    mouse_regions: Vec<MouseRegion>,
    visible_options: HashMap<String, Vec<usize>>,
    menu_anchor: Option<Rect>,
    menu_anchor_screen: bool,
    scroll_targets: HashMap<String, ScrollTargetInfo>,
    scroll_containers: HashMap<String, ScrollContainerInfo>,
    current_scroll_parent: Option<String>,
    /// Base style of the nearest enclosing panel, so nested containers and
    /// filled elements inherit panel backgrounds unless they override them.
    inherited_base: Style,
    /// Visible paint window in the current buffer's coordinate space. Elements
    /// outside it still record layout metadata (scroll targets, focus rects)
    /// but skip expensive painting.
    clip: Option<Rect>,
}

impl RenderContext<'_> {
    fn can_paint(&self, area: Rect) -> bool {
        if area.width == 0 || area.height == 0 {
            return false;
        }
        self.clip.is_none_or(|clip| {
            let visible = clip.intersection(area);
            visible.width > 0 && visible.height > 0
        })
    }

    fn paint_area(&self, area: Rect) -> Rect {
        match self.clip {
            Some(clip) => clip.intersection(area),
            None => area,
        }
    }
}

fn render_children(
    context: &mut RenderContext<'_>,
    children: &[Element],
    area: Rect,
    direction: Direction,
    gap: u16,
    buffer: &mut Buffer,
) {
    if children.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    match direction {
        Direction::Column => {
            let mut y = area.y;
            for child in children {
                let height = element_height(child, area.width);
                if height == 0 {
                    continue;
                }
                let remaining = area.bottom().saturating_sub(y);
                if remaining == 0 {
                    break;
                }
                let height = height.min(remaining);
                let rect = Rect::new(area.x, y, area.width, height);
                if context.can_paint(rect) || subtree_has_metadata(child) {
                    render_element(context, child, rect, buffer);
                }
                y = y.saturating_add(height).saturating_add(gap);
            }
        }
        Direction::Row => {
            let widths = split_child_widths(children, area.width, gap);
            let mut x = area.x;
            for (child, width) in children.iter().zip(widths) {
                if width == 0 {
                    continue;
                }
                let rect = Rect::new(x, area.y, width, area.height);
                if context.can_paint(rect) || subtree_has_metadata(child) {
                    render_element(context, child, rect, buffer);
                }
                x = x.saturating_add(width).saturating_add(gap);
            }
        }
    }
}

fn reset_buffer_viewport(buffer: &mut Buffer, viewport: Rect, base_style: Style) {
    let width = usize::from(buffer.area.width);
    if width == 0 {
        return;
    }
    for y in viewport.top()..viewport.bottom() {
        let start = usize::from(y) * width + usize::from(viewport.left());
        let end = start + usize::from(viewport.width);
        for cell in &mut buffer.content[start..end] {
            *cell = BufferCell::EMPTY;
        }
    }
    buffer.set_style(viewport, base_style);
}

const SCROLLBAR_TRACK: &str = "│";
const SCROLLBAR_THUMB: &str = "█";

fn draw_scrollbar(
    buffer: &mut Buffer,
    area: Rect,
    offset: u16,
    content_height: u16,
    track_style: Style,
    thumb_style: Style,
) {
    if area.width == 0 || area.height == 0 || content_height <= area.height {
        return;
    }
    let viewport = area.height;
    let max_scroll = content_height - viewport;
    let thumb_len = ((u32::from(viewport) * u32::from(viewport)) / u32::from(content_height))
        .clamp(1, u32::from(viewport)) as u16;
    let track_span = viewport - thumb_len;
    let thumb_start = if max_scroll == 0 {
        0
    } else {
        ((u32::from(offset.min(max_scroll)) * u32::from(track_span) + u32::from(max_scroll) / 2)
            / u32::from(max_scroll)) as u16
    };
    for row in 0..viewport {
        let thumb = row >= thumb_start && row < thumb_start.saturating_add(thumb_len);
        let (symbol, style) = if thumb {
            (SCROLLBAR_THUMB, thumb_style)
        } else {
            (SCROLLBAR_TRACK, track_style)
        };
        buffer.set_stringn(area.x, area.y.saturating_add(row), symbol, 1, style);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_scroll_children(
    context: &mut RenderContext<'_>,
    id: &str,
    children: &[Element],
    area: Rect,
    direction: Direction,
    gap: u16,
    base_style: Style,
    buffer: &mut Buffer,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mut content_width = area.width;
    let mut natural_height = children_height(children, content_width, direction, gap);
    let show_scrollbar =
        context.app.dialog.scrollbar && area.width > 1 && natural_height > area.height;
    if show_scrollbar {
        content_width -= 1;
        natural_height = children_height(children, content_width, direction, gap);
    }
    let natural_height = natural_height.max(area.height);
    let max_scroll = natural_height.saturating_sub(area.height);
    let offset = context
        .app
        .container_scroll
        .get(id)
        .copied()
        .unwrap_or(0)
        .min(max_scroll);
    let parent = context.current_scroll_parent.clone();
    context.scroll_containers.insert(
        id.to_owned(),
        ScrollContainerInfo {
            parent: parent.clone(),
            viewport: area,
            content_height: natural_height,
        },
    );
    let parent_visible = context.can_paint(area);
    let previous_clip = context.clip;
    context.current_scroll_parent = Some(id.to_owned());
    let region_start = context.mouse_regions.len();
    let focus_before: std::collections::HashSet<String> =
        context.focus_rects.keys().cloned().collect();
    let local_area = Rect::new(0, 0, content_width, natural_height);
    if parent_visible {
        let viewport = Rect::new(
            0,
            offset,
            content_width,
            area.height.min(natural_height.saturating_sub(offset)),
        );
        let mut local = SCROLL_BUFFERS.with(|cache| {
            let mut cache = cache.borrow_mut();
            match cache.remove(id) {
                Some(buffer) if buffer.area == local_area => buffer,
                _ => Buffer::empty(local_area),
            }
        });
        reset_buffer_viewport(&mut local, viewport, base_style);
        context.clip = Some(viewport);
        render_children(context, children, local_area, direction, gap, &mut local);
        context.clip = previous_clip;
        context.current_scroll_parent = parent;
        for row in 0..area.height {
            let source_y = row.saturating_add(offset);
            if source_y >= local.area.height {
                break;
            }
            for column in 0..content_width {
                buffer[(area.x + column, area.y + row)] = local[(column, source_y)].clone();
            }
        }
        if show_scrollbar {
            let gutter = Rect::new(area.x.saturating_add(content_width), area.y, 1, area.height);
            draw_scrollbar(
                buffer,
                gutter,
                offset,
                natural_height,
                context.app.dialog.theme.muted(),
                context.app.dialog.theme.accent(),
            );
        }
        SCROLL_BUFFERS.with(|cache| {
            cache.borrow_mut().insert(id.to_owned(), local);
        });
        let mut mapped = Vec::new();
        for mut region in context.mouse_regions.drain(region_start..) {
            let y = i32::from(area.y) + i32::from(region.area.y) - i32::from(offset);
            let top = y.max(i32::from(area.y));
            let bottom = (y + i32::from(region.area.height)).min(i32::from(area.bottom()));
            let x = i32::from(area.x) + i32::from(region.area.x);
            let left = x.max(i32::from(area.x));
            let right = (x + i32::from(region.area.width)).min(i32::from(area.right()));
            if top < bottom && left < right {
                region.area = Rect::new(
                    left as u16,
                    top as u16,
                    (right - left) as u16,
                    (bottom - top) as u16,
                );
                mapped.push(region);
            }
        }
        context.mouse_regions.extend(mapped);
    } else {
        // The whole scrolled viewport is outside its parent's clip. Walk the
        // children for metadata using local coordinates, but paint nothing.
        let mut scratch = Buffer::empty(Rect::new(0, 0, 1, 1));
        context.clip = Some(Rect::new(0, 0, 0, 0));
        render_children(context, children, local_area, direction, gap, &mut scratch);
        context.clip = previous_clip;
        context.current_scroll_parent = parent;
        context.mouse_regions.truncate(region_start);
    }
    for (id, rect) in context.focus_rects.iter_mut() {
        if focus_before.contains(id) {
            continue;
        }
        let y = i32::from(area.y) + i32::from(rect.y) - i32::from(offset);
        let top = y.max(i32::from(area.y));
        let bottom = (y + i32::from(rect.height)).min(i32::from(area.bottom()));
        let x = i32::from(area.x) + i32::from(rect.x);
        let left = x.max(i32::from(area.x));
        let right = (x + i32::from(rect.width)).min(i32::from(area.right()));
        if top < bottom && left < right {
            *rect = Rect::new(
                left as u16,
                top as u16,
                (right - left) as u16,
                (bottom - top) as u16,
            );
        } else {
            *rect = Rect::default();
        }
    }
}

fn layout_border_sides(border: BorderStyle, borders: Option<TableBorders>) -> Borders {
    match borders {
        Some(borders) => borders.as_borders(),
        None => match border {
            BorderStyle::None => Borders::NONE,
            BorderStyle::Left => Borders::LEFT,
            _ => Borders::ALL,
        },
    }
}

fn layout_border_glyph(border: BorderStyle, border_style: Option<BorderStyle>) -> BorderStyle {
    border_style.unwrap_or(match border {
        BorderStyle::None | BorderStyle::Left => BorderStyle::Plain,
        other => other,
    })
}

fn layout_natural_height(element: &Element, inner_width: u16) -> u16 {
    let Element::Layout {
        direction,
        border,
        borders,
        padding,
        gap,
        height,
        children,
        button_indices,
        buttons_direction,
        ..
    } = element
    else {
        return 0;
    };
    if let Some(Dimension::Cells(cells)) = height {
        return *cells;
    }
    let sides = layout_border_sides(*border, *borders);
    let border_height = u16::from(sides.contains(Borders::TOP))
        .saturating_add(u16::from(sides.contains(Borders::BOTTOM)));
    let horizontal = u16::from(sides.contains(Borders::LEFT))
        .saturating_add(u16::from(sides.contains(Borders::RIGHT)));
    let content_width = inner_width
        .saturating_sub(horizontal)
        .saturating_sub(padding.saturating_mul(2))
        .max(1);
    let content_height = children_height(children, content_width, *direction, *gap);
    let button_rows = if button_indices.is_empty() {
        0
    } else if *buttons_direction == Direction::Column {
        button_indices.len().min(u16::MAX as usize) as u16
    } else {
        1
    };
    let buttons = if button_rows == 0 {
        0
    } else if content_height == 0 {
        button_rows
    } else {
        button_rows.saturating_add(1)
    };
    content_height
        .saturating_add(buttons)
        .saturating_add(border_height)
        .saturating_add(padding.saturating_mul(2))
}

fn layout_button_alignment(justify: Justify) -> Align {
    match justify {
        Justify::End => Align::Right,
        Justify::Center => Align::Center,
        _ => Align::Left,
    }
}

fn render_layout(
    context: &mut RenderContext<'_>,
    element: &Element,
    area: Rect,
    buffer: &mut Buffer,
) {
    let Element::Layout {
        id,
        title,
        direction,
        border,
        borders,
        border_style,
        border_color,
        background,
        padding,
        gap,
        justify,
        cross_align,
        overflow,
        buttons_direction,
        style,
        button_indices,
        children,
        ..
    } = element
    else {
        return;
    };
    let mut base = style.apply(context.inherited_base);
    if let Some(color) = background {
        base = base.bg(color.0);
    }
    let sides = layout_border_sides(*border, *borders);
    let glyph = layout_border_glyph(*border, *border_style);
    let mut border_style_value = style.apply(context.app.dialog.theme.border());
    if let Some(color) = background {
        border_style_value = border_style_value.bg(color.0);
    }
    if let Some(color) = border_color {
        border_style_value = border_style_value.fg(color.0);
    }
    let mut block = Block::default()
        .borders(sides)
        .border_set(glyph.as_border_set())
        .border_style(border_style_value)
        .style(base);
    if let Some(title) = title
        && !title.is_empty()
    {
        let mut title_style = style.apply(context.app.dialog.theme.title());
        if let Some(color) = background {
            title_style = title_style.bg(color.0);
        }
        block = block.title(Line::from(Span::styled(format!(" {title} "), title_style)));
    }
    let paint = context.can_paint(area);
    let inner = if sides == Borders::NONE {
        if paint {
            let visible = context.paint_area(area);
            buffer.set_style(visible, base);
        }
        area
    } else {
        let inner = block.inner(area);
        if paint {
            block.render(area, buffer);
        }
        inner
    };
    let inner = Rect::new(
        inner.x.saturating_add(*padding),
        inner.y.saturating_add(*padding),
        inner.width.saturating_sub(padding.saturating_mul(2)),
        inner.height.saturating_sub(padding.saturating_mul(2)),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let previous_base = context.inherited_base;
    context.inherited_base = base;
    let button_rows = if button_indices.is_empty() {
        0
    } else if *buttons_direction == Direction::Column {
        button_indices.len().min(u16::MAX as usize) as u16
    } else {
        1
    };
    let buttons_area = if button_rows == 0 || inner.height == 0 {
        None
    } else {
        let visible_rows = button_rows.min(inner.height);
        let reserve = if inner.height <= button_rows {
            visible_rows
        } else {
            button_rows.saturating_add(1)
        };
        let y = inner.bottom().saturating_sub(visible_rows).max(inner.y);
        Some((
            Rect::new(inner.x, y, inner.width, visible_rows),
            inner.height.saturating_sub(reserve),
        ))
    };
    let content_height = buttons_area
        .map(|(_, content_height)| content_height)
        .unwrap_or(inner.height);
    let content = Rect::new(inner.x, inner.y, inner.width, content_height);
    if content.height > 0 {
        if *overflow == crate::model::Overflow::Scroll
            && let Some(id) = id
        {
            if context.can_paint(content) {
                context.mouse_regions.push(MouseRegion {
                    area: content,
                    target: MouseTarget::ScrollBox(id.clone()),
                });
            }
            render_scroll_children(
                context, id, children, content, *direction, *gap, base, buffer,
            );
        } else {
            match direction {
                Direction::Column => render_column(
                    context,
                    children,
                    content,
                    *gap,
                    *justify,
                    *cross_align,
                    buffer,
                ),
                Direction::Row => render_row(
                    context,
                    children,
                    content,
                    *gap,
                    *justify,
                    *cross_align,
                    buffer,
                ),
            }
        }
    }
    if let Some((buttons_area, _)) = buttons_area
        && (context.can_paint(buttons_area) || context.app.menu.is_some())
    {
        let paint = context.can_paint(buttons_area);
        let buttons: Vec<crate::model::ButtonSpec> = button_indices
            .iter()
            .filter_map(|&index| context.app.dialog.buttons.get(index).cloned())
            .collect();
        let base_index = button_indices.first().copied().unwrap_or(0);
        let has_focus = context.focused_control.is_none();
        let align = layout_button_alignment(*justify);
        if *buttons_direction == Direction::Column {
            for (local_index, button) in buttons.iter().enumerate() {
                let row_y = buttons_area.y.saturating_add(local_index as u16);
                if row_y >= buttons_area.bottom() {
                    break;
                }
                let row = Rect::new(buttons_area.x, row_y, buttons_area.width, 1);
                if paint {
                    draw_buttons_inline(
                        buffer,
                        row,
                        context.app,
                        std::slice::from_ref(button),
                        base_index + local_index,
                        align,
                        has_focus,
                        &mut context.mouse_regions,
                    );
                }
                if let Some(open) = context.app.menu.as_ref()
                    && open.button == base_index + local_index
                {
                    context.menu_anchor = Some(row);
                    context.menu_anchor_screen = false;
                }
            }
        } else {
            if paint {
                draw_buttons_inline(
                    buffer,
                    buttons_area,
                    context.app,
                    &buttons,
                    base_index,
                    align,
                    has_focus,
                    &mut context.mouse_regions,
                );
            }
            if let Some(open) = context.app.menu.as_ref()
                && open.button >= base_index
                && open.button < base_index + buttons.len()
            {
                context.menu_anchor = Some(buttons_area);
                context.menu_anchor_screen = false;
            }
        }
    }
    context.inherited_base = previous_base;
}

fn footer_children_aligned(children: &[Element], alignment: Align) -> Vec<Element> {
    children
        .iter()
        .map(|child| match child {
            Element::Label { text, style, .. } => Element::Label {
                text: text.clone(),
                style: style.clone(),
                align: alignment,
            },
            other => other.clone(),
        })
        .collect()
}

fn footer_natural_height(element: &Element, width: u16) -> u16 {
    let Element::Footer {
        separator,
        children,
        button_indices,
        ..
    } = element
    else {
        return 0;
    };
    children_height(children, width, Direction::Column, 0)
        .saturating_add(u16::from(!button_indices.is_empty()))
        .saturating_add(u16::from(*separator))
}

fn render_footer(
    context: &mut RenderContext<'_>,
    element: &Element,
    area: Rect,
    buffer: &mut Buffer,
) {
    let Element::Footer {
        position,
        alignment,
        separator,
        style,
        children,
        button_indices,
        ..
    } = element
    else {
        return;
    };
    let alignment = *alignment;
    let aligned = footer_children_aligned(children, alignment);
    let children_height = children_height(&aligned, area.width, Direction::Column, 0);
    let has_buttons = !button_indices.is_empty();
    let content_height = children_height.saturating_add(u16::from(has_buttons));
    let mut content_y = area.y;
    if *separator {
        let sep_style = style.apply(context.app.dialog.theme.muted());
        let sep_y = match position {
            crate::model::FooterPosition::Top => area.y.saturating_add(content_height),
            crate::model::FooterPosition::Bottom => {
                content_y = area.y.saturating_add(1);
                area.y
            }
        };
        let separator_area = Rect::new(area.x, sep_y, area.width, 1);
        if sep_y < area.bottom() && context.can_paint(separator_area) {
            buffer.set_style(separator_area, sep_style);
            let line = context
                .app
                .dialog
                .symbols
                .separator
                .repeat(area.width as usize);
            buffer.set_stringn(area.x, sep_y, line, area.width as usize, sep_style);
        }
    }
    let available = area.bottom().saturating_sub(content_y);
    let children_area = Rect::new(
        area.x,
        content_y,
        area.width,
        children_height.min(available),
    );
    if children_area.height > 0 {
        render_children(
            context,
            &aligned,
            children_area,
            Direction::Column,
            0,
            buffer,
        );
    }
    if has_buttons && available > 0 {
        let row = Rect::new(
            area.x,
            content_y.saturating_add(children_height),
            area.width,
            1,
        );
        let paint = context.can_paint(row);
        if row.y < area.bottom() && (paint || context.app.menu.is_some()) {
            let buttons: Vec<crate::model::ButtonSpec> = button_indices
                .iter()
                .filter_map(|&index| context.app.dialog.buttons.get(index).cloned())
                .collect();
            let base_index = button_indices.first().copied().unwrap_or(0);
            let has_focus = context.focused_control.is_none();
            if paint {
                draw_buttons_inline(
                    buffer,
                    row,
                    context.app,
                    &buttons,
                    base_index,
                    alignment,
                    has_focus,
                    &mut context.mouse_regions,
                );
            }
            if let Some(open) = context.app.menu.as_ref()
                && open.button >= base_index
                && open.button < base_index + buttons.len()
            {
                context.menu_anchor = Some(row);
                context.menu_anchor_screen = true;
            }
        }
    }
}

fn render_markup_line(buffer: &mut Buffer, area: Rect, x: u16, y: u16, text: &str, style: Style) {
    if area.width == 0 || y >= area.bottom() || x >= area.right() {
        return;
    }
    let rect = Rect::new(x, y, area.right().saturating_sub(x), 1);
    let line = markup::styled_line(text, style);
    Paragraph::new(line).style(style).render(rect, buffer);
}

fn render_plain_line(buffer: &mut Buffer, area: Rect, x: u16, y: u16, text: &str, style: Style) {
    if area.width == 0 || y >= area.bottom() || x >= area.right() {
        return;
    }
    let rect = Rect::new(x, y, area.right().saturating_sub(x), 1);
    let line = Line::from(Span::styled(markup::strip_markup(text), style));
    Paragraph::new(line).style(style).render(rect, buffer);
}

/// Whether an element or any descendant records navigation/focus/scroll
/// metadata during a render pass. Offscreen subtrees without metadata can be
/// skipped completely; their height still advances the layout cursor.
fn subtree_has_metadata(element: &Element) -> bool {
    if element.target_id().is_some() {
        return true;
    }
    element
        .children()
        .is_some_and(|children| children.iter().any(subtree_has_metadata))
}

fn has_metadata_descendants(context: &RenderContext<'_>, element: &Element) -> bool {
    match element {
        Element::Layout {
            id,
            overflow,
            children,
            button_indices,
            ..
        } => {
            (*overflow == crate::model::Overflow::Scroll && id.is_some())
                || !button_indices.is_empty() && context.app.menu.is_some()
                || children.iter().any(subtree_has_metadata)
        }
        Element::Box {
            id,
            overflow,
            search,
            children,
            ..
        } => {
            (*overflow == crate::model::Overflow::Scroll && id.is_some())
                || (*search != SearchMode::None && id.is_some())
                || children.iter().any(subtree_has_metadata)
        }
        Element::Footer {
            children,
            button_indices,
            ..
        } => {
            !button_indices.is_empty() && context.app.menu.is_some()
                || children.iter().any(subtree_has_metadata)
        }
        Element::Row { children, .. }
        | Element::Column { children, .. }
        | Element::Grid { children, .. } => children.iter().any(subtree_has_metadata),
        _ => false,
    }
}

fn record_leaf_metadata(context: &mut RenderContext<'_>, element: &Element, area: Rect) {
    match element {
        Element::Checkbox { id, .. }
        | Element::Radio { id, .. }
        | Element::Text { id, .. }
        | Element::Number { id, .. }
        | Element::Slider { id, .. } => {
            context.focus_rects.insert(id.clone(), area);
        }
        Element::Table {
            id,
            interactive: true,
            border,
            borders,
            margin,
            padding,
            ..
        } => {
            let inner = table_inner_area(area, *border, *borders, margin.edges(), padding.edges());
            context.focus_rects.insert(id.clone(), inner);
        }
        Element::Select {
            id,
            label,
            search,
            dropdown,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            let mut line_y = area.y;
            if label.as_deref().is_some_and(|label| !label.is_empty()) && line_y < area.bottom() {
                line_y = line_y.saturating_add(1);
            }
            if line_y < area.bottom() {
                let line_area = Rect::new(area.x, line_y, area.width, 1);
                if *dropdown {
                    let target_id = if *search != SearchMode::None {
                        format!("__ratl_search_{id}")
                    } else {
                        id.clone()
                    };
                    context.focus_rects.insert(target_id, line_area);
                } else if *search != SearchMode::None {
                    context
                        .focus_rects
                        .insert(format!("__ratl_search_{id}"), line_area);
                }
            }
        }
        _ => {}
    }
}

fn render_element(
    context: &mut RenderContext<'_>,
    element: &Element,
    area: Rect,
    buffer: &mut Buffer,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if let Some(id) = element.target_id() {
        context.scroll_targets.insert(
            id.to_owned(),
            ScrollTargetInfo {
                container: context.current_scroll_parent.clone(),
                rect: area,
            },
        );
    }
    let container = matches!(
        element,
        Element::Layout { .. }
            | Element::Footer { .. }
            | Element::Box { .. }
            | Element::Row { .. }
            | Element::Column { .. }
            | Element::Grid { .. }
    );
    if !container {
        record_leaf_metadata(context, element, area);
        if !context.can_paint(area) {
            return;
        }
    } else if !context.can_paint(area) && !has_metadata_descendants(context, element) {
        return;
    }
    match element {
        Element::Label { text, style, align } => {
            let style = style.apply(context.app.dialog.theme.label());
            let paragraph = Paragraph::new(markup::styled_text(text, style))
                .style(style)
                .alignment(align.as_ratatui())
                .wrap(Wrap { trim: false });
            paragraph.render(area, buffer);
        }
        Element::Separator { style } => {
            let style = style.apply(context.app.dialog.theme.muted());
            buffer.set_style(area, style);
            let line = context
                .app
                .dialog
                .symbols
                .separator
                .repeat(area.width as usize);
            buffer.set_stringn(area.x, area.y, line, area.width as usize, style);
        }
        Element::Spacer { .. } => {}
        Element::Image {
            path,
            width,
            fit,
            align,
            valign,
            alt,
            style,
            ..
        } => {
            render_image(
                context,
                path,
                *width,
                *fit,
                *align,
                *valign,
                alt.as_deref(),
                style,
                area,
                buffer,
            );
        }
        Element::ShapeGraph {
            id,
            height,
            layout,
            legend,
            style,
            items,
        } => {
            let style = style.apply(context.inherited_base);
            let background = style.bg.unwrap_or(context.app.dialog.theme.background.0);
            buffer.set_style(area, style);
            graphs::render_shape_graph(
                id.as_deref(),
                *height,
                *layout,
                *legend,
                items,
                &context.app.dialog.theme,
                background,
                area,
                buffer,
                &mut context.mouse_regions,
            );
        }
        Element::BarGraph {
            height,
            direction,
            max,
            style,
            bars,
            ..
        } => {
            let style = style.apply(context.inherited_base);
            let background = style.bg.unwrap_or(context.app.dialog.theme.background.0);
            buffer.set_style(area, style);
            graphs::render_bar_graph(
                *direction,
                *height,
                *max,
                bars,
                &context.app.dialog.theme,
                background,
                area,
                buffer,
            );
        }
        Element::LineGraph {
            label,
            height,
            y_min,
            y_max,
            axes,
            style,
            series,
            ..
        } => {
            let style = style.apply(context.inherited_base);
            let background = style.bg.unwrap_or(context.app.dialog.theme.background.0);
            buffer.set_style(area, style);
            graphs::render_line_graph(
                label.as_deref(),
                *height,
                *y_min,
                *y_max,
                *axes,
                series,
                &context.app.dialog.theme,
                background,
                area,
                buffer,
            );
        }
        Element::Layout { .. } => render_layout(context, element, area, buffer),
        Element::Footer { .. } => render_footer(context, element, area, buffer),
        Element::Box {
            id,
            title,
            search,
            search_style,
            direction,
            border,
            borders,
            border_style,
            border_color,
            background,
            padding,
            gap,
            overflow,
            style,
            children,
            ..
        } => {
            let mut base = style.apply(context.inherited_base);
            if let Some(color) = background {
                base = base.bg(color.0);
            }
            let sides = layout_border_sides(*border, *borders);
            let glyph = layout_border_glyph(*border, *border_style);
            let mut border_style_value = style.apply(context.app.dialog.theme.border());
            if let Some(color) = background {
                border_style_value = border_style_value.bg(color.0);
            }
            if let Some(color) = border_color {
                border_style_value = border_style_value.fg(color.0);
            }
            let mut block = Block::default()
                .borders(sides)
                .border_set(glyph.as_border_set())
                .border_style(border_style_value)
                .style(base);
            if let Some(title) = title
                && !title.is_empty()
            {
                let mut title_style = style.apply(context.app.dialog.theme.title());
                if let Some(color) = background {
                    title_style = title_style.bg(color.0);
                }
                block = block.title(Line::from(Span::styled(format!(" {title} "), title_style)));
            }
            let paint = context.can_paint(area);
            let inner = if sides == Borders::NONE {
                if paint {
                    let visible = context.paint_area(area);
                    buffer.set_style(visible, base);
                }
                area
            } else {
                let inner = block.inner(area);
                if paint {
                    block.render(area, buffer);
                }
                inner
            };
            let inner = inner.inner(Margin {
                horizontal: *padding,
                vertical: *padding,
            });
            let previous_base = context.inherited_base;
            context.inherited_base = base;
            if *search == SearchMode::None {
                if *overflow == crate::model::Overflow::Scroll
                    && let Some(id) = id
                {
                    if context.can_paint(inner) {
                        context.mouse_regions.push(MouseRegion {
                            area: inner,
                            target: MouseTarget::ScrollBox(id.clone()),
                        });
                    }
                    render_scroll_children(
                        context, id, children, inner, *direction, *gap, base, buffer,
                    );
                } else {
                    render_children(context, children, inner, *direction, *gap, buffer);
                }
            } else if let Some(id) = id {
                let search_id = format!("__ratl_search_{id}");
                let search_area = Rect::new(inner.x, inner.y, inner.width, 1.min(inner.height));
                let query = match context.app.state(&search_id) {
                    Some(ControlState::Text { value, .. }) => value.clone(),
                    _ => String::new(),
                };
                context.focus_rects.insert(search_id.clone(), search_area);
                if context.can_paint(search_area) {
                    context.mouse_regions.push(MouseRegion {
                        area: search_area,
                        target: MouseTarget::Control(search_id.clone()),
                    });
                    let focused = context.focused_control == Some(search_id.as_str());
                    let line_style = if focused {
                        search_style
                            .apply(context.app.dialog.theme.focus())
                            .patch(context.app.dialog.theme.focus())
                    } else {
                        search_style.apply(context.app.dialog.theme.input())
                    };
                    let shown = if query.is_empty() && !focused {
                        format!("search: type to filter{}", "")
                    } else {
                        format!("search: {query}{}", context.app.dialog.symbols.text_cursor)
                    };
                    buffer.set_style(search_area, line_style);
                    buffer.set_stringn(
                        search_area.x,
                        search_area.y,
                        shown,
                        search_area.width as usize,
                        line_style,
                    );
                }
                let child_area = Rect::new(
                    inner.x,
                    inner.y.saturating_add(1),
                    inner.width,
                    inner.height.saturating_sub(1),
                );
                let skip_children =
                    !context.can_paint(child_area) && !children.iter().any(subtree_has_metadata);
                if !skip_children && query.trim().is_empty() {
                    render_children(context, children, child_area, *direction, *gap, buffer);
                } else if !skip_children {
                    let filtered = filter_search_children(
                        children,
                        std::slice::from_ref(&query),
                        *search,
                        &mut context.visible_options,
                    );
                    render_children(context, &filtered, child_area, *direction, *gap, buffer);
                }
            }
            context.inherited_base = previous_base;
        }
        Element::Row {
            gap,
            justify,
            align,
            wrap,
            children,
        } => {
            if *wrap {
                render_wrapped_row(context, children, area, *gap, *justify, *align, buffer);
            } else {
                render_row(context, children, area, *gap, *justify, *align, buffer);
            }
        }
        Element::Column {
            gap,
            justify,
            align,
            children,
        } => {
            render_column(context, children, area, *gap, *justify, *align, buffer);
        }
        Element::Grid {
            columns,
            column_gap,
            row_gap,
            row_height,
            children,
        } => {
            render_grid(
                context,
                children,
                area,
                *columns,
                *column_gap,
                *row_gap,
                *row_height,
                buffer,
            );
        }
        Element::Checkbox {
            id,
            label,
            compact,
            style,
            meta,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            context.mouse_regions.push(MouseRegion {
                area,
                target: MouseTarget::Control(id.clone()),
            });
            let checked = matches!(context.app.state(id), Some(ControlState::Bool(true)));
            let marker = if *compact {
                if checked { "[ on ]" } else { "[ off ]" }
            } else if checked {
                &context.app.dialog.symbols.checkbox_checked
            } else {
                &context.app.dialog.symbols.checkbox_unchecked
            };
            let line = format!("{marker} {label}");
            let mut style = style.apply(context.app.dialog.theme.label());
            if !context.app.control_enabled(id) {
                style = context.app.dialog.theme.muted();
            } else if context.focused_control == Some(id.as_str()) {
                style = context.app.dialog.theme.focus();
            }
            buffer.set_style(area, style);
            if !context.app.control_enabled(id) || context.focused_control == Some(id.as_str()) {
                render_plain_line(buffer, area, area.x, area.y, &line, style);
            } else {
                render_markup_line(buffer, area, area.x, area.y, &line, style);
            }
            if let Some(description) = meta
                .description
                .as_deref()
                .or(meta.help.as_deref())
                .or_else(|| {
                    (context.focused_control == Some(id.as_str()))
                        .then_some(meta.tooltip.as_deref())
                        .flatten()
                })
                && area.height > 1
            {
                buffer.set_stringn(
                    area.x,
                    area.y.saturating_add(1),
                    description,
                    area.width as usize,
                    context.app.dialog.theme.muted(),
                );
            }
        }
        Element::Radio {
            id,
            label,
            options,
            style,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            let current = match context.app.state(id) {
                Some(ControlState::Choice { selected, .. }) => *selected,
                _ => 0,
            };
            let option_labels: Vec<String> = options
                .iter()
                .map(|option| match option {
                    crate::model::ChoiceOptionDef::Plain(value) => value.clone(),
                    crate::model::ChoiceOptionDef::Detailed { label, .. } => label.clone(),
                })
                .collect();
            let visible = context.visible_options.get(id);
            let original = |display: usize| {
                visible
                    .and_then(|indexes| indexes.get(display).copied())
                    .unwrap_or(display)
            };
            let cursor_original = context.app.radio_focus.get(id).copied().unwrap_or(current);
            let cursor = match visible {
                Some(indexes) => indexes
                    .iter()
                    .position(|index| *index == cursor_original)
                    .unwrap_or(0),
                None => cursor_original,
            };
            let focused = context.focused_control == Some(id.as_str());
            let filter_focused = context.app.filter_input_focused(id);
            let active = context.app.radio_active.get(id).copied().unwrap_or(true);
            let base = style.apply(context.app.dialog.theme.label());
            let mut y = area.y;
            if let Some(label) = label
                && !label.is_empty()
                && y < area.bottom()
            {
                render_markup_line(
                    buffer,
                    Rect::new(
                        area.x,
                        area.y,
                        area.width,
                        area.bottom().saturating_sub(area.y),
                    ),
                    area.x,
                    y,
                    label,
                    base,
                );
                y = y.saturating_add(1);
            }
            if option_labels.is_empty() {
                if y < area.bottom() {
                    buffer.set_stringn(
                        area.x,
                        y,
                        "(no options)",
                        area.width as usize,
                        context.app.dialog.theme.muted(),
                    );
                }
                return;
            }
            for (display, option) in option_labels.iter().enumerate() {
                if y >= area.bottom() {
                    break;
                }
                let index = original(display);
                let marker = if active && index == current {
                    &context.app.dialog.symbols.radio_selected
                } else {
                    &context.app.dialog.symbols.radio_unselected
                };
                let active_focus =
                    active && (focused || filter_focused) && display == cursor && index == current;
                let cursor_symbol = if focused && display == cursor && !active_focus {
                    context.app.dialog.symbols.radio_cursor.as_str()
                } else {
                    " "
                };
                let line = format!("{cursor_symbol} {marker} {option}");
                let line_style = if active_focus {
                    context.app.dialog.theme.focus()
                } else {
                    base
                };
                let line_area = Rect::new(area.x, y, area.width, 1);
                context.mouse_regions.push(MouseRegion {
                    area: line_area,
                    target: MouseTarget::ChoiceOption {
                        id: id.clone(),
                        index,
                    },
                });
                buffer.set_style(line_area, line_style);
                if active_focus {
                    render_plain_line(
                        buffer,
                        line_area,
                        line_area.x,
                        line_area.y,
                        &line,
                        line_style,
                    );
                } else {
                    render_markup_line(
                        buffer,
                        line_area,
                        line_area.x,
                        line_area.y,
                        &line,
                        line_style,
                    );
                }
                y = y.saturating_add(1);
            }
        }
        Element::Text {
            id,
            label,
            placeholder,
            password,
            kind,
            rows,
            style,
            meta,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            let focused = context.focused_control == Some(id.as_str());
            let base = style.apply(context.app.dialog.theme.label());
            let mut input_y = area.y;
            if let Some(label) = label
                && !label.is_empty()
                && area.height > 1
            {
                render_markup_line(buffer, area, area.x, input_y, label, base);
                input_y = input_y.saturating_add(1);
            }
            if input_y >= area.bottom() {
                return;
            }
            let input_height = match kind {
                TextKind::Textarea => (*rows).min(area.bottom().saturating_sub(input_y)),
                TextKind::Date => (*rows).min(area.bottom().saturating_sub(input_y)),
                _ => 1,
            };
            let input_area = Rect::new(area.x, input_y, area.width, input_height);
            context.mouse_regions.push(MouseRegion {
                area: input_area,
                target: if *kind == TextKind::Date && *rows <= 1 {
                    MouseTarget::DateField(id.clone())
                } else {
                    MouseTarget::Control(id.clone())
                },
            });
            let mut input_style = style.apply(context.app.dialog.theme.input());
            if !context.app.control_enabled(id) {
                input_style = context.app.dialog.theme.muted();
            } else if focused {
                // Explicit element colors win over the theme focus block, so a
                // styled input (e.g. a search field) can stay unhighlighted.
                let focus_style = if style.fg.is_some() || style.bg.is_some() {
                    context
                        .app
                        .dialog
                        .theme
                        .focus()
                        .remove_modifier(Modifier::BOLD)
                } else {
                    context.app.dialog.theme.focus()
                };
                input_style = style.apply(focus_style);
            }
            buffer.set_style(input_area, input_style);

            let (value, cursor) = match context.app.state(id) {
                Some(ControlState::Text { value, cursor, .. }) => (value.as_str(), *cursor),
                _ => ("", 0),
            };
            if *kind == TextKind::Date {
                if *rows <= 1 {
                    let shown = if value.is_empty() {
                        "Choose date ▾"
                    } else {
                        value
                    };
                    buffer.set_stringn(
                        input_area.x,
                        input_area.y,
                        shown,
                        input_area.width as usize,
                        input_style,
                    );
                    if let Some(description) = meta.description.as_deref().or(meta.help.as_deref())
                    {
                        let y = input_area.bottom();
                        if y < area.bottom() {
                            buffer.set_stringn(
                                area.x,
                                y,
                                description,
                                area.width as usize,
                                context.app.dialog.theme.muted(),
                            );
                        }
                    }
                    return;
                }
                let (year, month, selected) = parse_date(value).unwrap_or((2024, 1, 1));
                let month_name = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ][(month - 1).clamp(0, 11) as usize];
                buffer.set_stringn(
                    input_area.x,
                    input_area.y,
                    format!("{month_name} {year}"),
                    input_area.width as usize,
                    input_style,
                );
                let weekdays = "Su Mo Tu We Th Fr Sa";
                if input_area.height > 1 {
                    buffer.set_stringn(
                        input_area.x,
                        input_area.y + 1,
                        weekdays,
                        input_area.width as usize,
                        context.app.dialog.theme.muted(),
                    );
                }
                let first = weekday_sunday0(year, month, 1) as usize;
                let day_count = crate::app::days_in_month(year, month) as usize;
                let cell_width = (input_area.width / 7).max(1);
                for day in 1..=day_count {
                    let index = first + day - 1;
                    let row = 2 + index / 7;
                    if row >= input_area.height as usize {
                        break;
                    }
                    let column = index % 7;
                    let x = input_area
                        .x
                        .saturating_add((column as u16).saturating_mul(cell_width));
                    let cell = Rect::new(
                        x,
                        input_area.y.saturating_add(row as u16),
                        cell_width.min(input_area.right().saturating_sub(x)),
                        1,
                    );
                    let selected_day = selected == day as i32;
                    let cell_style = if selected_day && focused {
                        context.app.dialog.theme.focus()
                    } else if selected_day {
                        context.app.dialog.theme.accent()
                    } else {
                        input_style
                    };
                    buffer.set_stringn(
                        cell.x,
                        cell.y,
                        format!("{day:>2}"),
                        cell.width as usize,
                        cell_style,
                    );
                    context.mouse_regions.push(MouseRegion {
                        area: cell,
                        target: MouseTarget::DateDay {
                            id: id.clone(),
                            year,
                            month,
                            day: day as i32,
                        },
                    });
                }
                if let Some(description) = meta.description.as_deref().or(meta.help.as_deref()) {
                    let y = input_area.bottom();
                    if y < area.bottom() {
                        buffer.set_stringn(
                            area.x,
                            y,
                            description,
                            area.width as usize,
                            context.app.dialog.theme.muted(),
                        );
                    }
                }
                return;
            }
            if *kind == TextKind::Time {
                let parts: Vec<&str> = value.split(':').collect();
                let hour = parts.first().copied().unwrap_or("00");
                let minute = parts.get(1).copied().unwrap_or("00");
                let second = parts.get(2).copied().unwrap_or("00");
                let time_parts = if parts.len() > 2 {
                    vec![hour, minute, second]
                } else {
                    vec![hour, minute]
                };
                let mut x = input_area.x;
                for (index, part) in time_parts.iter().enumerate() {
                    if index > 0 {
                        buffer.set_stringn(
                            x,
                            input_area.y,
                            " : ",
                            3,
                            context.app.dialog.theme.muted(),
                        );
                        x = x.saturating_add(3);
                    }
                    let segment_style = if focused && cursor / 3 == index {
                        context.app.dialog.theme.focus()
                    } else {
                        input_style
                    };
                    let segment = format!("[{part:0>2}]");
                    buffer.set_stringn(x, input_area.y, segment, 4, segment_style);
                    x = x.saturating_add(4);
                }
                if let Some(description) = meta
                    .description
                    .as_deref()
                    .or(meta.help.as_deref())
                    .or_else(|| focused.then_some(meta.tooltip.as_deref()).flatten())
                {
                    let y = input_area.bottom();
                    if y < area.bottom() {
                        buffer.set_stringn(
                            area.x,
                            y,
                            description,
                            area.width as usize,
                            context.app.dialog.theme.muted(),
                        );
                    }
                }
                return;
            }
            if *kind == TextKind::Textarea {
                if value.is_empty() && !focused {
                    if let Some(placeholder) = placeholder {
                        buffer.set_stringn(
                            input_area.x,
                            input_area.y,
                            placeholder,
                            input_area.width as usize,
                            context.app.dialog.theme.muted(),
                        );
                    }
                } else {
                    let mut cursor_line = 0usize;
                    let mut cursor_column = 0usize;
                    for character in value.chars().take(cursor) {
                        if character == '\n' {
                            cursor_line += 1;
                            cursor_column = 0;
                        } else {
                            cursor_column += 1;
                        }
                    }
                    for (line_index, line) in
                        value.lines().enumerate().take(input_area.height as usize)
                    {
                        let y = input_area.y.saturating_add(line_index as u16);
                        buffer.set_stringn(
                            input_area.x,
                            y,
                            line,
                            input_area.width as usize,
                            input_style,
                        );
                    }
                    if focused && cursor_line < input_area.height as usize && input_area.width > 0 {
                        let symbol = context
                            .app
                            .dialog
                            .symbols
                            .text_cursor
                            .chars()
                            .next()
                            .unwrap_or('▏');
                        let x =
                            input_area.x.saturating_add(
                                cursor_column.min(input_area.width as usize - 1) as u16,
                            );
                        buffer.set_stringn(
                            x,
                            input_area.y.saturating_add(cursor_line as u16),
                            symbol.to_string(),
                            1,
                            input_style,
                        );
                    }
                }
                let description = meta
                    .description
                    .as_deref()
                    .or(meta.help.as_deref())
                    .or_else(|| focused.then_some(meta.tooltip.as_deref()).flatten());
                if let Some(description) = description {
                    let y = input_area.bottom();
                    if y < area.bottom() {
                        buffer.set_stringn(
                            area.x,
                            y,
                            description,
                            area.width as usize,
                            context.app.dialog.theme.muted(),
                        );
                    }
                }
                return;
            }
            if value.is_empty() && !focused {
                if let Some(placeholder) = placeholder {
                    let placeholder_style = context.app.dialog.theme.muted();
                    buffer.set_stringn(
                        input_area.x,
                        input_area.y,
                        placeholder,
                        input_area.width as usize,
                        placeholder_style,
                    );
                }
                return;
            }

            let chars: Vec<char> = if *password || *kind == TextKind::Password {
                std::iter::repeat_n('•', value.chars().count()).collect()
            } else {
                value.chars().collect()
            };
            let cursor = cursor.min(chars.len());
            let width = input_area
                .width
                .saturating_sub(u16::from(*kind == TextKind::Color) * 2)
                as usize;
            let start = if focused && cursor >= width {
                cursor.saturating_add(1).saturating_sub(width)
            } else {
                0
            };
            let mut display = chars;
            if focused {
                let cursor_symbol = context
                    .app
                    .dialog
                    .symbols
                    .text_cursor
                    .chars()
                    .next()
                    .unwrap_or('▏');
                display.insert(cursor, cursor_symbol);
            }
            let display: String = display.into_iter().skip(start).take(width).collect();
            buffer.set_stringn(
                input_area.x,
                input_area.y,
                display,
                input_area.width as usize,
                input_style,
            );
            if *kind == TextKind::Color
                && input_area.width >= 2
                && let Some((red, green, blue)) = parse_hex_rgb(value)
            {
                let swatch = Rect::new(input_area.right().saturating_sub(2), input_area.y, 2, 1);
                buffer.set_style(
                    swatch,
                    Style::default()
                        .fg(Color::Rgb(red, green, blue))
                        .bg(Color::Rgb(red, green, blue)),
                );
                buffer.set_stringn(
                    swatch.x,
                    swatch.y,
                    "██",
                    2,
                    Style::default()
                        .fg(Color::Rgb(red, green, blue))
                        .bg(Color::Rgb(red, green, blue)),
                );
            }

            if focused && context.app.control_enabled(id) {
                let before_cursor = cursor.saturating_sub(start);
                let column = input_area
                    .x
                    .saturating_add(before_cursor as u16)
                    .min(input_area.right().saturating_sub(1));
                buffer[(column, input_area.y)].set_style(
                    Style::default()
                        .fg(context.app.dialog.theme.accent.0)
                        .bg(input_style
                            .bg
                            .unwrap_or(context.app.dialog.theme.focus_background.0))
                        .add_modifier(Modifier::BOLD),
                );
            }
            if let Some(description) = meta
                .description
                .as_deref()
                .or(meta.help.as_deref())
                .or_else(|| focused.then_some(meta.tooltip.as_deref()).flatten())
                && area.height > 1
                && input_area.y.saturating_add(1) < area.bottom()
            {
                buffer.set_stringn(
                    area.x,
                    input_area.y.saturating_add(1),
                    description,
                    area.width as usize,
                    context.app.dialog.theme.muted(),
                );
            }
        }
        Element::Select {
            id,
            label,
            options,
            selected,
            search,
            dropdown,
            max_items,
            search_style,
            style,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            let current = match context.app.state(id) {
                Some(ControlState::Choice { selected, .. }) => *selected,
                _ => *selected,
            };
            let option_labels: Vec<String> = options
                .iter()
                .map(|option| match option {
                    crate::model::ChoiceOptionDef::Plain(value) => value.clone(),
                    crate::model::ChoiceOptionDef::Detailed { label, .. } => label.clone(),
                })
                .collect();
            let visible_options = context.visible_options.get(id);
            let original = |display: usize| {
                visible_options
                    .and_then(|indexes| indexes.get(display).copied())
                    .unwrap_or(display)
            };
            let focused = context.focused_control == Some(id.as_str());
            let base = style.apply(context.app.dialog.theme.label());
            let total = option_labels.len();
            if *dropdown {
                let mut line_y = area.y;
                if let Some(label) = label
                    && !label.is_empty()
                    && line_y < area.bottom()
                {
                    render_markup_line(buffer, area, area.x, line_y, label, base);
                    line_y = line_y.saturating_add(1);
                }
                if line_y < area.bottom() {
                    let line_area = Rect::new(area.x, line_y, area.width, 1);
                    let target_id = if *search != crate::model::SearchMode::None {
                        format!("__ratl_search_{id}")
                    } else {
                        id.clone()
                    };
                    let line_style = if context.focused_control == Some(target_id.as_str()) {
                        context.app.dialog.theme.focus()
                    } else {
                        style.apply(context.app.dialog.theme.input())
                    };
                    let selected_label = option_labels
                        .get(current)
                        .or_else(|| option_labels.first())
                        .cloned()
                        .unwrap_or_default();
                    let open = context.app.dropdown.as_deref() == Some(id.as_str());
                    let shown = if open && *search != crate::model::SearchMode::None {
                        let query = match context.app.state(&format!("__ratl_search_{id}")) {
                            Some(ControlState::Text { value, .. }) => value.clone(),
                            _ => String::new(),
                        };
                        format!(" {query}{}", context.app.dialog.symbols.text_cursor)
                    } else {
                        format!(
                            " {selected_label} {}",
                            context.app.dialog.symbols.scroll_down
                        )
                    };
                    buffer.set_style(line_area, line_style);
                    if context.focused_control == Some(target_id.as_str()) {
                        render_plain_line(
                            buffer,
                            line_area,
                            line_area.x,
                            line_area.y,
                            &shown,
                            line_style,
                        );
                    } else {
                        render_markup_line(
                            buffer,
                            line_area,
                            line_area.x,
                            line_area.y,
                            &shown,
                            line_style,
                        );
                    }
                    context.focus_rects.insert(target_id.clone(), line_area);
                    context.mouse_regions.push(MouseRegion {
                        area: line_area,
                        target: MouseTarget::Control(target_id),
                    });
                }
                return;
            }
            let current = visible_options
                .and_then(|indexes| {
                    if indexes.contains(&current) {
                        Some(current)
                    } else {
                        indexes.first().copied()
                    }
                })
                .unwrap_or(current);
            let current_display = match visible_options {
                Some(indexes) => indexes
                    .iter()
                    .position(|index| *index == current)
                    .unwrap_or(0),
                None => current.min(total.saturating_sub(1)),
            };
            let mut line_y = area.y;
            if let Some(label) = label
                && !label.is_empty()
                && line_y < area.bottom()
            {
                let heading = if total > 0 {
                    format!(
                        "{label}  [{}/{}]",
                        current_display.saturating_add(1).min(total),
                        total
                    )
                } else {
                    label.clone()
                };
                render_markup_line(
                    buffer,
                    Rect::new(
                        area.x,
                        area.y,
                        area.width,
                        area.bottom().saturating_sub(area.y),
                    ),
                    area.x,
                    line_y,
                    &heading,
                    base,
                );
                line_y = line_y.saturating_add(1);
            }
            if *search != crate::model::SearchMode::None && line_y < area.bottom() {
                let search_id = format!("__ratl_search_{id}");
                let query = match context.app.state(&search_id) {
                    Some(ControlState::Text { value, .. }) => value.clone(),
                    _ => String::new(),
                };
                let search_area = Rect::new(area.x, line_y, area.width, 1);
                context.focus_rects.insert(search_id.clone(), search_area);
                context.mouse_regions.push(MouseRegion {
                    area: search_area,
                    target: MouseTarget::Control(search_id.clone()),
                });
                let focused_search = context.focused_control == Some(search_id.as_str());
                let line_style = if focused_search {
                    search_style
                        .apply(context.app.dialog.theme.focus())
                        .patch(context.app.dialog.theme.focus())
                } else {
                    search_style.apply(context.app.dialog.theme.input())
                };
                let shown = if query.is_empty() && !focused_search {
                    " search: type to filter".to_string()
                } else {
                    format!(
                        " search: {}{}",
                        query, context.app.dialog.symbols.text_cursor
                    )
                };
                buffer.set_style(search_area, line_style);
                buffer.set_stringn(
                    search_area.x,
                    search_area.y,
                    shown,
                    search_area.width as usize,
                    line_style,
                );
                line_y = line_y.saturating_add(1);
            }
            if total == 0 {
                if line_y < area.bottom() {
                    buffer.set_stringn(
                        area.x,
                        line_y,
                        "(no options)",
                        area.width as usize,
                        context.app.dialog.theme.muted(),
                    );
                }
                return;
            }
            let current_display = current_display.min(total - 1);
            let visible = usize::from(area.height.saturating_sub(line_y.saturating_sub(area.y)))
                .min(select_limit(*max_items))
                .min(total);
            if visible == 0 {
                return;
            }
            let start = if total <= visible {
                0
            } else {
                current_display
                    .saturating_sub(visible / 2)
                    .min(total - visible)
            };
            for (display, label) in option_labels.iter().enumerate().skip(start).take(visible) {
                if line_y >= area.bottom() {
                    break;
                }
                let index = original(display);
                let marker = if index == current {
                    &context.app.dialog.symbols.select_selected
                } else {
                    &context.app.dialog.symbols.select_unselected
                };
                let line = format!("{marker} {label}");
                let line_style = if focused && index == current {
                    context.app.dialog.theme.focus()
                } else if index == current {
                    context.app.dialog.theme.accent()
                } else {
                    base
                };
                let line_area = Rect::new(area.x, line_y, area.width, 1);
                context.mouse_regions.push(MouseRegion {
                    area: line_area,
                    target: MouseTarget::ChoiceOption {
                        id: id.clone(),
                        index,
                    },
                });
                buffer.set_style(line_area, line_style);
                if index == current {
                    render_plain_line(
                        buffer,
                        line_area,
                        line_area.x,
                        line_area.y,
                        &line,
                        line_style,
                    );
                } else {
                    render_markup_line(
                        buffer,
                        line_area,
                        line_area.x,
                        line_area.y,
                        &line,
                        line_style,
                    );
                }
                if area.width > 0 {
                    if display == start && start > 0 {
                        buffer.set_stringn(
                            area.right().saturating_sub(1),
                            line_y,
                            &context.app.dialog.symbols.scroll_up,
                            1,
                            context.app.dialog.theme.muted(),
                        );
                    }
                    if display == start + visible - 1 && start + visible < total {
                        buffer.set_stringn(
                            area.right().saturating_sub(1),
                            line_y,
                            &context.app.dialog.symbols.scroll_down,
                            1,
                            context.app.dialog.theme.muted(),
                        );
                    }
                }
                line_y = line_y.saturating_add(1);
            }
        }
        Element::Table {
            id,
            interactive,
            label,
            headers,
            rows,
            height,
            align,
            border,
            borders,
            margin,
            padding,
            style,
            ..
        } => {
            render_table(
                context,
                id,
                *interactive,
                label.as_deref(),
                headers,
                rows,
                height.unwrap_or(TABLE_VISIBLE_ROWS as u16),
                align,
                *border,
                *borders,
                *margin,
                *padding,
                style,
                area,
                buffer,
            );
        }
        Element::Code {
            id,
            text,
            width: code_width,
            height,
            copy,
            style,
        } => {
            render_code(
                context,
                id.as_deref(),
                text,
                *code_width,
                *height,
                *copy,
                style,
                area,
                buffer,
            );
        }
        Element::Number {
            id,
            label,
            placeholder,
            style,
            description,
            help,
            tooltip,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            let focused = context.focused_control == Some(id.as_str());
            let value = match context.app.state(id) {
                Some(ControlState::Number { value, .. }) => *value,
                _ => 0,
            };
            let base = style.apply(context.app.dialog.theme.label());
            let mut y = area.y;
            if let Some(label) = label.as_deref().filter(|label| !label.is_empty()) {
                render_markup_line(buffer, area, area.x, y, label, base);
                y = y.saturating_add(1);
            }
            if y < area.bottom() {
                let line = if focused {
                    format!("{}{}", context.app.dialog.symbols.text_cursor, value)
                } else {
                    value.to_string()
                };
                let input_style = if !context.app.control_enabled(id) {
                    context.app.dialog.theme.muted()
                } else if focused {
                    context.app.dialog.theme.focus()
                } else {
                    style.apply(context.app.dialog.theme.input())
                };
                let input_area = Rect::new(area.x, y, area.width, 1);
                context.mouse_regions.push(MouseRegion {
                    area: input_area,
                    target: MouseTarget::Control(id.clone()),
                });
                buffer.set_style(input_area, input_style);
                buffer.set_stringn(
                    input_area.x,
                    input_area.y,
                    line,
                    area.width as usize,
                    input_style,
                );
                y = y.saturating_add(1);
            }
            if let Some(description) = description
                .as_deref()
                .or(help.as_deref())
                .or_else(|| focused.then_some(tooltip.as_deref()).flatten())
                .or_else(|| (value == 0).then_some(placeholder.as_deref()).flatten())
                .filter(|text| !text.is_empty())
                && y < area.bottom()
            {
                buffer.set_stringn(
                    area.x,
                    y,
                    description,
                    area.width as usize,
                    context.app.dialog.theme.muted(),
                );
            }
        }
        Element::Progress {
            label,
            value,
            max,
            style,
            ..
        } => {
            let ratio = if *max > 0.0 {
                (*value / *max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let line = if let Some(label) = label {
                format!("{label}  {:.0}%", ratio * 100.0)
            } else {
                format!("{:.0}%", ratio * 100.0)
            };
            let style = style.apply(context.app.dialog.theme.accent());
            render_markup_line(buffer, area, area.x, area.y, &line, style);
            let filled = (f64::from(area.width) * ratio).round() as u16;
            if filled > 0 {
                buffer.set_style(Rect::new(area.x, area.y, filled, 1), style);
            }
        }
        Element::Slider {
            id,
            label,
            min,
            max,
            style,
            ..
        } => {
            context.focus_rects.insert(id.clone(), area);
            let value = match context.app.state(id) {
                Some(ControlState::Slider { value, .. }) => *value,
                _ => *min,
            };
            let focused = context.focused_control == Some(id.as_str());
            let editing = context
                .app
                .slider_edit
                .as_ref()
                .filter(|edit| edit.id.as_str() == id.as_str());
            let base = style.apply(context.app.dialog.theme.label());
            let mut line_y = area.y;
            if let Some(label) = label
                && !label.is_empty()
                && area.height > 1
            {
                let line = format!("{label}: {value}");
                render_markup_line(buffer, area, area.x, line_y, &line, base);
                line_y = line_y.saturating_add(1);
            }
            if line_y >= area.bottom() {
                return;
            }
            if let Some(edit) = editing {
                let chars: Vec<char> = edit.buffer.chars().collect();
                let cursor = edit.cursor.min(chars.len());
                let mut display = String::new();
                for (index, character) in chars.iter().enumerate() {
                    if index == cursor {
                        display.push_str(&context.app.dialog.symbols.text_cursor);
                    }
                    display.push(*character);
                }
                if cursor >= chars.len() {
                    display.push_str(&context.app.dialog.symbols.text_cursor);
                }
                let line_area = Rect::new(area.x, line_y, area.width, 1);
                context.mouse_regions.push(MouseRegion {
                    area: line_area,
                    target: MouseTarget::Control(id.clone()),
                });
                let line_style = if focused {
                    context.app.dialog.theme.focus()
                } else {
                    style.apply(context.app.dialog.theme.input())
                };
                buffer.set_style(line_area, line_style);
                buffer.set_stringn(
                    line_area.x,
                    line_area.y,
                    display,
                    line_area.width as usize,
                    line_style,
                );
                return;
            }
            let span = i128::from(*max) - i128::from(*min);
            let progress = if span <= 0 {
                1.0
            } else {
                (i128::from(value) - i128::from(*min)) as f64 / span as f64
            }
            .clamp(0.0, 1.0);
            let value_text = value.to_string();
            let bar_width = (area.width as usize)
                .saturating_sub(value_text.len())
                .saturating_sub(4)
                .max(1);
            let filled = ((bar_width as f64) * progress).round() as usize;
            let bar = format!(
                "{}{}{}{} {value_text}",
                context.app.dialog.symbols.slider_left,
                context
                    .app
                    .dialog
                    .symbols
                    .slider_filled
                    .repeat(filled.min(bar_width)),
                context
                    .app
                    .dialog
                    .symbols
                    .slider_empty
                    .repeat(bar_width.saturating_sub(filled)),
                context.app.dialog.symbols.slider_right,
            );
            let line_area = Rect::new(area.x, line_y, area.width, 1);
            context.mouse_regions.push(MouseRegion {
                area: line_area,
                target: MouseTarget::Control(id.clone()),
            });
            let line_style = if focused {
                context.app.dialog.theme.focus()
            } else {
                style.apply(context.app.dialog.theme.input())
            };
            buffer.set_style(line_area, line_style);
            buffer.set_stringn(
                line_area.x,
                line_area.y,
                bar,
                line_area.width as usize,
                line_style,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_image(
    context: &RenderContext<'_>,
    path: &str,
    width: Option<crate::model::Dimension>,
    fit: ImageFit,
    align: Align,
    valign: VerticalAlign,
    alt: Option<&str>,
    style: &StyleSpec,
    area: Rect,
    buffer: &mut Buffer,
) {
    let base = style.apply(context.inherited_base);
    buffer.set_style(area, base);
    if area.width == 0 || area.height == 0 {
        return;
    }

    let requested_width = width
        .map_or(area.width, |width| width.resolve(area.width))
        .min(area.width)
        .max(1);
    let offset = match align {
        Align::Left => 0,
        Align::Center => area.width.saturating_sub(requested_width) / 2,
        Align::Right => area.width.saturating_sub(requested_width),
    };
    let image_area = Rect {
        x: area.x.saturating_add(offset),
        y: area.y,
        width: requested_width,
        height: area.height,
    };

    match context.app.images.get(path) {
        Some(Ok(loaded)) => {
            let background = color_to_rgb(base.bg.unwrap_or(Color::Reset));
            draw_loaded_image(loaded, image_area, fit, valign, background, &base, buffer);
        }
        Some(Err(error)) => {
            draw_image_error(context, image_area, alt, error, style, buffer);
        }
        None => {
            draw_image_error(
                context,
                image_area,
                alt,
                "image was not loaded",
                style,
                buffer,
            );
        }
    }
}

fn draw_loaded_image(
    loaded: &LoadedImage,
    area: Rect,
    fit: ImageFit,
    valign: VerticalAlign,
    background: [u8; 3],
    base_style: &Style,
    buffer: &mut Buffer,
) {
    let canvas_width = u32::from(area.width);
    let canvas_height = u32::from(area.height).saturating_mul(2);
    let image = &loaded.image;
    if canvas_width == 0 || canvas_height == 0 || image.width() == 0 || image.height() == 0 {
        return;
    }

    let (rendered, x_offset, y_offset) = match fit {
        ImageFit::Contain => {
            let (draw_width, draw_height) =
                contain_size(image.width(), image.height(), canvas_width, canvas_height);
            let rendered = imageops::resize(image, draw_width, draw_height, FilterType::Triangle);
            let x_offset = (canvas_width - draw_width) / 2;
            let y_offset = match valign {
                VerticalAlign::Top => 0,
                VerticalAlign::Center => (canvas_height - draw_height) / 2,
                VerticalAlign::Bottom => canvas_height - draw_height,
            };
            (rendered, x_offset, y_offset)
        }
        ImageFit::Cover => (cover_image(image, canvas_width, canvas_height), 0, 0),
        ImageFit::Stretch => (
            imageops::resize(image, canvas_width, canvas_height, FilterType::Triangle),
            0,
            0,
        ),
    };

    for row in 0..area.height {
        let top_y = u32::from(row).saturating_mul(2);
        let bottom_y = top_y.saturating_add(1);
        for column in 0..area.width {
            let x = u32::from(column);
            let top = pixel_at(&rendered, x, top_y, x_offset, y_offset);
            let bottom = pixel_at(&rendered, x, bottom_y, x_offset, y_offset);
            let cell = &mut buffer[(area.x + column, area.y + row)];
            match (top, bottom) {
                (None, None) => {
                    cell.set_symbol(" ");
                    cell.set_style(*base_style);
                }
                (Some(top), Some(bottom)) => {
                    cell.set_symbol("▀");
                    let top = blend(top, background);
                    let bottom = blend(bottom, background);
                    cell.set_fg(Color::Rgb(top[0], top[1], top[2]));
                    cell.set_bg(Color::Rgb(bottom[0], bottom[1], bottom[2]));
                }
                (Some(top), None) => {
                    cell.set_symbol("▀");
                    let top = blend(top, background);
                    cell.set_fg(Color::Rgb(top[0], top[1], top[2]));
                    cell.set_bg(Color::Rgb(background[0], background[1], background[2]));
                }
                (None, Some(bottom)) => {
                    cell.set_symbol("▄");
                    let bottom = blend(bottom, background);
                    cell.set_fg(Color::Rgb(bottom[0], bottom[1], bottom[2]));
                    cell.set_bg(Color::Rgb(background[0], background[1], background[2]));
                }
            }
        }
    }
}

fn contain_size(
    image_width: u32,
    image_height: u32,
    canvas_width: u32,
    canvas_height: u32,
) -> (u32, u32) {
    let scale =
        (canvas_width as f64 / image_width as f64).min(canvas_height as f64 / image_height as f64);
    let width = ((image_width as f64 * scale).round() as u32).clamp(1, canvas_width);
    let height = ((image_height as f64 * scale).round() as u32).clamp(1, canvas_height);
    (width, height)
}

fn cover_image(image: &RgbaImage, canvas_width: u32, canvas_height: u32) -> RgbaImage {
    let image_width = image.width();
    let image_height = image.height();
    let canvas_aspect = canvas_width as f64 / canvas_height as f64;
    let image_aspect = image_width as f64 / image_height as f64;
    let cropped = if image_aspect > canvas_aspect {
        let width = ((image_height as f64 * canvas_aspect).round() as u32).clamp(1, image_width);
        let x = (image_width - width) / 2;
        imageops::crop_imm(image, x, 0, width, image_height).to_image()
    } else {
        let height = ((image_width as f64 / canvas_aspect).round() as u32).clamp(1, image_height);
        let y = (image_height - height) / 2;
        imageops::crop_imm(image, 0, y, image_width, height).to_image()
    };
    imageops::resize(&cropped, canvas_width, canvas_height, FilterType::Triangle)
}

fn pixel_at(
    image: &RgbaImage,
    canvas_x: u32,
    canvas_y: u32,
    x_offset: u32,
    y_offset: u32,
) -> Option<[u8; 4]> {
    let x = canvas_x.checked_sub(x_offset)?;
    let y = canvas_y.checked_sub(y_offset)?;
    if x >= image.width() || y >= image.height() {
        return None;
    }
    let pixel = image.get_pixel(x, y);
    Some([pixel[0], pixel[1], pixel[2], pixel[3]])
}

fn blend(pixel: [u8; 4], background: [u8; 3]) -> [u8; 3] {
    let alpha = u32::from(pixel[3]);
    let inverse = 255_u32.saturating_sub(alpha);
    [
        ((u32::from(pixel[0]) * alpha + u32::from(background[0]) * inverse) / 255) as u8,
        ((u32::from(pixel[1]) * alpha + u32::from(background[1]) * inverse) / 255) as u8,
        ((u32::from(pixel[2]) * alpha + u32::from(background[2]) * inverse) / 255) as u8,
    ]
}

fn color_to_rgb(color: Color) -> [u8; 3] {
    match color {
        Color::Rgb(red, green, blue) => [red, green, blue],
        Color::Black => [0, 0, 0],
        Color::Red => [128, 0, 0],
        Color::Green => [0, 128, 0],
        Color::Yellow => [128, 128, 0],
        Color::Blue => [0, 0, 128],
        Color::Magenta => [128, 0, 128],
        Color::Cyan => [0, 128, 128],
        Color::Gray => [192, 192, 192],
        Color::DarkGray => [128, 128, 128],
        Color::LightRed => [255, 0, 0],
        Color::LightGreen => [0, 255, 0],
        Color::LightYellow => [255, 255, 0],
        Color::LightBlue => [0, 0, 255],
        Color::LightMagenta => [255, 0, 255],
        Color::LightCyan => [0, 255, 255],
        Color::White => [255, 255, 255],
        _ => [0, 0, 0],
    }
}

fn draw_image_error(
    context: &RenderContext<'_>,
    area: Rect,
    alt: Option<&str>,
    error: &str,
    style: &StyleSpec,
    buffer: &mut Buffer,
) {
    let message = match alt {
        Some(alt) if !alt.is_empty() => format!("{alt}\n{error}"),
        _ => format!("image: {error}"),
    };
    let paragraph = Paragraph::new(message)
        .style(style.apply(context.app.dialog.theme.muted()))
        .wrap(Wrap { trim: false });
    paragraph.render(area, buffer);
}

fn render_row(
    context: &mut RenderContext<'_>,
    children: &[Element],
    area: Rect,
    gap: u16,
    justify: Justify,
    align: CrossAlign,
    buffer: &mut Buffer,
) {
    if children.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let widths = split_child_widths(children, area.width, gap);
    let total: u16 = widths.iter().copied().sum::<u16>()
        + gap.saturating_mul(widths.len().saturating_sub(1) as u16);
    let extra = area.width.saturating_sub(total);
    let (mut x, gap_extra) = justify_offsets(extra, widths.len(), justify);
    x = area.x.saturating_add(x);
    let gap = gap.saturating_add(gap_extra);
    for (child, width) in children.iter().zip(widths) {
        if width == 0 {
            continue;
        }
        let child_h = element_height(child, width).min(area.height);
        let (y, h) = cross_place(area.y, area.height, child_h, align);
        render_element(context, child, Rect::new(x, y, width, h), buffer);
        x = x.saturating_add(width).saturating_add(gap);
    }
}

fn render_wrapped_row(
    context: &mut RenderContext<'_>,
    children: &[Element],
    area: Rect,
    gap: u16,
    justify: Justify,
    align: CrossAlign,
    buffer: &mut Buffer,
) {
    let lines = wrapped_row_lines(children, area.width, gap);
    let mut y = area.y;
    for (start, widths, line_height) in lines {
        if y >= area.bottom() {
            break;
        }
        let total = widths.iter().copied().sum::<u16>()
            + gap.saturating_mul(widths.len().saturating_sub(1) as u16);
        let (mut x, gap_extra) =
            justify_offsets(area.width.saturating_sub(total), widths.len(), justify);
        x = area.x.saturating_add(x);
        let actual_gap = gap.saturating_add(gap_extra);
        for (child, child_width) in children[start..start + widths.len()].iter().zip(widths) {
            let height = element_height(child, child_width).min(area.bottom().saturating_sub(y));
            let (child_y, child_height) = cross_place(
                y,
                line_height.min(area.bottom().saturating_sub(y)),
                height,
                align,
            );
            render_element(
                context,
                child,
                Rect::new(x, child_y, child_width, child_height),
                buffer,
            );
            x = x.saturating_add(child_width).saturating_add(actual_gap);
        }
        y = y.saturating_add(line_height).saturating_add(gap);
    }
}

fn wrapped_row_lines(children: &[Element], width: u16, gap: u16) -> Vec<(usize, Vec<u16>, u16)> {
    let mut result = Vec::new();
    let mut start = 0usize;
    let mut widths = Vec::new();
    let mut used = 0u16;
    let mut height = 0u16;
    for (index, child) in children.iter().enumerate() {
        let desired = match child {
            Element::Box {
                width: Some(size), ..
            }
            | Element::Spacer {
                width: Some(size), ..
            } => size.resolve(width),
            _ => (width / children.len().max(1) as u16).max(1),
        }
        .min(width.max(1));
        let needed = desired.saturating_add(if widths.is_empty() { 0 } else { gap });
        if !widths.is_empty() && used.saturating_add(needed) > width {
            result.push((start, std::mem::take(&mut widths), height));
            start = index;
            used = 0;
            height = 0;
        }
        if !widths.is_empty() {
            used = used.saturating_add(gap);
        }
        used = used.saturating_add(desired);
        widths.push(desired);
        height = height.max(element_height(child, desired));
    }
    if !widths.is_empty() {
        result.push((start, widths, height));
    }
    result
}

fn render_column(
    context: &mut RenderContext<'_>,
    children: &[Element],
    area: Rect,
    gap: u16,
    justify: Justify,
    align: CrossAlign,
    buffer: &mut Buffer,
) {
    if children.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let heights: Vec<u16> = children
        .iter()
        .map(|child| element_height(child, area.width))
        .collect();
    let flex_total: u16 = children
        .iter()
        .map(|child| match child {
            Element::Box {
                flex, width: None, ..
            } if *flex > 0 => *flex,
            Element::Spacer { flex, .. } => *flex,
            _ => 0,
        })
        .sum();
    let base_total: u16 = heights.iter().copied().sum::<u16>()
        + gap.saturating_mul(children.len().saturating_sub(1) as u16);
    let extra = area.height.saturating_sub(base_total);
    let (mut y, gap_extra) = if flex_total > 0 {
        (0, 0)
    } else {
        justify_offsets(extra, children.len(), justify)
    };
    y = area.y.saturating_add(y);
    let gap = gap.saturating_add(gap_extra);

    let mut flex_used: u16 = 0;
    let mut flex_seen: u16 = 0;
    for (i, (child, mut height)) in children.iter().zip(heights.iter().copied()).enumerate() {
        let flex = match child {
            Element::Box {
                flex, width: None, ..
            }
            | Element::Spacer {
                flex, width: None, ..
            } => *flex,
            _ => 0,
        };
        if flex > 0 && flex_total > 0 {
            flex_seen = flex_seen.saturating_add(flex);
            let share = if flex_seen == flex_total {
                extra.saturating_sub(flex_used)
            } else {
                ((u32::from(extra) * u32::from(flex)) / u32::from(flex_total)) as u16
            };
            flex_used = flex_used.saturating_add(share);
            height = height.saturating_add(share);
        }
        if height == 0 {
            continue;
        }
        let remaining = area.bottom().saturating_sub(y);
        if remaining == 0 {
            break;
        }
        let height = height.min(remaining);
        let (x, w) = cross_place_h(area.x, area.width, child, align);
        render_element(context, child, Rect::new(x, y, w, height), buffer);
        y = y.saturating_add(height).saturating_add(gap);
        let _ = i;
    }
}

fn justify_offsets(extra: u16, count: usize, justify: Justify) -> (u16, u16) {
    if count == 0 {
        return (0, 0);
    }
    match justify {
        Justify::Start => (0, 0),
        Justify::Center => (extra / 2, 0),
        Justify::End => (extra, 0),
        Justify::SpaceBetween => {
            if count <= 1 {
                (0, 0)
            } else {
                (0, extra / (count as u16 - 1))
            }
        }
        Justify::SpaceAround => {
            let slot = extra / count as u16;
            (slot / 2, slot)
        }
    }
}

fn cross_place(origin: u16, available: u16, size: u16, align: CrossAlign) -> (u16, u16) {
    let size = size.min(available);
    match align {
        CrossAlign::Stretch | CrossAlign::Start => (
            origin,
            if matches!(align, CrossAlign::Stretch) {
                available
            } else {
                size
            },
        ),
        CrossAlign::Center => (origin + (available.saturating_sub(size)) / 2, size),
        CrossAlign::End => (origin + available.saturating_sub(size), size),
    }
}

fn cross_place_h(origin: u16, available: u16, _child: &Element, align: CrossAlign) -> (u16, u16) {
    let size = available;
    match align {
        CrossAlign::Stretch | CrossAlign::Start => (origin, size),
        CrossAlign::Center => (origin, size),
        CrossAlign::End => (origin, size),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_grid(
    context: &mut RenderContext<'_>,
    children: &[Element],
    area: Rect,
    columns: u16,
    column_gap: u16,
    row_gap: u16,
    row_height: Option<u16>,
    buffer: &mut Buffer,
) {
    let columns = columns.max(1);
    let widths = split_widths(area.width, usize::from(columns), column_gap);
    let mut y = area.y;
    for row in children.chunks(usize::from(columns)) {
        let natural = row
            .iter()
            .zip(&widths)
            .map(|(child, width)| element_height(child, *width))
            .max()
            .unwrap_or(0);
        let row_height = row_height.unwrap_or(natural);
        if row_height == 0 {
            continue;
        }
        let remaining = area.bottom().saturating_sub(y);
        if remaining == 0 {
            break;
        }
        let row_height = row_height.min(remaining);
        let mut x = area.x;
        for (child, width) in row.iter().zip(&widths) {
            if *width == 0 {
                continue;
            }
            render_element(context, child, Rect::new(x, y, *width, row_height), buffer);
            x = x.saturating_add(*width).saturating_add(column_gap);
        }
        y = y.saturating_add(row_height).saturating_add(row_gap);
    }
}

fn draw_buttons(
    buffer: &mut Buffer,
    frame_area: Rect,
    area: Rect,
    app: &mut App,
    has_focus: bool,
    mouse_regions: &mut Vec<MouseRegion>,
) {
    let count = first_inline_button_index(&app.dialog.children).unwrap_or(app.dialog.buttons.len());
    let buttons: Vec<crate::model::ButtonSpec> =
        app.dialog.buttons[..count.min(app.dialog.buttons.len())].to_vec();
    let align = app.dialog.buttons_align;
    draw_buttons_with(
        buffer,
        frame_area,
        area,
        app,
        &buttons,
        0,
        align,
        has_focus,
        mouse_regions,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_buttons_inline(
    buffer: &mut Buffer,
    area: Rect,
    app: &App,
    buttons: &[crate::model::ButtonSpec],
    base: usize,
    align: Align,
    has_focus: bool,
    mouse_regions: &mut Vec<MouseRegion>,
) {
    let labels: Vec<String> = buttons
        .iter()
        .map(|button| {
            let suffix = if button.menu.is_empty() { "" } else { "▾" };
            format!(
                "{}{}{}{}",
                app.dialog.symbols.button_left,
                button.label,
                suffix,
                app.dialog.symbols.button_right
            )
        })
        .collect();
    let widths: Vec<u16> = labels
        .iter()
        .map(|label| markup::visible_width(label).try_into().unwrap_or(u16::MAX))
        .collect();
    let gap = 2_u16;
    let total = widths
        .iter()
        .copied()
        .sum::<u16>()
        .saturating_add(gap.saturating_mul(widths.len().saturating_sub(1) as u16));
    let mut x = match align {
        Align::Left => area.x,
        Align::Center => area.x.saturating_add(area.width.saturating_sub(total) / 2),
        Align::Right => area.right().saturating_sub(total).max(area.x),
    };
    for (local_index, (label, width)) in labels.into_iter().zip(widths).enumerate() {
        let index = base + local_index;
        if width == 0 || x >= area.right() {
            break;
        }
        let width = width.min(area.right().saturating_sub(x));
        let Some(button) = buttons.get(local_index) else {
            break;
        };
        let focused = has_focus && app.focused_button() == Some(index);
        let mut style = match button.kind {
            ButtonKind::Normal => Style::default().fg(app.dialog.theme.foreground.0),
            ButtonKind::Primary => app.dialog.theme.accent().add_modifier(Modifier::BOLD),
            ButtonKind::Danger => Style::default()
                .fg(app.dialog.theme.danger.0)
                .add_modifier(Modifier::BOLD),
        };
        style = button.label_style.apply(style);
        if focused {
            style = app.dialog.theme.focus();
        }
        let button_area = Rect::new(x, area.y, width, 1);
        mouse_regions.push(MouseRegion {
            area: button_area,
            target: MouseTarget::Button(index),
        });
        buffer.set_style(button_area, style);
        if focused {
            render_plain_line(buffer, button_area, x, area.y, &label, style);
        } else {
            render_markup_line(buffer, button_area, x, area.y, &label, style);
        }
        x = x.saturating_add(width).saturating_add(gap);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_buttons_with(
    buffer: &mut Buffer,
    frame_area: Rect,
    area: Rect,
    app: &mut App,
    buttons: &[crate::model::ButtonSpec],
    base: usize,
    align: Align,
    has_focus: bool,
    mouse_regions: &mut Vec<MouseRegion>,
) {
    draw_buttons_inline(
        buffer,
        area,
        app,
        buttons,
        base,
        align,
        has_focus,
        mouse_regions,
    );
    if let Some(open) = app.menu.clone()
        && open.button >= base
        && open.button < base + buttons.len()
    {
        draw_button_menu(buffer, frame_area, area, app, &open, mouse_regions);
    }
}

fn draw_button_menu(
    buffer: &mut Buffer,
    frame_area: Rect,
    footer_area: Rect,
    app: &mut App,
    open: &OpenMenu,
    mouse_regions: &mut Vec<MouseRegion>,
) {
    let Some(button) = app.dialog.buttons.get(open.button) else {
        app.menu = None;
        return;
    };
    if button.menu.is_empty() {
        app.menu = None;
        return;
    }
    let max_label = button
        .menu
        .iter()
        .map(|item| markup::visible_width(&item.label))
        .max()
        .unwrap_or(0);
    let width = (max_label as u16)
        .saturating_add(5)
        .max(10)
        .min(frame_area.width.max(1));
    let height = (button.menu.len() as u16)
        .saturating_add(2)
        .min(frame_area.height);
    let x = footer_area
        .right()
        .saturating_sub(width)
        .min(frame_area.right().saturating_sub(width))
        .max(frame_area.x);
    let y = footer_area.y.saturating_sub(height).max(frame_area.y);
    let popup = Rect::new(x, y, width, height);

    Clear.render(popup, buffer);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(BorderStyle::Rounded.as_border_set())
        .border_style(app.dialog.theme.border())
        .style(app.dialog.theme.base());
    block.render(popup, buffer);

    for (index, item) in button.menu.iter().enumerate() {
        let row_y = popup.y.saturating_add(1).saturating_add(index as u16);
        if row_y >= popup.bottom().saturating_sub(1) {
            break;
        }
        let selected = index == open.selected;
        let style = if selected {
            app.dialog.theme.focus()
        } else {
            match item.kind {
                crate::model::ButtonKind::Danger => Style::default()
                    .fg(app.dialog.theme.danger.0)
                    .bg(app.dialog.theme.background.0),
                _ => app.dialog.theme.base(),
            }
        };
        let row = Rect::new(
            popup.x.saturating_add(1),
            row_y,
            popup.width.saturating_sub(2),
            1,
        );
        buffer.set_style(row, style);
        let marker = if selected { "▸ " } else { "  " };
        let line = format!("{marker}{}", item.label);
        if selected {
            render_plain_line(buffer, row, row.x, row_y, &line, style);
        } else {
            render_markup_line(buffer, row, row.x, row_y, &line, style);
        }
        mouse_regions.push(MouseRegion {
            area: row,
            target: MouseTarget::MenuItem {
                button: open.button,
                index,
            },
        });
    }
    app.menu = Some(OpenMenu {
        button: open.button,
        selected: open.selected,
        area: popup,
    });
}

fn children_height(children: &[Element], width: u16, direction: Direction, gap: u16) -> u16 {
    match direction {
        Direction::Column => children
            .iter()
            .map(|child| element_height(child, width))
            .fold(0_u16, |total, height| {
                if total == 0 {
                    height
                } else {
                    total.saturating_add(gap).saturating_add(height)
                }
            }),
        Direction::Row => {
            let widths = split_child_widths(children, width, gap);
            children
                .iter()
                .zip(widths)
                .map(|(child, width)| element_height(child, width))
                .max()
                .unwrap_or(0)
        }
    }
}

fn code_lines(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = vec![String::new()];
    let mut used = 0usize;
    for character in text.chars() {
        if character == '\n' {
            lines.push(String::new());
            used = 0;
            continue;
        }
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0).max(1);
        if used > 0 && used + character_width > width {
            lines.push(String::new());
            used = 0;
        }
        lines.last_mut().expect("code has a line").push(character);
        used += character_width;
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn render_code(
    context: &mut RenderContext<'_>,
    id: Option<&str>,
    text: &str,
    requested_width: Option<crate::model::Dimension>,
    requested_height: Option<u16>,
    copy: bool,
    style: &StyleSpec,
    area: Rect,
    buffer: &mut Buffer,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = requested_width
        .map_or(area.width, |value| {
            value.resolve(area.width).min(area.width)
        })
        .max(1);
    let x = area.x;
    let mut y = area.y;
    if copy {
        let label = "[ copy ]";
        let button_width = (UnicodeWidthStr::width(label) as u16).min(width);
        let button_x = x.saturating_add(width.saturating_sub(button_width));
        let button_area = Rect::new(button_x, y, button_width, 1);
        context.mouse_regions.push(MouseRegion {
            area: button_area,
            target: MouseTarget::CodeCopy(text.to_owned()),
        });
        buffer.set_stringn(
            button_x,
            y,
            label,
            button_width as usize,
            context.app.dialog.theme.muted(),
        );
        y = y.saturating_add(1);
    }
    let content_height = area.bottom().saturating_sub(y);
    let viewport_width = width.min(area.right().saturating_sub(x));
    let mut code_width = viewport_width;
    let mut lines = code_lines(text, code_width as usize);
    let visible = requested_height
        .unwrap_or(content_height)
        .min(content_height);
    let show_scrollbar =
        context.app.dialog.scrollbar && code_width > 1 && lines.len() > visible as usize;
    if show_scrollbar {
        code_width -= 1;
        lines = code_lines(text, code_width as usize);
    }
    let max_scroll = lines.len().saturating_sub(visible as usize) as u16;
    let offset = id
        .and_then(|id| context.app.container_scroll.get(&format!("__code:{id}")))
        .copied()
        .unwrap_or(0)
        .min(max_scroll) as usize;
    if let Some(id) = id {
        context.mouse_regions.push(MouseRegion {
            area: Rect::new(x, y, viewport_width, content_height),
            target: MouseTarget::ScrollBox(format!("__code:{id}")),
        });
        context.scroll_containers.insert(
            format!("__code:{id}"),
            ScrollContainerInfo {
                parent: context.current_scroll_parent.clone(),
                viewport: Rect::new(x, y, viewport_width, visible),
                content_height: lines.len().min(u16::MAX as usize) as u16,
            },
        );
    }
    let base = style.apply(context.app.dialog.theme.input());
    let punctuation = context.app.dialog.theme.muted();
    for (line_index, line) in lines.iter().skip(offset).take(visible as usize).enumerate() {
        let mut cell_x = x;
        for character in line.chars() {
            if cell_x >= x.saturating_add(code_width) {
                break;
            }
            let char_width = UnicodeWidthChar::width(character).unwrap_or(0).max(1) as u16;
            let special = "<>:;\"'()[]{}\\|`".contains(character);
            buffer.set_stringn(
                cell_x,
                y + line_index as u16,
                character.to_string(),
                char_width as usize,
                if special { punctuation } else { base },
            );
            cell_x = cell_x.saturating_add(char_width);
        }
    }
    if lines.len() > offset.saturating_add(visible as usize) && code_width > 0 && content_height > 0
    {
        buffer.set_stringn(
            x.saturating_add(code_width).saturating_sub(1),
            y.saturating_add(visible).saturating_sub(1),
            "↓",
            1,
            punctuation,
        );
    }
    if show_scrollbar {
        draw_scrollbar(
            buffer,
            Rect::new(x.saturating_add(code_width), y, 1, visible),
            offset.min(u16::MAX as usize) as u16,
            lines.len().min(u16::MAX as usize) as u16,
            punctuation,
            context.app.dialog.theme.accent(),
        );
    }
}

fn element_height(element: &Element, width: u16) -> u16 {
    let key = (std::ptr::from_ref(element) as usize, width);
    if let Some(height) = HEIGHT_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .and_then(|entries| entries.get(&key).copied())
    }) {
        return height;
    }
    let height = element_height_uncached(element, width);
    HEIGHT_CACHE.with(|cache| {
        if let Some(entries) = cache.borrow_mut().as_mut() {
            entries.insert(key, height);
        }
    });
    height
}

fn element_height_uncached(element: &Element, width: u16) -> u16 {
    match element {
        Element::Label { text, .. } => wrapped_height(&markup::strip_markup(text), width),
        Element::Separator { .. } => 1,
        Element::Spacer {
            height,
            flex,
            width,
        } => {
            // flex spacers take up no natural height; they expand in column layout.
            if *flex > 0 && width.is_none() {
                0
            } else {
                *height
            }
        }
        Element::Image { height, .. } => *height,
        Element::Code {
            text,
            width: code_width,
            height,
            copy,
            ..
        } => {
            let code_width = code_width
                .map_or(width, |value| value.resolve(width).min(width))
                .max(1);
            let wrapped = code_lines(text, code_width as usize).len() as u16;
            height
                .unwrap_or(wrapped.max(1))
                .saturating_add(u16::from(*copy))
        }
        Element::ShapeGraph {
            height,
            legend,
            items,
            ..
        } => graphs::shape_graph_height(*height, *legend, items),
        Element::BarGraph {
            direction,
            height,
            bars,
            ..
        } => graphs::bar_graph_height(*direction, *height, bars),
        Element::LineGraph { height, label, .. } => {
            graphs::line_graph_height(*height, label.as_deref())
        }
        Element::Layout { .. } => layout_natural_height(element, width),
        Element::Footer { .. } => footer_natural_height(element, width),
        Element::Box {
            direction,
            border,
            borders,
            padding,
            gap,
            height: fixed_height,
            children,
            ..
        } => {
            if let Some(height) = fixed_height {
                return *height;
            }
            let sides = layout_border_sides(*border, *borders);
            let border_height = u16::from(sides.contains(Borders::TOP))
                .saturating_add(u16::from(sides.contains(Borders::BOTTOM)));
            let horizontal = u16::from(sides.contains(Borders::LEFT))
                .saturating_add(u16::from(sides.contains(Borders::RIGHT)));
            let inner_width = width
                .saturating_sub(horizontal)
                .saturating_sub(padding.saturating_mul(2))
                .max(1);
            let content = children_height(children, inner_width, *direction, *gap).saturating_add(
                if matches!(element, Element::Box { search, .. } if *search != SearchMode::None) {
                    1
                } else {
                    0
                },
            );
            content
                .saturating_add(border_height)
                .saturating_add(padding.saturating_mul(2))
        }
        Element::Row {
            gap,
            wrap,
            children,
            ..
        } => {
            if *wrap {
                wrapped_row_lines(children, width, *gap)
                    .into_iter()
                    .map(|(_, _, height)| height)
                    .fold(0u16, |total, height| {
                        if total == 0 {
                            height
                        } else {
                            total.saturating_add(*gap).saturating_add(height)
                        }
                    })
            } else {
                children_height(children, width, Direction::Row, *gap)
            }
        }
        Element::Column { gap, children, .. } => {
            children_height(children, width, Direction::Column, *gap)
        }
        Element::Grid {
            columns,
            column_gap,
            row_gap,
            row_height,
            children,
        } => {
            let columns = (*columns).max(1) as usize;
            let widths = split_widths(width, columns, *column_gap);
            let mut total = 0_u16;
            let mut rows = 0_u16;
            for row in children.chunks(columns) {
                let natural = row
                    .iter()
                    .zip(&widths)
                    .map(|(child, child_width)| element_height(child, *child_width))
                    .max()
                    .unwrap_or(0);
                let row_h = row_height.unwrap_or(natural);
                if row_h == 0 {
                    continue;
                }
                if rows > 0 {
                    total = total.saturating_add(*row_gap);
                }
                total = total.saturating_add(row_h);
                rows = rows.saturating_add(1);
            }
            total
        }
        Element::Checkbox { meta, .. } => 1_u16.saturating_add(u16::from(
            meta.description.is_some() || meta.help.is_some() || meta.tooltip.is_some(),
        )),
        Element::Radio { label, options, .. } => {
            u16::from(label.as_ref().is_some_and(|label| !label.is_empty()))
                .saturating_add(options.len().max(1) as u16)
        }
        Element::Text {
            label,
            meta,
            kind,
            rows,
            ..
        } => (match kind {
            TextKind::Textarea => *rows,
            TextKind::Date => *rows,
            _ => 1,
        })
        .saturating_add(u16::from(
            label.as_ref().is_some_and(|label| !label.is_empty()),
        ))
        .saturating_add(u16::from(meta.description.is_some() || meta.help.is_some())),
        Element::Number {
            label, description, ..
        } => 1_u16
            .saturating_add(u16::from(
                label.as_ref().is_some_and(|label| !label.is_empty()),
            ))
            .saturating_add(u16::from(
                description.as_ref().is_some_and(|text| !text.is_empty()),
            )),
        Element::Progress { label, .. } => 1_u16.saturating_add(u16::from(
            label.as_ref().is_some_and(|label| !label.is_empty()),
        )),
        Element::Select {
            label,
            options,
            search,
            dropdown,
            max_items,
            ..
        } => {
            if *dropdown {
                return u16::from(label.as_ref().is_some_and(|label| !label.is_empty())) + 1;
            }
            u16::from(label.as_ref().is_some_and(|label| !label.is_empty()))
                + u16::from(*search != crate::model::SearchMode::None)
                + options.len().clamp(1, select_limit(*max_items)) as u16
        }
        Element::Table {
            label,
            headers,
            rows,
            height,
            margin,
            padding,
            border,
            borders,
            ..
        } => {
            let margin = margin.edges();
            let padding = padding.edges();
            let draw_border = !matches!(border, BorderStyle::None);
            let border_vertical = match borders {
                TableBorders::All | TableBorders::Horizontal => 2,
                TableBorders::Top | TableBorders::Bottom => 1,
                _ => 0,
            };
            u16::from(label.as_ref().is_some_and(|label| !label.is_empty()))
                .saturating_add(u16::from(!headers.is_empty()))
                .saturating_add(
                    rows.len()
                        .min(height.unwrap_or(TABLE_VISIBLE_ROWS as u16) as usize)
                        as u16,
                )
                .saturating_add(margin.top)
                .saturating_add(margin.bottom)
                .saturating_add(padding.top)
                .saturating_add(padding.bottom)
                .saturating_add(if draw_border { border_vertical } else { 0 })
        }
        Element::Slider { label, .. } => 1_u16.saturating_add(u16::from(
            label.as_ref().is_some_and(|label| !label.is_empty()),
        )),
    }
}

/// Split a row between fixed-width boxes and flexible siblings. A box with a
/// `width` keeps that width (as far as the row allows) and the remaining
/// children share the rest evenly.
fn pad_cell(text: &str, width: usize, align: Align) -> String {
    let pad = width.saturating_sub(markup::visible_width(text));
    match align {
        Align::Left => format!("{text}{}", " ".repeat(pad)),
        Align::Right => format!("{}{text}", " ".repeat(pad)),
        Align::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
    }
}

fn table_inner_area(
    outer_area: Rect,
    border: BorderStyle,
    borders: TableBorders,
    margin: SpacingSides,
    padding: SpacingSides,
) -> Rect {
    let area = Rect::new(
        outer_area.x.saturating_add(margin.left),
        outer_area.y.saturating_add(margin.top),
        outer_area
            .width
            .saturating_sub(margin.left.saturating_add(margin.right)),
        outer_area
            .height
            .saturating_sub(margin.top.saturating_add(margin.bottom)),
    );
    let sides = match borders {
        TableBorders::None => Borders::NONE,
        TableBorders::All => Borders::ALL,
        TableBorders::Horizontal => Borders::TOP | Borders::BOTTOM,
        TableBorders::Vertical => Borders::LEFT | Borders::RIGHT,
        TableBorders::Top => Borders::TOP,
        TableBorders::Right => Borders::RIGHT,
        TableBorders::Bottom => Borders::BOTTOM,
        TableBorders::Left => Borders::LEFT,
    };
    let sides = if matches!(border, BorderStyle::None) {
        Borders::NONE
    } else {
        sides
    };
    let content = Block::default().borders(sides).inner(area);
    Rect::new(
        content.x.saturating_add(padding.left),
        content.y.saturating_add(padding.top),
        content
            .width
            .saturating_sub(padding.left.saturating_add(padding.right)),
        content
            .height
            .saturating_sub(padding.top.saturating_add(padding.bottom)),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_table(
    context: &mut RenderContext<'_>,
    id: &str,
    interactive: bool,
    label: Option<&str>,
    headers: &[String],
    rows: &[crate::model::TableRow],
    visible_rows: u16,
    align: &[Align],
    border: BorderStyle,
    borders: TableBorders,
    margin: Spacing,
    padding: Spacing,
    style: &StyleSpec,
    outer_area: Rect,
    buffer: &mut Buffer,
) {
    let margin = margin.edges();
    let padding = padding.edges();
    let area = Rect::new(
        outer_area.x.saturating_add(margin.left),
        outer_area.y.saturating_add(margin.top),
        outer_area
            .width
            .saturating_sub(margin.left.saturating_add(margin.right)),
        outer_area
            .height
            .saturating_sub(margin.top.saturating_add(margin.bottom)),
    );
    let sides = match borders {
        TableBorders::None => Borders::NONE,
        TableBorders::All => Borders::ALL,
        TableBorders::Horizontal => Borders::TOP | Borders::BOTTOM,
        TableBorders::Vertical => Borders::LEFT | Borders::RIGHT,
        TableBorders::Top => Borders::TOP,
        TableBorders::Right => Borders::RIGHT,
        TableBorders::Bottom => Borders::BOTTOM,
        TableBorders::Left => Borders::LEFT,
    };
    let sides = if matches!(border, BorderStyle::None) {
        Borders::NONE
    } else {
        sides
    };
    let block = Block::default()
        .borders(sides)
        .border_set(border.as_border_set())
        .border_style(style.apply(context.app.dialog.theme.border()));
    block.render(area, buffer);
    let area = table_inner_area(outer_area, border, borders, margin, padding);
    if interactive {
        context.focus_rects.insert(id.to_owned(), area);
    }
    let focused = interactive && context.focused_control == Some(id);
    let base = style.apply(context.app.dialog.theme.label());
    let current = match context.app.state(id) {
        Some(ControlState::Choice { selected, .. }) => *selected,
        _ => 0,
    };
    let visible_options = context.visible_options.get(id);
    let original = |display: usize| {
        visible_options
            .and_then(|indexes| indexes.get(display).copied())
            .unwrap_or(display)
    };
    let total = rows.len();
    let current_display = match visible_options {
        Some(indexes) => indexes
            .iter()
            .position(|index| *index == current)
            .unwrap_or(0),
        None => current.min(total.saturating_sub(1)),
    };
    let window = (visible_rows as usize).max(1);
    let mut line_y = area.y;
    if let Some(label) = label
        && !label.is_empty()
        && line_y < area.bottom()
    {
        let heading = if total > window {
            format!(
                "{label}  [{}/{}]",
                current_display.saturating_add(1).min(total),
                total
            )
        } else {
            label.to_owned()
        };
        render_markup_line(
            buffer,
            Rect::new(
                area.x,
                area.y,
                area.width,
                area.bottom().saturating_sub(area.y),
            ),
            area.x,
            line_y,
            &heading,
            base,
        );
        line_y = line_y.saturating_add(1);
    }
    if area.width == 0 || headers.is_empty() {
        return;
    }
    let cols = headers.len();
    let col_align = |col: usize| align.get(col).copied().unwrap_or(Align::Left);
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| markup::visible_width(header))
        .collect();
    for row in rows {
        for (col, cell) in row.cells.iter().enumerate() {
            if let Some(width) = widths.get_mut(col) {
                *width = (*width).max(markup::visible_width(cell));
            }
        }
    }
    // Reserve two cells for the selection marker and two spaces per gutter.
    let marker_width = if interactive {
        UnicodeWidthStr::width(context.app.dialog.symbols.select_selected.as_str()).max(
            UnicodeWidthStr::width(context.app.dialog.symbols.select_unselected.as_str()),
        ) + 1
    } else {
        0
    };
    let gutter_width = 2 * cols.saturating_sub(1);
    let budget = (area.width as usize)
        .saturating_sub(marker_width)
        .saturating_sub(gutter_width)
        .max(cols);
    let natural: usize = widths.iter().sum();
    if natural > budget {
        let mut excess = natural - budget;
        while excess > 0 {
            let widest = widths
                .iter()
                .enumerate()
                .max_by_key(|(_, width)| *width)
                .map(|(index, _)| index);
            let Some(index) = widest else { break };
            if widths[index] <= 1 {
                break;
            }
            widths[index] -= 1;
            excess -= 1;
        }
    }

    let format_row = |cells: &[String]| -> String {
        let mut line = String::new();
        for (col, width) in widths.iter().enumerate() {
            if col > 0 {
                line.push_str("  ");
            }
            let text = cells.get(col).map(String::as_str).unwrap_or("");
            line.push_str(&pad_cell(text, *width, col_align(col)));
        }
        line
    };
    let header_style = context.app.dialog.theme.accent();
    if line_y < area.bottom() {
        buffer.set_style(Rect::new(area.x, line_y, area.width, 1), header_style);
        let header = if interactive {
            format!("{}{}", " ".repeat(marker_width), format_row(headers))
        } else {
            format_row(headers)
        };
        render_markup_line(
            buffer,
            Rect::new(area.x, line_y, area.width, 1),
            area.x,
            line_y,
            &header,
            header_style,
        );
        line_y = line_y.saturating_add(1);
    }
    let visible = window.min(total);
    let start = if total <= visible {
        0
    } else {
        current_display
            .saturating_sub(visible / 2)
            .min(total - visible)
    };
    for display in start..start + visible {
        if line_y >= area.bottom() {
            break;
        }
        let index = original(display);
        let marker = if !interactive {
            ""
        } else if index == current {
            &context.app.dialog.symbols.select_selected
        } else {
            &context.app.dialog.symbols.select_unselected
        };
        let line = if interactive {
            format!("{marker} {}", format_row(&rows[index].cells))
        } else {
            format_row(&rows[index].cells)
        };
        let line_style = if interactive && focused && index == current {
            context.app.dialog.theme.focus()
        } else if index == current {
            context.app.dialog.theme.accent()
        } else {
            base
        };
        let line_area = Rect::new(area.x, line_y, area.width, 1);
        if interactive {
            context.mouse_regions.push(MouseRegion {
                area: line_area,
                target: MouseTarget::ChoiceOption {
                    id: id.to_owned(),
                    index,
                },
            });
        }
        buffer.set_style(line_area, line_style);
        if interactive && index == current {
            render_plain_line(
                buffer,
                line_area,
                line_area.x,
                line_area.y,
                &line,
                line_style,
            );
        } else {
            render_markup_line(
                buffer,
                line_area,
                line_area.x,
                line_area.y,
                &line,
                line_style,
            );
        }
        if area.width > 0 {
            if display == start && start > 0 {
                buffer.set_stringn(
                    area.right().saturating_sub(1),
                    line_y,
                    &context.app.dialog.symbols.scroll_up,
                    1,
                    context.app.dialog.theme.muted(),
                );
            }
            if display == start + visible - 1 && start + visible < total {
                buffer.set_stringn(
                    area.right().saturating_sub(1),
                    line_y,
                    &context.app.dialog.symbols.scroll_down,
                    1,
                    context.app.dialog.theme.muted(),
                );
            }
        }
        line_y = line_y.saturating_add(1);
    }
}

fn split_child_widths(children: &[Element], total: u16, gap: u16) -> Vec<u16> {
    if children.is_empty() {
        return Vec::new();
    }
    let gaps = gap.saturating_mul(children.len().saturating_sub(1) as u16);
    let available = total.saturating_sub(gaps);
    let widths: Vec<Option<u16>> = children
        .iter()
        .map(|child| match child {
            Element::Box {
                width: Some(width), ..
            } => Some(width.resolve(total).min(available)),
            Element::Spacer {
                width: Some(width), ..
            } => Some(width.resolve(total).min(available)),
            Element::Spacer {
                flex, width: None, ..
            } if *flex > 0 => None,
            Element::Box {
                flex, width: None, ..
            } if *flex > 0 => None,
            _ => None,
        })
        .collect();

    // Fixed items with no explicit width get their natural/min content width? keep old behavior by
    // treating non-flex unknowns as flexible only when there are no fixed specs at all is not right.
    // Better: treat elements without explicit width as flexible participants (existing behavior),
    // except fixed-width spacers/boxes handled above.
    let fixed_sum: u16 = widths.iter().flatten().copied().sum();
    let mut flex_units: u16 = 0;
    for (child, w) in children.iter().zip(widths.iter()) {
        if w.is_none() {
            match child {
                Element::Spacer { flex, .. } | Element::Box { flex, .. } if *flex > 0 => {
                    flex_units = flex_units.saturating_add(*flex)
                }
                _ => {
                    flex_units = flex_units.saturating_add(1);
                }
            }
        }
    }
    // if there are no explicit fixed widths and no flex spacers, preserve old equal-split behavior
    let any_explicit = children.iter().any(|c| {
        matches!(
            c,
            Element::Box { width: Some(_), .. } | Element::Spacer { width: Some(_), .. }
        )
    });
    let any_flex_spacer = children.iter().any(
        |c| matches!(c, Element::Spacer { flex, .. } | Element::Box { flex, .. } if *flex > 0),
    );
    if !any_explicit && !any_flex_spacer {
        // original equal split
        let mut widths: Vec<u16> = Vec::new();
        let base = available / children.len() as u16;
        let remainder = available % children.len() as u16;
        for i in 0..children.len() {
            widths.push(base.saturating_add(u16::from((i as u16) < remainder)));
        }
        return widths;
    }

    let remaining = available.saturating_sub(fixed_sum);
    let mut used: u16 = 0;
    let mut seen: u16 = 0;
    let total_units = flex_units.max(1);
    let mut out = Vec::with_capacity(children.len());
    for (child, w) in children.iter().zip(widths.iter()) {
        if let Some(w) = w {
            out.push(*w);
            continue;
        }
        let units = match child {
            Element::Spacer { flex, .. } | Element::Box { flex, .. } if *flex > 0 => *flex,
            _ => 1,
        };
        seen = seen.saturating_add(units);
        let share = if seen == total_units {
            remaining.saturating_sub(used)
        } else {
            ((u32::from(remaining) * u32::from(units)) / u32::from(total_units)) as u16
        };
        used = used.saturating_add(share);
        out.push(share);
    }
    out
}

fn split_widths(total: u16, count: usize, gap: u16) -> Vec<u16> {
    if count == 0 {
        return Vec::new();
    }
    let gaps = gap.saturating_mul(count.saturating_sub(1) as u16);
    let available = total.saturating_sub(gaps);
    let base = available / count as u16;
    let remainder = available % count as u16;
    (0..count)
        .map(|index| base.saturating_add(u16::from(index < remainder as usize)))
        .collect()
}

fn wrapped_height(text: &str, width: u16) -> u16 {
    let width = usize::from(width.max(1));
    let mut total = 0_usize;
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            total = total.saturating_add(1);
            continue;
        }
        let mut lines = 1_usize;
        let mut used = 0_usize;
        for word in raw_line.split_whitespace() {
            let word_width = word.width();
            if used == 0 {
                used = word_width;
            } else if used.saturating_add(1).saturating_add(word_width) <= width {
                used = used.saturating_add(1).saturating_add(word_width);
            } else {
                lines = lines.saturating_add(1);
                used = word_width;
            }
            while used > width {
                lines = lines.saturating_add(used / width);
                used %= width;
            }
        }
        total = total.saturating_add(lines);
    }
    total.max(1).min(u16::MAX as usize) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Dialog;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn demo_renders_without_panicking() {
        let dialog: Dialog = crate::ratml::parse_dialog(include_str!("../ratl.ratml")).unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("ratl demo"));
        assert!(rendered.contains("Ada Lovelace"));
        assert!(rendered.contains("Save"));
        assert!(rendered.contains("Recovery"));
    }

    #[test]
    fn explicitly_styled_input_keeps_style_when_focused() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "theme": {
                "focus_background": "#ff0000",
                "focus_foreground": "#00ff00"
            },
            "children": [
                {
                    "type": "text",
                    "id": "query",
                    "value": "abc",
                    "style": {"fg": "#d7dfd0", "bg": "#181a16"}
                }
            ],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let cell = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "b")
            .expect("input text is rendered");
        assert_eq!(cell.fg, Color::Rgb(0xd7, 0xdf, 0xd0));
        assert_eq!(cell.bg, Color::Rgb(0x18, 0x1a, 0x16));
        assert!(!cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn focused_filter_highlights_selected_radio_row() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "theme": {
                "focus_background": "#00ff00",
                "focus_foreground": "#000000"
            },
            "symbols": {
                "radio_selected": "▶"
            },
            "hotkeys": [
                {"key":"j","action":"choice-next","id":"pick","while_typing":true}
            ],
            "children": [
                {"type":"text","id":"query","filter":"pick","value":""},
                {"type":"radio","id":"pick","selected":0,"activation":"immediate",
                 "start_unselected":false,
                 "options":["network","audio"]}
            ],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(50, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let network = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "w")
            .expect("network option is rendered");
        assert_eq!(network.bg, Color::Rgb(0, 255, 0));
        assert!(buffer.content.iter().any(|cell| cell.symbol() == "▶"));

        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let network = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "w")
            .expect("network option is rendered");
        assert_ne!(network.bg, Color::Rgb(0, 255, 0));
        let audio = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "u")
            .expect("audio option is rendered");
        assert_eq!(audio.bg, Color::Rgb(0, 255, 0));
        assert_eq!(app.focused_control(), Some("query"));
    }

    #[test]
    fn tiny_terminal_does_not_panic() {
        let dialog: Dialog = crate::ratml::parse_dialog(include_str!("../ratl.ratml")).unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(20, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
    }

    #[test]
    fn select_renders_multiple_options() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "children": [
                {
                    "type": "select",
                    "id": "choice",
                    "label": "Pick one",
                    "options": ["one", "two", "three", "four"],
                    "selected": 2
                }
            ],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(60, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("Pick one"));
        assert!(rendered.contains("( ) one"));
        assert!(rendered.contains("( ) two"));
        assert!(rendered.contains("(*) three"));
        assert!(rendered.contains("( ) four"));
    }

    #[test]
    fn select_scrolls_to_the_selected_option() {
        let options: Vec<String> = (0..20).map(|index| format!("option {index}")).collect();
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "children": [
                {
                    "type": "select",
                    "id": "choice",
                    "label": "Pick one",
                    "options": options,
                    "selected": 15
                }
            ],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(60, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("(*) option 15"));
        assert!(!rendered.contains("option 0"));
    }

    #[test]
    fn select_height_caps_long_lists() {
        let options: Vec<String> = (0..20).map(|index| format!("option {index}")).collect();
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "children": [
                {
                    "type": "select",
                    "id": "choice",
                    "label": "Pick one",
                    "options": options
                }
            ],
            "buttons": []
        }))
        .unwrap();
        assert_eq!(
            element_height(&dialog.children[0], 40),
            1 + SELECT_VISIBLE_OPTIONS as u16
        );
    }

    #[test]
    fn image_element_draws_half_blocks() {
        let path = std::env::temp_dir().join(format!(
            "ratl-image-test-{}-{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut image = image::RgbaImage::new(4, 4);
        for pixel in image.pixels_mut() {
            *pixel = image::Rgba([255, 0, 0, 255]);
        }
        image
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();

        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "children": [
                {
                    "type": "image",
                    "path": path.to_string_lossy().to_string(),
                    "height": 4
                }
            ],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(40, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("▀"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn row_honours_fixed_box_widths() {
        let children = vec![
            Element::Box {
                id: None,
                title: None,
                search: SearchMode::None,
                search_style: crate::model::StyleSpec::default(),
                direction: Direction::Column,
                border: BorderStyle::None,
                borders: None,
                border_style: None,
                border_color: None,
                width: Some(crate::model::Dimension::Cells(20)),
                flex: 0,
                padding: 0,
                gap: 0,
                background: None,
                style: crate::model::StyleSpec::default(),
                meta: crate::model::ControlMeta::default(),
                height: None,
                overflow: crate::model::Overflow::Visible,
                visibility: crate::model::Visibility::Visible,
                children: Vec::new(),
            },
            Element::Box {
                id: None,
                title: None,
                search: SearchMode::None,
                search_style: crate::model::StyleSpec::default(),
                direction: Direction::Column,
                border: BorderStyle::None,
                borders: None,
                border_style: None,
                border_color: None,
                width: None,
                flex: 0,
                padding: 0,
                gap: 0,
                background: None,
                style: crate::model::StyleSpec::default(),
                meta: crate::model::ControlMeta::default(),
                height: None,
                overflow: crate::model::Overflow::Visible,
                visibility: crate::model::Visibility::Visible,
                children: Vec::new(),
            },
        ];
        assert_eq!(split_child_widths(&children, 80, 0), vec![20, 60]);
        assert_eq!(split_child_widths(&children, 80, 2), vec![20, 58]);
    }

    #[test]
    fn left_border_draws_only_the_separator_side() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "fullscreen": true,
            "padding": 0,
            "children": [{
                "type": "row",
                "gap": 0,
                "children": [
                    {
                        "type": "box",
                        "width": 8,
                        "border": "none",
                        "padding": 1,
                        "style": {"bg": "#1f2420"},
                        "children": [{"type": "label", "text": "menu"}]
                    },
                    {
                        "type": "box",
                        "border": "left",
                        "padding": 1,
                        "children": [{"type": "label", "text": "page"}]
                    }
                ]
            }],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(40, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        assert_eq!(terminal.backend().buffer()[(8, 0)].symbol(), "│");
        assert_eq!(terminal.backend().buffer()[(10, 1)].symbol(), "p");
    }

    #[test]
    fn graphs_and_dropdown_menu_render_without_panicking() {
        let dialog: Dialog = serde_yaml::from_str(
            r##"
            title: graphs
            children:
              - type: shape_graph
                id: map
                height: 2
                legend: true
                items:
                  - label: "300M\nESP"
                    size: 300
                    color: "#659bd5"
                  - label: "free"
                    size: 1
                    color: "#303030"
              - type: bar_graph
                label: usage
                height: 4
                bars:
                  - label: root
                    value: 42
                    color: "#6aa84f"
                  - label: home
                    value: 78
              - type: line_graph
                label: load
                height: 4
                series:
                  - name: cpu
                    color: "#76b7ff"
                    points: [1, 3, 2, 5]
            buttons:
              - label: Partition
                menu:
                  - label: New
                  - label: Delete
            "##,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(80, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(
            app.mouse_regions
                .iter()
                .any(|region| matches!(region.target, MouseTarget::GraphItem { .. }))
        );

        app.menu = Some(OpenMenu {
            button: 0,
            selected: 0,
            area: Rect::default(),
        });
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(app.menu.as_ref().unwrap().area.width > 0);
        assert_eq!(
            app.mouse_regions
                .iter()
                .filter(|region| matches!(region.target, MouseTarget::MenuItem { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn table_aligns_columns_and_reports_row_value() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "children": [{
                "type": "table",
                "id": "parts",
                "headers": ["#", "Path", "Size"],
                "align": ["right", "left", "right"],
                "rows": [
                    {"cells": ["1", "/dev/sda1", "300 MiB"], "value": "part:1"},
                    {"cells": ["12", "/dev/nvme0n1p2", "1.00 GiB"], "value": "part:12"}
                ],
                "selected": 1
            }],
            "buttons": [{"id": "ok", "label": "OK", "action": "submit"}]
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(64, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rows: Vec<String> = (0..20)
            .map(|y| {
                (0..64)
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        let header = rows.iter().find(|line| line.contains("Path")).unwrap();
        assert!(header.contains("#  Path") && header.contains("Size"));
        let first = rows.iter().find(|line| line.contains("/dev/sda1")).unwrap();
        let second = rows
            .iter()
            .find(|line| line.contains("/dev/nvme0n1p2"))
            .unwrap();
        // left-aligned Path column and right-aligned '#' column
        assert_eq!(
            first.find("/dev/sda1").unwrap(),
            second.find("/dev/nvme0n1p2").unwrap()
        );
        assert_eq!(first.find('1').unwrap(), second.find('2').unwrap());
        // right-aligned Size column ends at the same cell
        assert_eq!(
            first.find("300 MiB").unwrap() + 7,
            second.find("1.00 GiB").unwrap() + 8
        );
        assert!(second.contains("(*)"));

        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let outcome = match app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
            crate::app::KeyAction::Finish(outcome) => outcome,
            crate::app::KeyAction::Continue => panic!("expected submit"),
        };
        assert_eq!(
            outcome.values.get("parts").and_then(|v| v.as_str()),
            Some("part:12")
        );
    }

    fn render_lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn dropdown_popup_toggles_on_click_and_limits_items() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"query","value":""},
                    {"type":"select","id":"zone","label":"Zone","search":"contains",
                     "dropdown":true,"max_items":3,
                     "options":["UTC","Europe/London","Europe/Berlin","America/New_York"]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 60, 16);
        let collapsed = lines.join("\n");
        assert!(collapsed.contains("UTC"));
        assert!(!collapsed.contains("Europe/London"));
        assert!(!collapsed.contains("America/New_York"));

        use crossterm::event::MouseButton;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.dropdown, None);

        let field = app
            .mouse_regions
            .iter()
            .find(|region| {
                matches!(&region.target, MouseTarget::Control(id) if id == "__ratl_search_zone")
            })
            .unwrap()
            .area;
        app.handle_mouse(field.x, field.y, MouseButton::Left);
        assert_eq!(app.dropdown.as_deref(), Some("zone"));
        let lines = render_lines(&mut app, 60, 16);
        let opened = lines.join("\n");
        assert!(opened.contains("UTC"));
        assert!(opened.contains("Europe/London"));
        assert!(opened.contains("Europe/Berlin"));
        assert!(!opened.contains("America/New_York"));
        // The collapsed field doubles as the search box; no second search bar.
        assert!(!opened.contains("search:"));

        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        let lines = render_lines(&mut app, 60, 16);
        let filtered = lines.join("\n");
        assert!(filtered.contains("Europe/London"));
        assert!(filtered.contains("lon"));
        assert!(!filtered.contains("UTC"));
        assert!(!filtered.contains("Europe/Berlin"));
        assert_eq!(app.visible_options.get("zone"), Some(&vec![1]));

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.dropdown, None);
        let field = app
            .mouse_regions
            .iter()
            .find(|region| {
                matches!(&region.target, MouseTarget::Control(id) if id == "__ratl_search_zone")
            })
            .unwrap()
            .area;
        app.handle_mouse(field.x, field.y, MouseButton::Left);
        assert_eq!(app.dropdown.as_deref(), Some("zone"));
        app.handle_mouse(field.x, field.y, MouseButton::Left);
        assert_eq!(app.dropdown, None);
    }

    #[test]
    fn connected_filter_input_filters_separate_list() {
        let dialog: Dialog = serde_json::from_str(
            r##"{
                "children": [
                    {"type":"text","id":"query","filter":"items","placeholder":"filter",
                     "style":{"fg":"#d7dfd0","bg":"#181a16"}},
                    {"type":"box","id":"items","title":"items","border":"rounded","style":{"fg":"#96a58a"},
                     "children":[
                        {"type":"checkbox","id":"net","label":"network"},
                        {"type":"checkbox","id":"aud","label":"audio"},
                        {"type":"label","text":"audio settings"}
                     ]}
                ]
            }"##,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        for character in "audio".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        let lines = render_lines(&mut app, 60, 16);
        let rendered = lines.join("\n");
        assert!(!rendered.contains("network"));
        assert!(rendered.contains("audio"));

        for _ in 0..5 {
            app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        }
        for character in "zzzz".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        let lines = render_lines(&mut app, 60, 16);
        let rendered = lines.join("\n");
        assert!(!rendered.contains("network"));
        assert!(!rendered.contains("audio"));

        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"query","filter":"pick"},
                    {"type":"radio","id":"pick","options":["network","audio"]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        for character in "zzzz".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        let lines = render_lines(&mut app, 60, 16);
        assert!(
            lines.join("\n").contains("(no options)"),
            "rendered: {:?}, visible: {:?}",
            lines,
            app.visible_options
        );
        assert_eq!(app.visible_options.get("pick"), Some(&Vec::new()));
    }

    #[test]
    fn filtering_resets_choice_selection_to_first_visible_match() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "symbols": {"radio_selected":"▶","radio_unselected":" "},
                "children": [
                    {"type":"text","id":"query","filter":"pick"},
                    {"type":"radio","id":"pick","options":["alpha","beta","gamma"],"selected":0,
                     "activation":"immediate","start_unselected":false}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use serde_json::Value;
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("beta".into()))
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        let lines = render_lines(&mut app, 60, 16);
        assert!(lines.join("\n").contains("▶ gamma"));
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("gamma".into()))
        );
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        let lines = render_lines(&mut app, 60, 16);
        assert!(lines.join("\n").contains("▶ alpha"));
        assert_eq!(app.focused_control(), Some("query"));
    }

    #[test]
    fn boundless_layout_renders_panels_and_footer_without_outer_border() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl>
                <layout id="side" x="0" y="0" width="12" height="100%" border="left">
                    <label>side</label>
                </layout>
                <layout id="main" x="12" y="0" width="28" height="100%" border="none" padding="1">
                    <label>main</label>
                    <buttons><button label="Close" action="cancel"/></buttons>
                </layout>
                <footer position="bottom" alignment="center" separator="true">
                    <buttons><button label="Done" action="submit"/></buttons>
                </footer>
            </ratl>"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 40, 10);
        let rendered = lines.join("\n");
        assert!(rendered.contains("side"));
        assert!(rendered.contains("main"));
        assert_eq!(rendered.matches("Close").count(), 1);
        assert_eq!(rendered.matches("Done").count(), 1);
        assert!(!rendered.contains('╭'));
        assert_eq!(lines[0].chars().next(), Some('│'));
        assert!(lines[8].contains('─'));
        assert!(lines[9].contains("Done"));
    }

    #[test]
    fn layout_renders_configured_border_style_color_and_background() {
        use ratatui::style::Color;
        let dialog: Dialog = crate::ratml::parse_dialog(
            r##"<ratl>
                <layout id="panel" x="0" y="0" width="20" height="5"
                        borders="bottom" border-style="double"
                        border-color="#ff8800" background="#112233">
                    <label>hi</label>
                </layout>
            </ratl>"##,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(20, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..6)
            .map(|y| (0..20).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect();
        assert!(rows[0].starts_with("hi"));
        assert!(!rows[0].contains('│'));
        assert!(rows[4].chars().all(|ch| ch == '═'), "{rows:?}");
        let border_cell = &buffer[(0, 4)];
        assert_eq!(border_cell.fg, Color::Rgb(0xff, 0x88, 0x00));
        assert_eq!(border_cell.bg, Color::Rgb(0x11, 0x22, 0x33));
        // The layout background shows through labels and empty panel space.
        assert_eq!(buffer[(10, 0)].bg, Color::Rgb(0x11, 0x22, 0x33));
        assert_eq!(buffer[(10, 2)].bg, Color::Rgb(0x11, 0x22, 0x33));
    }

    #[test]
    fn framed_dialog_pins_top_level_footer_outside_card() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "border": "square",
            "title": "pick",
            "padding": 1,
            "buttons": [],
            "children": [
                {"type": "label", "text": "inside"},
                {"type": "footer", "position": "bottom", "alignment": "center",
                 "children": [{"type": "label", "text": "footer hint"}]}
            ]
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 40, 12);
        let inside_row = lines
            .iter()
            .position(|line| line.contains("inside"))
            .unwrap();
        let footer_row = lines
            .iter()
            .position(|line| line.contains("footer hint"))
            .unwrap();
        assert_eq!(footer_row, 11);
        assert!(inside_row < footer_row);
        assert!(lines[footer_row].contains("footer hint"));
        assert!(!lines[footer_row].contains('└'));
        assert!(!lines[footer_row].contains('│'));
        assert!(lines.iter().take(footer_row).any(|line| line.contains('└')));
    }

    #[test]
    fn dashed_and_multi_dash_borders_render() {
        let render = |border: &str| {
            let dialog: Dialog = serde_json::from_value(serde_json::json!({
                "border": border,
                "title": "x",
                "children": [{"type": "label", "text": "hi"}],
                "buttons": []
            }))
            .unwrap();
            let mut app = App::new(dialog).unwrap();
            render_lines(&mut app, 24, 8).join("\n")
        };
        let square = render("square");
        assert!(square.contains('┌'));
        let curved = render("curved");
        assert!(curved.contains('╭'));
        let dashed = render("dashed");
        assert!(dashed.contains('╌'));
        assert!(dashed.contains('╎'));
        let curved_dashed = render("curved_dashed");
        assert!(curved_dashed.contains('╭'));
        assert!(curved_dashed.contains('╌'));
        let triple = render("triple");
        assert!(triple.contains('┄'));
        assert!(triple.contains('┆'));
        let quadruple = render("quadruple");
        assert!(quadruple.contains('┈'));
        assert!(quadruple.contains('┊'));
        let heavy = render("heavy_quadruple_dashed");
        assert!(heavy.contains('┉'));
        assert!(heavy.contains('┋'));
    }

    #[test]
    fn border_none_draws_an_unframed_card() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "border": "none",
            "children": [{"type": "label", "text": "unframed"}],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let rendered = render_lines(&mut app, 40, 10).join("\n");
        assert!(rendered.contains("unframed"));
        assert!(!rendered.contains('╭'));
        assert!(!rendered.contains('│'));
    }

    #[test]
    fn hotkey_scroll_and_move_update_scroll_and_focus() {
        let mut dialog = crate::ratml::parse_dialog(
            r#"<ratl gap="0">
                <hotkeys>
                    <hotkey key="f3" action="scroll" id="target"/>
                    <hotkey key="f4" action="move" id="target"/>
                </hotkeys>
                <text id="first" label="first"/>
                <label>row 1</label><label>row 2</label><label>row 3</label>
                <label>row 4</label><label>row 5</label><label>row 6</label>
                <label>row 7</label><label>row 8</label><label>row 9</label>
                <checkbox id="target" label="target"/>
            </ratl>"#,
        )
        .unwrap();
        dialog.hoist_layout_buttons();
        let mut app = App::new(dialog).unwrap();
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let _ = render_lines(&mut app, 50, 9);
        assert_eq!(app.focused_control(), Some("first"));
        let initial_scroll = app.scroll;
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert!(app.scroll > initial_scroll);
        assert_eq!(app.focused_control(), Some("first"));
        app.scroll = 0;
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert!(app.scroll > 0);
        assert_eq!(app.focused_control(), Some("target"));
    }

    #[test]
    fn reference_schema_renders_boundless_and_scrolls() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dialog: Dialog =
            crate::ratml::parse_dialog(include_str!("../reference.ratml")).unwrap();
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 100, 30);
        let rendered = lines.join("\n");
        assert!(rendered.contains(".ratml api reference"));
        assert!(rendered.contains("Close"));
        assert!(lines[0].starts_with('│'));
        assert!(rendered.contains("Reference / Overview"));
        assert_eq!(app.scroll, 0);

        // Down moves from Overview to CLI in the TOC; Enter navigates the
        // right-hand main layout to the CLI section without moving the nav.
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let lines = render_lines(&mut app, 100, 30);
        let rendered = lines.join("\n");
        assert!(rendered.contains("Reference / Command line"), "{rendered}");
        let main_offset = app.container_scroll.get("main").copied().unwrap_or(0);
        assert!(main_offset > 0, "{:?}", app.container_scroll);
        assert_eq!(app.container_scroll.get("nav").copied().unwrap_or(0), 0);
        assert_eq!(app.scroll, 0);

        // PageDown while the inline nav button is focused scrolls the left
        // layout locally and leaves the main layout and global canvas alone.
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let _ = render_lines(&mut app, 100, 30);
        assert!(app.container_scroll.get("nav").copied().unwrap_or(0) > 0);
        assert_eq!(
            app.container_scroll.get("main").copied().unwrap_or(0),
            main_offset
        );
        assert_eq!(app.scroll, 0);

        // The Symbol index TOC button navigates to the searchable index, and
        // search_shortcut focuses its synthetic search field for filtering.
        let dialog: Dialog =
            crate::ratml::parse_dialog(include_str!("../reference.ratml")).unwrap();
        let mut app = App::new(dialog).unwrap();
        let _ = render_lines(&mut app, 100, 30);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let lines = render_lines(&mut app, 100, 30);
        let rendered = lines.join("\n");
        assert!(app.container_scroll.get("nav").copied().unwrap_or(0) > 0);
        assert_eq!(app.container_scroll.get("main").copied().unwrap_or(0), 0);
        assert!(rendered.contains("! · conditions"), "{rendered}");
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "clipboard".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let lines = render_lines(&mut app, 100, 30);
        let rendered = lines.join("\n");
        assert!(rendered.contains("search: clipboard"), "{rendered}");
        assert!(rendered.contains("clipboard · code"), "{rendered}");
    }

    #[test]
    fn box_renders_configured_border_style_color_and_background() {
        use ratatui::style::Color;
        let dialog: Dialog = crate::ratml::parse_dialog(
            r##"<ratl padding="0">
                <buttons/>
                <box id="panel" direction="column" width="20" borders="bottom"
                     border-style="double" border-color="#ff8800" background="#112233">
                    <label>hi</label>
                </box>
            </ratl>"##,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 30, 10);
        assert!(lines.iter().any(|line| line.contains("hi")), "{lines:?}");
        let row = lines.iter().position(|line| line.contains("hi")).unwrap();
        let border_row = lines.iter().position(|line| line.contains('═'));
        assert!(border_row.is_some(), "{lines:?}");
        let backend = TestBackend::new(30, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let border_y = border_row.unwrap() as u16;
        let border_x = (0..30)
            .find(|&x| buffer[(x, border_y)].symbol() == "═")
            .unwrap();
        assert_eq!(
            buffer[(border_x, border_y)].fg,
            Color::Rgb(0xff, 0x88, 0x00)
        );
        assert_eq!(
            buffer[(border_x, border_y)].bg,
            Color::Rgb(0x11, 0x22, 0x33)
        );
        let label_x = (0..30)
            .find(|&x| buffer[(x, row as u16)].symbol() == "h")
            .unwrap();
        assert_eq!(
            buffer[(label_x, row as u16)].bg,
            Color::Rgb(0x11, 0x22, 0x33)
        );
    }

    #[test]
    fn scrollable_layouts_scroll_independently_and_navigate_to_targets() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut dialog = crate::ratml::parse_dialog(
            r#"<ratl border="none" initial-focus="jump">
                <layout id="side" x="0" y="0" width="25%" height="100%"
                        border="left" overflow="scroll" padding="1" gap="1">
                    <label>side 1</label><label>side 2</label><label>side 3</label>
                    <label>side 4</label><label>side 5</label><label>side 6</label>
                    <buttons>
                        <button id="jump" label="jump" action="navigate:target"/>
                    </buttons>
                </layout>
                <layout id="main" x="25%" y="0" width="75%" height="100%"
                        border="none" overflow="scroll" padding="1">
                    <label>start</label>
                    <label>row 1</label><label>row 2</label><label>row 3</label>
                    <label>row 4</label><label>row 5</label><label>row 6</label>
                    <label>row 7</label><label>row 8</label><label>row 9</label>
                    <box id="target" border="none"><label>target content</label></box>
                </layout>
            </ratl>"#,
        )
        .unwrap();
        dialog.hoist_layout_buttons();
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 80, 12);
        assert!(lines.join("\n").contains("side 1"));
        assert!(lines.join("\n").contains("start"));
        assert_eq!(app.scroll, 0);

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let lines = render_lines(&mut app, 80, 12);
        let rendered = lines.join("\n");
        assert!(
            app.container_scroll.get("main").copied().unwrap_or(0) > 0,
            "main should scroll: {:?}",
            app.container_scroll
        );
        assert_eq!(app.container_scroll.get("side").copied().unwrap_or(0), 0);
        assert_eq!(app.scroll, 0);
        assert!(rendered.contains("target content"), "{rendered}");
        // Side layout remains visible and fixed while the main layout scrolls.
        assert!(rendered.contains("side 1"));

        // PageDown while the inline side button is focused scrolls the side
        // layout locally without moving the global canvas.
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let _ = render_lines(&mut app, 80, 12);
        assert!(
            app.container_scroll.get("side").copied().unwrap_or(0) > 0,
            "{:?}",
            app.container_scroll
        );
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn scrolled_viewports_preserve_offscreen_metadata_and_redraw_after_return() {
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl border="none" gap="0">
                <layout id="main" x="0" y="0" width="100%" height="100%"
                        border="none" padding="0" gap="0" overflow="scroll">
                    <label>row 1</label>
                    <label>row 2</label>
                    <label>row 3</label>
                    <label>row 4</label>
                    <label>row 5</label>
                    <text id="hidden" label="Hidden field"/>
                </layout>
            </ratl>"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let initial = render_lines(&mut app, 40, 4);
        assert!(app.scroll_targets.contains_key("hidden"));
        assert!(
            app.scroll_targets
                .get("hidden")
                .is_some_and(|target| target.container.as_deref() == Some("main"))
        );
        assert!(app.focus_rects.contains_key("hidden"));
        assert_eq!(app.focus_rects.get("hidden"), Some(&Rect::default()));

        app.container_scroll.insert("main".to_owned(), 3);
        let scrolled = render_lines(&mut app, 40, 4);
        assert!(scrolled.join("\n").contains("Hidden field"), "{scrolled:?}");
        assert_ne!(app.focus_rects.get("hidden"), Some(&Rect::default()));

        app.container_scroll.insert("main".to_owned(), 0);
        assert_eq!(render_lines(&mut app, 40, 4), initial);
    }

    #[test]
    fn ratml_scroll_speed_parses_as_a_number() {
        let dialog = crate::ratml::parse_dialog(
            r#"<ratl scroll-speed="0.5"><buttons/><label>text</label></ratl>"#,
        )
        .unwrap();
        assert_eq!(dialog.scroll_speed, 0.5);
    }

    #[test]
    fn configured_scrollbar_marks_local_and_global_viewports() {
        let local_markup = r#"<ratl border="none" scrollbar="true" gap="0">
            <buttons/>
            <layout id="panel" x="0" y="0" width="100%" height="100%"
                    border="none" padding="0" gap="0" overflow="scroll">
                <label>row 1</label><label>row 2</label>
                <label>row 3</label><label>row 4</label>
                <label>row 5</label><label>row 6</label>
                <label>row 7</label><label>row 8</label>
            </layout>
        </ratl>"#;
        let dialog = crate::ratml::parse_dialog(local_markup).unwrap();
        assert!(dialog.scrollbar);
        let mut app = App::new(dialog).unwrap();
        let initial = render_lines(&mut app, 20, 4);
        assert!(
            initial
                .iter()
                .all(|line| line.ends_with('│') || line.ends_with('█')),
            "{initial:?}"
        );
        assert!(initial[0].ends_with('█'), "{initial:?}");
        assert!(initial[3].ends_with('│'), "{initial:?}");
        assert!(initial[0].starts_with("row 1"), "{initial:?}");

        app.container_scroll.insert("panel".to_owned(), 4);
        let scrolled = render_lines(&mut app, 20, 4);
        assert!(scrolled[0].ends_with('│'), "{scrolled:?}");
        assert!(scrolled[3].ends_with('█'), "{scrolled:?}");

        let plain =
            crate::ratml::parse_dialog(&local_markup.replace(" scrollbar=\"true\"", "")).unwrap();
        assert!(!plain.scrollbar);
        let mut app = App::new(plain).unwrap();
        let lines = render_lines(&mut app, 20, 4);
        assert!(
            lines
                .iter()
                .all(|line| !line.contains('█') && !line.contains('│'))
        );

        let global: Dialog = serde_json::from_str(
            r#"{"scrollbar":true,"border":"none","padding":0,"width":20,"buttons":[],
                "children":[
                    {"type":"label","text":"line 1"},{"type":"label","text":"line 2"},
                    {"type":"label","text":"line 3"},{"type":"label","text":"line 4"},
                    {"type":"label","text":"line 5"},{"type":"label","text":"line 6"},
                    {"type":"label","text":"line 7"},{"type":"label","text":"line 8"}
                ]}"#,
        )
        .unwrap();
        let mut app = App::new(global).unwrap();
        let lines = render_lines(&mut app, 20, 5);
        assert!(lines.iter().any(|line| line.contains('█')), "{lines:?}");
        assert!(lines.iter().any(|line| line.contains('│')), "{lines:?}");
    }

    #[test]
    fn page_keys_scroll_focused_box_locally() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dialog: Dialog = crate::ratml::parse_dialog(
            r#"<ratl>
                <buttons/>
                <box id="panel" overflow="scroll" height="4" direction="column"
                     padding="0" border="none">
                    <text id="a" label="a"/>
                    <text id="b" label="b"/>
                    <text id="c" label="c"/>
                    <text id="d" label="d"/>
                    <text id="e" label="e"/>
                    <text id="f" label="f"/>
                </box>
            </ratl>"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let _ = render_lines(&mut app, 40, 10);
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let _ = render_lines(&mut app, 40, 10);
        assert!(app.container_scroll.get("panel").copied().unwrap_or(0) > 0);
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn markup_renders_in_radio_and_strips_on_focused_row() {
        use ratatui::style::Color;
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "initial_focus": "query",
            "border": "rounded",
            "padding": 0,
            "gap": 0,
            "children": [
                {"type": "text", "id": "query", "filter": "pick", "filter_mode": "contains"},
                {"type": "radio", "id": "pick", "selected": 0, "start_unselected": false,
                 "options": [
                     {"label": "<color fg=\"#6aa84f\" bold>r</color> <color fg=\"#bbc9b0\">settings</color>", "value": "0"},
                     {"label": "<color fg=\"#6aa84f\" bold>n</color> <color fg=\"#7fa86b\">nmtui</color>", "value": "1"}
                 ]}
            ],
            "buttons": []
        }))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut key_cell = None;
        let mut hint_cell = None;
        let mut text = String::new();
        for y in 0..12 {
            for x in 0..40 {
                let cell = &buffer[(x, y)];
                text.push_str(cell.symbol());
                if cell.symbol() == "n" && cell.fg == Color::Rgb(0x6a, 0xa8, 0x4f) {
                    key_cell = Some(cell.clone());
                }
                if cell.symbol() == "m" && cell.fg == Color::Rgb(0x7f, 0xa8, 0x6b) {
                    hint_cell = Some(cell.clone());
                }
            }
            text.push('\n');
        }
        assert!(text.contains("settings"));
        assert!(text.contains("nmtui"));
        assert!(!text.contains("<color"));
        assert!(key_cell.unwrap().modifier.contains(Modifier::BOLD));
        assert!(hint_cell.is_some());
    }

    #[test]
    fn card_and_layout_center_on_full_terminal_with_footer() {
        let dialog: Dialog = serde_json::from_value(serde_json::json!({
            "border": "plain",
            "padding": 0,
            "gap": 0,
            "width": 20,
            "children": [
                {"type": "label", "text": "one"},
                {"type": "label", "text": "two"},
                {"type": "label", "text": "three"},
                {"type": "footer", "position": "bottom", "alignment": "center",
                 "children": [{"type": "label", "text": "hint"}]}
            ],
            "buttons": []
        }))
        .unwrap();
        // Card height is 5 (top border + 3 labels + bottom border).
        // Terminal height 11 -> absolute center y = (11 - 5) / 2 = 3 (3 above, 3 below).
        let mut app = App::new(dialog).unwrap();
        let lines = render_lines(&mut app, 40, 11);
        let top_border = lines.iter().position(|line| line.contains('┌')).unwrap();
        assert_eq!(top_border, 3);
        let footer_row = lines.iter().position(|line| line.contains("hint")).unwrap();
        assert_eq!(footer_row, 10);
    }
}
