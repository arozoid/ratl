//! Runtime state, keyboard handling, and result serialization.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::RgbaImage;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton};
use ratatui::layout::Rect;
use serde_json::{Map, Value};

use crate::model::{
    ButtonAction, ChoiceOption, ControlMeta, Dialog, Element, MenuItemAction, OptionNavigation,
    RadioActivation, TextKind,
};

/// Wheel scrolling starts at this many lines per event and accelerates with
/// rapid repeated events in the same direction.
const WHEEL_SCROLL_STEP: u16 = 2;
/// Repeated scroll inputs within this window build up scroll force.
const SCROLL_FORCE_WINDOW: Duration = Duration::from_millis(200);
/// Maximum velocity multiplier for sustained fast scrolling.
const MAX_SCROLL_FORCE: u16 = 4;
/// A continuous touchpad swipe or wheel burst may travel at most 1.5 viewport
/// heights times scroll_speed before its gesture budget resets.
const SCROLL_SWIPE_WINDOW: Duration = Duration::from_millis(500);
const SCROLL_SWIPE_NUMERATOR: u32 = 3;
const SCROLL_SWIPE_DENOMINATOR: u32 = 2;
/// The renderer never moves more than this many terminal rows on a single
/// frame. Queued wheel input is animated at this pace in the event loop so
/// fast swipes stay readable instead of jumping screens at once.
pub const SCROLL_FRAME_MAX_LINES: u16 = 2;

/// A decoded image, kept in RGBA so the renderer can blend transparency over
/// the dialog background.
#[derive(Debug, Clone)]
pub struct LoadedImage {
    pub image: RgbaImage,
}

#[derive(Debug, Clone)]
pub enum ControlState {
    Bool(bool),
    Choice {
        options: Vec<ChoiceOption>,
        selected: usize,
    },
    Text {
        value: String,
        cursor: usize,
        max_length: Option<usize>,
        kind: TextKind,
        multiline: bool,
        readonly: bool,
    },
    Slider {
        value: i64,
        min: i64,
        max: i64,
        step: u32,
    },
    Number {
        value: i64,
        min: i64,
        max: i64,
        step: u32,
    },
}

impl ControlState {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Bool(value) => Value::Bool(*value),
            Self::Choice { options, selected } => options
                .get(*selected)
                .map_or(Value::Null, |option| Value::String(option.value.clone())),
            Self::Text { value, .. } => Value::String(value.clone()),
            Self::Slider { value, .. } => Value::from(*value),
            Self::Number { value, .. } => Value::from(*value),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusTarget {
    Control(String),
    Button(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeAction {
    Submit,
    Cancel,
}

impl OutcomeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submit => "submit",
            Self::Cancel => "cancel",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub action: OutcomeAction,
    pub button: Option<String>,
    /// Declared id or label of the button that triggered the outcome, when applicable.
    pub button_id: Option<String>,
    /// Action declared on the button or menu item that triggered the outcome.
    pub button_action: Option<String>,
    /// Value of the dropdown menu item that triggered the outcome, when applicable.
    pub menu_item: Option<String>,
    /// Raw hotkey declaration that triggered the outcome, when applicable.
    pub hotkey: Option<String>,
    pub values: Map<String, Value>,
}

impl Outcome {
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert(
            "action".to_owned(),
            Value::String(self.action.as_str().to_owned()),
        );
        if let Some(button) = &self.button {
            object.insert("button".to_owned(), Value::String(button.clone()));
        }
        if let Some(button_id) = &self.button_id {
            object.insert("button_id".to_owned(), Value::String(button_id.clone()));
        }
        if let Some(button_action) = &self.button_action {
            object.insert(
                "button_action".to_owned(),
                Value::String(button_action.clone()),
            );
        }
        if let Some(menu_item) = &self.menu_item {
            object.insert("menu_item".to_owned(), Value::String(menu_item.clone()));
        }
        if let Some(hotkey) = &self.hotkey {
            object.insert("hotkey".to_owned(), Value::String(hotkey.clone()));
        }
        object.insert("values".to_owned(), Value::Object(self.values.clone()));
        Value::Object(object)
    }
}

#[derive(Debug, Clone)]
pub enum KeyAction {
    Continue,
    Finish(Outcome),
}

#[derive(Debug, Clone)]
pub enum MouseTarget {
    Control(String),
    ChoiceOption {
        id: String,
        index: usize,
    },
    Button(usize),
    MenuItem {
        button: usize,
        index: usize,
    },
    GraphItem {
        id: String,
        value: String,
    },
    DateDay {
        id: String,
        year: i32,
        month: i32,
        day: i32,
    },
    DateField(String),
    CodeCopy(String),
    ScrollBox(String),
}

/// An open dropdown menu attached to a footer button.
#[derive(Debug, Clone)]
pub struct OpenMenu {
    pub button: usize,
    pub selected: usize,
    pub area: Rect,
}

#[derive(Debug, Clone)]
pub struct MouseRegion {
    pub area: Rect,
    pub target: MouseTarget,
}

/// Location of an element in the coordinate space of its nearest enclosing
/// scroll container (or the global content buffer when `container` is `None`).
#[derive(Debug, Clone)]
pub struct ScrollTargetInfo {
    pub container: Option<String>,
    pub rect: Rect,
}

/// Geometry of a locally scrollable box or layout viewport. `viewport` is in
/// the coordinate space of `parent`, and `content_height` is the full content
/// height before clipping.
#[derive(Debug, Clone)]
pub struct ScrollContainerInfo {
    pub parent: Option<String>,
    pub viewport: Rect,
    pub content_height: u16,
}

/// An in-place numeric editor opened by Enter or a double click on a slider.
#[derive(Debug, Clone)]
pub struct SliderEdit {
    pub id: String,
    pub buffer: String,
    pub cursor: usize,
}

#[derive(Debug, Clone)]
struct SliderClick {
    id: String,
    at: Instant,
}

pub struct App {
    pub dialog: Dialog,
    pub states: HashMap<String, ControlState>,
    pub focusables: Vec<FocusTarget>,
    pub focus: usize,
    pub scroll: u16,
    pub scroll_step: u16,
    pub manual_scroll: bool,
    pub mouse_regions: Vec<MouseRegion>,
    pub radio_focus: HashMap<String, usize>,
    radio_activation: HashMap<String, RadioActivation>,
    option_navigation: HashMap<String, OptionNavigation>,
    radio_exit_on_enter: HashSet<String>,
    pub radio_active: HashMap<String, bool>,
    pub slider_edit: Option<SliderEdit>,
    /// Option indexes visible under the active fuzzy/contains filter of the
    /// surrounding searchable box, keyed by control id. Recomputed on draw.
    pub visible_options: HashMap<String, Vec<usize>>,
    search_scopes: HashMap<String, String>,
    search_ids: Vec<String>,
    last_slider_click: Option<SliderClick>,
    /// Decoded images keyed by the path exactly as it appears in the dialog.
    pub images: HashMap<String, Result<LoadedImage, String>>,
    pub menu: Option<OpenMenu>,
    pub validation_error: Option<String>,
    pub container_scroll: HashMap<String, u16>,
    pub open_date: Option<String>,
    /// Id of the select whose dropdown popup is currently open.
    pub dropdown: Option<String>,
    /// Connected filter inputs: input id -> (target id, mode).
    filter_links: HashMap<String, (String, crate::model::SearchMode)>,
    /// Filter targets whose query was just edited; the next draw resets the
    /// choice selection to the first visible option even if the order stayed
    /// the same (for example, adding a letter that every row already matches).
    pending_filter_reset: HashSet<String>,
    /// Rendered content rects by element id, used by scroll hotkeys.
    pub focus_rects: HashMap<String, Rect>,
    /// Unclipped element locations relative to their enclosing scroll container.
    pub scroll_targets: HashMap<String, ScrollTargetInfo>,
    /// Rendered local scroll container geometry keyed by box/layout id.
    pub scroll_containers: HashMap<String, ScrollContainerInfo>,
    /// Memoized natural heights of dialog elements keyed by element address
    /// and available width. Reused across draws while the visible element tree
    /// is unfiltered and unchanged.
    pub(crate) height_cache: HashMap<(usize, u16), u16>,
    /// Height of the visible content viewport on the last draw.
    pub content_height: u16,
    /// Most recently targeted local scroll container, used by PageUp/PageDown
    /// when focus is not inside a scrollable box or layout.
    active_scroll_container: Option<String>,
    /// Consecutive same-direction scroll force used to accelerate scrolling.
    scroll_force: u16,
    last_scroll_at: Option<Instant>,
    last_scroll_direction: i32,
    scroll_gesture_started: Option<Instant>,
    scroll_gesture_used: u16,
    scroll_remainder: f64,
}

impl App {
    pub fn new(mut dialog: Dialog) -> Result<Self, String> {
        dialog.hoist_layout_buttons();
        dialog.validate()?;

        let mut states = HashMap::new();
        let mut focusables = Vec::new();
        collect_state(&dialog.children, &mut states, &mut focusables, false);
        let mut search_scopes = HashMap::new();
        let mut search_ids = Vec::new();
        collect_search_scopes(&dialog.children, None, &mut search_scopes, &mut search_ids);
        let mut filter_links = HashMap::new();
        collect_filter_links(&dialog.children, &mut filter_links);
        let mut radio_focus = HashMap::new();
        let mut radio_activation = HashMap::new();
        let mut option_navigation = HashMap::new();
        let mut radio_exit_on_enter = HashSet::new();
        let mut radio_active = HashMap::new();
        collect_radios(
            &dialog.children,
            &mut radio_focus,
            &mut radio_activation,
            &mut option_navigation,
            &mut radio_exit_on_enter,
            &mut radio_active,
            false,
        );
        for (index, _) in dialog.buttons.iter().enumerate() {
            focusables.push(FocusTarget::Button(index));
        }
        let focus = dialog
            .initial_focus
            .as_ref()
            .and_then(|wanted| {
                focusables.iter().position(|target| match target {
                    FocusTarget::Control(id) => id == wanted,
                    FocusTarget::Button(index) => {
                        dialog.buttons.get(*index).and_then(|b| b.id.as_ref()) == Some(wanted)
                    }
                })
            })
            .unwrap_or(0);
        let images = load_images(&dialog.children, dialog.base_dir.as_deref());

        let app = Self {
            dialog,
            states,
            focusables,
            focus,
            scroll: 0,
            scroll_step: 5,
            manual_scroll: false,
            mouse_regions: Vec::new(),
            radio_focus,
            radio_activation,
            option_navigation,
            radio_exit_on_enter,
            radio_active,
            slider_edit: None,
            visible_options: HashMap::new(),
            search_scopes,
            search_ids,
            last_slider_click: None,
            images,
            menu: None,
            validation_error: None,
            container_scroll: HashMap::new(),
            open_date: None,
            dropdown: None,
            filter_links,
            pending_filter_reset: HashSet::new(),
            focus_rects: HashMap::new(),
            scroll_targets: HashMap::new(),
            scroll_containers: HashMap::new(),
            height_cache: HashMap::new(),
            content_height: 0,
            active_scroll_container: None,
            scroll_force: 0,
            last_scroll_at: None,
            last_scroll_direction: 0,
            scroll_gesture_started: None,
            scroll_gesture_used: 0,
            scroll_remainder: 0.0,
        };
        Ok(app)
    }

    /// Whether a text input linked to `choice_id` currently owns focus.
    pub fn filter_input_focused(&self, choice_id: &str) -> bool {
        self.focused_control().is_some_and(|input| {
            self.filter_links
                .get(input)
                .is_some_and(|(target, _)| target == choice_id)
        })
    }

    /// Whether a draw pass must reconcile the previous filtered-option map
    /// with the new one (clearing a filter also has to reset the selection).
    pub fn filter_sync_needed(&self, visible: &HashMap<String, Vec<usize>>) -> bool {
        !visible.is_empty()
            || !self.visible_options.is_empty()
            || !self.pending_filter_reset.is_empty()
    }

    /// Keep filtered choice selections pointing at a visible row. When a
    /// filter narrows or clears a list, selection returns to its first visible
    /// option, matching how the picker navigates filtered matches.
    pub fn sync_filtered_selections(&mut self, visible: &HashMap<String, Vec<usize>>) {
        let mut ids: Vec<String> = self.visible_options.keys().cloned().collect();
        for id in visible.keys() {
            if !self.visible_options.contains_key(id) {
                ids.push(id.clone());
            }
        }
        for id in ids {
            let old = self.visible_options.get(&id);
            let new = visible.get(&id);
            let query_changed = self.pending_filter_reset.remove(&id);
            if old.is_none() && new.is_none() && !query_changed {
                continue;
            }
            let order_changed = old != new;
            let Some(ControlState::Choice { options, selected }) = self.states.get_mut(&id) else {
                continue;
            };
            if options.is_empty() {
                continue;
            }
            let current = *selected;
            let target = match new {
                Some(order) if !order.is_empty() => {
                    if query_changed || order_changed || !order.contains(&current) {
                        Some(order[0])
                    } else {
                        None
                    }
                }
                Some(_) => None,
                None if query_changed || order_changed => Some(0),
                None => None,
            };
            if let Some(target) = target {
                *selected = target;
                if let Some(cursor) = self.radio_focus.get_mut(&id) {
                    *cursor = target;
                }
                if self.radio_activation.contains_key(&id) {
                    self.radio_active.insert(id.clone(), true);
                }
            }
        }
    }

    pub fn focused_control(&self) -> Option<&str> {
        match self.focusables.get(self.focus) {
            Some(FocusTarget::Control(id)) => Some(id),
            _ => None,
        }
    }

    pub fn focused_button(&self) -> Option<usize> {
        match self.focusables.get(self.focus) {
            Some(FocusTarget::Button(index)) => Some(*index),
            _ => None,
        }
    }

    pub fn state(&self, id: &str) -> Option<&ControlState> {
        self.states.get(id)
    }

    pub(crate) fn condition_matches(&self, condition: &str) -> bool {
        let condition = condition.trim();
        if let Some(id) = condition.strip_prefix('!') {
            return !self.condition_matches(id);
        }
        if let Some((id, expected)) = condition.split_once('=') {
            let Some(state) = self.states.get(id.trim()) else {
                return false;
            };
            return match state {
                ControlState::Bool(value) => value.to_string() == expected.trim(),
                ControlState::Text { value, .. } => value == expected.trim(),
                ControlState::Number { value, .. } | ControlState::Slider { value, .. } => {
                    value.to_string() == expected.trim()
                }
                ControlState::Choice { options, selected } => options
                    .get(*selected)
                    .is_some_and(|option| option.value == expected.trim()),
            };
        }
        matches!(self.states.get(condition), Some(ControlState::Bool(true)))
    }

    fn control_meta(&self, id: &str) -> Option<ControlMeta> {
        fn find(elements: &[Element], id: &str) -> Option<ControlMeta> {
            for element in elements {
                match element {
                    Element::Checkbox {
                        id: element_id,
                        meta,
                        ..
                    }
                    | Element::Text {
                        id: element_id,
                        meta,
                        ..
                    }
                    | Element::Radio {
                        id: element_id,
                        meta,
                        ..
                    }
                    | Element::Select {
                        id: element_id,
                        meta,
                        ..
                    }
                    | Element::Table {
                        id: element_id,
                        meta,
                        ..
                    }
                    | Element::Slider {
                        id: element_id,
                        meta,
                        ..
                    } if element_id == id => return Some(meta.clone()),
                    Element::Number {
                        id: element_id,
                        readonly,
                        disabled,
                        enabled_when,
                        required,
                        required_when,
                        description,
                        tooltip,
                        help,
                        ..
                    } if element_id == id => {
                        return Some(ControlMeta {
                            readonly: *readonly,
                            disabled: *disabled,
                            enabled_when: enabled_when.clone(),
                            required: *required,
                            required_when: required_when.clone(),
                            description: description.clone(),
                            tooltip: tooltip.clone(),
                            help: help.clone(),
                            ..ControlMeta::default()
                        });
                    }
                    _ => {}
                }
                if let Some(children) = element.children()
                    && let Some(found) = find(children, id)
                {
                    return Some(found);
                }
            }
            None
        }
        find(&self.dialog.children, id)
    }

    pub fn control_enabled(&self, id: &str) -> bool {
        let Some(meta) = self.control_meta(id) else {
            return true;
        };
        !meta.disabled
            && !meta.readonly
            && meta
                .enabled_when
                .as_deref()
                .is_none_or(|condition| self.condition_matches(condition))
    }

    pub fn control_visible(&self, id: &str) -> bool {
        fn find(elements: &[Element], id: &str, app: &App, parent_visible: bool) -> Option<bool> {
            for element in elements {
                let here_visible = match element {
                    Element::Box {
                        visibility, meta, ..
                    } => {
                        parent_visible
                            && *visibility == crate::model::Visibility::Visible
                            && meta
                                .visible_when
                                .as_deref()
                                .is_none_or(|condition| app.condition_matches(condition))
                    }
                    Element::Text { meta, .. } | Element::Checkbox { meta, .. } => {
                        parent_visible
                            && meta
                                .visible_when
                                .as_deref()
                                .is_none_or(|condition| app.condition_matches(condition))
                    }
                    Element::Radio { meta, .. }
                    | Element::Select { meta, .. }
                    | Element::Table { meta, .. }
                    | Element::Slider { meta, .. } => {
                        parent_visible
                            && meta
                                .visible_when
                                .as_deref()
                                .is_none_or(|condition| app.condition_matches(condition))
                    }
                    Element::Number { visible_when, .. } => {
                        parent_visible
                            && visible_when
                                .as_deref()
                                .is_none_or(|condition| app.condition_matches(condition))
                    }
                    _ => parent_visible,
                };
                if element.control_id() == Some(id) {
                    return Some(here_visible);
                }
                if let Some(children) = element.children()
                    && let Some(found) = find(children, id, app, here_visible)
                {
                    return Some(found);
                }
            }
            None
        }
        find(&self.dialog.children, id, self, true).unwrap_or(true)
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> KeyAction {
        if !matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
            self.validation_error = None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('q'))
        {
            return KeyAction::Finish(self.finish(OutcomeAction::Cancel, None));
        }

        if self.slider_edit.is_some() {
            return self.slider_edit_key(key);
        }

        if let Some(action) = self.handle_menu_key(key) {
            return action;
        }

        if let Some((hotkey, action)) = self.hotkey_action(key) {
            return self.activate_action_origin(action, None, Some(hotkey));
        }

        if let KeyCode::Char(character) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && self.dialog.search_shortcut.as_deref() == Some(character.to_string().as_str())
            && !matches!(
                self.focused_control().and_then(|id| self.state(id)),
                Some(ControlState::Text { .. })
            )
            && self.focus_search()
        {
            return KeyAction::Continue;
        }

        match key.code {
            KeyCode::Esc => {
                if self.open_date.take().is_some() {
                    return KeyAction::Continue;
                }
                if self.dropdown.is_some() {
                    self.close_dropdown();
                    return KeyAction::Continue;
                }
                return KeyAction::Finish(self.finish(OutcomeAction::Cancel, None));
            }
            KeyCode::Tab => {
                self.move_focus(1);
                return KeyAction::Continue;
            }
            KeyCode::BackTab => {
                self.move_focus(-1);
                return KeyAction::Continue;
            }
            KeyCode::Enter => {
                if self.dropdown.is_some() {
                    self.close_dropdown();
                    if self.dialog.enter_submits {
                        return self.submit(None, None);
                    }
                    return KeyAction::Continue;
                }
                if let Some(id) = self.focused_control().map(str::to_owned)
                    && matches!(
                        self.state(&id),
                        Some(ControlState::Text {
                            kind: TextKind::Date,
                            ..
                        })
                    )
                {
                    self.open_date = if self.open_date.as_deref() == Some(&id) {
                        None
                    } else {
                        Some(id)
                    };
                    return KeyAction::Continue;
                }
                if matches!(
                    self.focused_control().and_then(|id| self.state(id)),
                    Some(ControlState::Text {
                        multiline: true,
                        ..
                    })
                ) {
                    self.edit_text(|text| text.insert('\n'));
                    return KeyAction::Continue;
                }
                return self.activate_focused();
            }
            KeyCode::Up => {
                self.vertical_key(-1);
                return KeyAction::Continue;
            }
            KeyCode::Down => {
                self.vertical_key(1);
                return KeyAction::Continue;
            }
            KeyCode::Left => {
                self.horizontal_key(-1);
                return KeyAction::Continue;
            }
            KeyCode::Right => {
                self.horizontal_key(1);
                return KeyAction::Continue;
            }
            KeyCode::PageUp => {
                if !self.scroll_focused_box(-1) {
                    self.scroll_page(-1);
                }
                return KeyAction::Continue;
            }
            KeyCode::PageDown => {
                if !self.scroll_focused_box(1) {
                    self.scroll_page(1);
                }
                return KeyAction::Continue;
            }
            KeyCode::Home => {
                self.home_end_key(true);
                return KeyAction::Continue;
            }
            KeyCode::End => {
                self.home_end_key(false);
                return KeyAction::Continue;
            }
            KeyCode::Char(' ') => {
                if let Some(action) = self.space_key() {
                    return action;
                }
                return KeyAction::Continue;
            }
            KeyCode::Backspace => {
                self.edit_text(|text| text.backspace());
                return KeyAction::Continue;
            }
            KeyCode::Delete => {
                self.edit_text(|text| text.delete());
                return KeyAction::Continue;
            }
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.edit_text(|text| text.insert(character));
                return KeyAction::Continue;
            }
            _ => {}
        }

        KeyAction::Continue
    }

    /// Resolve a configured global hotkey, ignoring plain letter bindings while
    /// the user is typing into a text control.
    fn hotkey_action(&self, key: KeyEvent) -> Option<(String, ButtonAction)> {
        let focused_text = self
            .focused_control()
            .is_some_and(|id| matches!(self.state(id), Some(ControlState::Text { .. })));
        for hotkey in &self.dialog.hotkeys {
            let Ok((combo, action)) = hotkey.resolve() else {
                continue;
            };
            if combo.matches(key)
                && (!(focused_text && combo.is_plain_char()) || hotkey.while_typing)
            {
                return Some((hotkey.key.clone(), action));
            }
        }
        None
    }

    fn handle_menu_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let menu = self.menu.clone()?;
        let count = self.dialog.buttons.get(menu.button)?.menu.len();
        if count == 0 {
            self.menu = None;
            return None;
        }
        match key.code {
            KeyCode::Esc => {
                self.menu = None;
                Some(KeyAction::Continue)
            }
            KeyCode::Up => {
                if let Some(open) = &mut self.menu {
                    open.selected = cycle(open.selected, -1, count);
                }
                Some(KeyAction::Continue)
            }
            KeyCode::Down => {
                if let Some(open) = &mut self.menu {
                    open.selected = cycle(open.selected, 1, count);
                }
                Some(KeyAction::Continue)
            }
            KeyCode::Home => {
                if let Some(open) = &mut self.menu {
                    open.selected = 0;
                }
                Some(KeyAction::Continue)
            }
            KeyCode::End => {
                if let Some(open) = &mut self.menu {
                    open.selected = count.saturating_sub(1);
                }
                Some(KeyAction::Continue)
            }
            KeyCode::Enter | KeyCode::Char(' ') => Some(self.activate_menu_item()),
            KeyCode::Tab | KeyCode::BackTab => {
                self.menu = None;
                None
            }
            _ => Some(KeyAction::Continue),
        }
    }

    fn open_menu(&mut self, index: usize) -> KeyAction {
        if self
            .dialog
            .buttons
            .get(index)
            .is_some_and(|button| !button.menu.is_empty())
        {
            self.menu = Some(OpenMenu {
                button: index,
                selected: 0,
                area: Rect::default(),
            });
        }
        KeyAction::Continue
    }

    fn activate_menu_item(&mut self) -> KeyAction {
        let Some(open) = self.menu.take() else {
            return KeyAction::Continue;
        };
        let Some(button) = self.dialog.buttons.get(open.button) else {
            return KeyAction::Continue;
        };
        let Some(item) = button.menu.get(open.selected) else {
            return KeyAction::Continue;
        };
        let (action, action_name) = match item.action {
            MenuItemAction::Submit => (OutcomeAction::Submit, "submit"),
            MenuItemAction::Cancel => (OutcomeAction::Cancel, "cancel"),
        };
        let button_name = button.name().to_owned();
        let item_value = item.value().to_owned();
        let name = format!("__menu:{button_name}:{item_value}");
        let mut outcome = self.finish(action, Some(name));
        outcome.button_id = Some(button_name);
        outcome.button_action = Some(action_name.to_owned());
        outcome.menu_item = Some(item_value);
        KeyAction::Finish(outcome)
    }

    /// Handle a mouse click, with the mouse button deciding between a button's
    /// normal click action and its dropdown menu (when configured).
    pub fn handle_mouse(&mut self, column: u16, row: u16, mouse_button: MouseButton) -> KeyAction {
        self.validation_error = None;
        let Some(region) = self
            .mouse_regions
            .iter()
            .rev()
            .find(|region| {
                region
                    .area
                    .contains(ratatui::layout::Position::new(column, row))
            })
            .cloned()
        else {
            if self.menu.is_some() {
                self.menu = None;
            }
            self.close_dropdown();
            return KeyAction::Continue;
        };

        let was_open_menu_button = self.menu.as_ref().map(|open| open.button);
        if let Some(open) = &self.menu
            && !open
                .area
                .contains(ratatui::layout::Position::new(column, row))
        {
            self.menu = None;
        }

        self.manual_scroll = false;
        match region.target {
            MouseTarget::MenuItem { button, index } => {
                if let Some(position) = self
                    .focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Button(button))
                {
                    self.set_focus(position);
                }
                self.menu = Some(OpenMenu {
                    button,
                    selected: index,
                    area: Rect::default(),
                });
                self.activate_menu_item()
            }
            MouseTarget::GraphItem { id, value } => {
                if mouse_button != MouseButton::Left {
                    return KeyAction::Continue;
                }
                self.submit(Some(format!("__graph:{id}:{value}")), None)
            }
            MouseTarget::DateDay {
                id,
                year,
                month,
                day,
            } => {
                if self.control_enabled(&id)
                    && let Some(ControlState::Text { value, cursor, .. }) = self.states.get_mut(&id)
                {
                    *value = format!("{year:04}-{month:02}-{day:02}");
                    *cursor = value.chars().count();
                }
                self.open_date = None;
                KeyAction::Continue
            }
            MouseTarget::DateField(id) => {
                if self.control_enabled(&id) {
                    if let Some(position) = self.focus_position(&id) {
                        self.set_focus(position);
                    }
                    self.open_date = if self.open_date.as_deref() == Some(&id) {
                        None
                    } else {
                        Some(id)
                    };
                }
                KeyAction::Continue
            }
            MouseTarget::CodeCopy(text) => {
                copy_to_clipboard(&text);
                KeyAction::Continue
            }
            MouseTarget::ScrollBox(_) => KeyAction::Continue,
            MouseTarget::Button(index) => {
                if let Some(position) = self
                    .focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Button(index))
                {
                    self.set_focus(position);
                }
                let Some(button) = self.dialog.buttons.get(index) else {
                    return KeyAction::Continue;
                };
                if mouse_button == MouseButton::Right && button.menu.is_empty() {
                    return KeyAction::Continue;
                }
                if !button.menu.is_empty() && button.dropdown_on.opens_on(mouse_button) {
                    if was_open_menu_button == Some(index) {
                        self.menu = None;
                        return KeyAction::Continue;
                    }
                    return self.open_menu(index);
                }
                self.activate_button(index)
            }
            MouseTarget::ChoiceOption { id, index } => {
                if let Some(position) = self.focus_position(&id) {
                    self.set_focus(position);
                }
                let valid_choice = matches!(
                    self.states.get(&id),
                    Some(ControlState::Choice { options, .. }) if index < options.len()
                );
                if !valid_choice {
                    return KeyAction::Continue;
                }
                if !self.control_enabled(&id) {
                    return KeyAction::Continue;
                }
                if let Some(ControlState::Choice { selected, .. }) = self.states.get_mut(&id) {
                    *selected = index;
                }
                if let Some(cursor) = self.radio_focus.get_mut(&id) {
                    *cursor = index;
                }
                self.radio_active.insert(id.clone(), true);
                if self.dropdown.as_deref() == Some(id.as_str()) {
                    let submits = self.dialog.enter_submits;
                    self.close_dropdown();
                    if submits {
                        return self.submit(None, None);
                    }
                    return KeyAction::Continue;
                }
                if self.radio_exit_on_enter.contains(&id)
                    || self.radio_activation.get(&id) == Some(&RadioActivation::Immediate)
                {
                    self.submit(Some(format!("__radio:{id}")), None)
                } else {
                    KeyAction::Continue
                }
            }
            MouseTarget::Control(id) => {
                if !self.control_enabled(&id) {
                    return KeyAction::Continue;
                }
                if let Some(position) = self.focus_position(&id) {
                    self.set_focus(position);
                }
                if let Some(owner) = self.dropdown_owner(&id) {
                    if self.dropdown.as_deref() == Some(owner.as_str()) {
                        if let Some(position) = self.focus_position(&id) {
                            self.set_focus(position);
                        }
                        self.close_dropdown();
                    } else {
                        self.open_dropdown(&owner);
                    }
                    return KeyAction::Continue;
                }
                if matches!(self.states.get(&id), Some(ControlState::Slider { .. })) {
                    // Clicking the same slider twice in quick succession opens
                    // the numeric editor instead of nudging the track value.
                    let now = Instant::now();
                    let double = self.last_slider_click.as_ref().is_some_and(|click| {
                        click.id == id && now.duration_since(click.at) < Duration::from_millis(400)
                    });
                    self.last_slider_click = Some(SliderClick {
                        id: id.clone(),
                        at: now,
                    });
                    if double {
                        self.begin_slider_edit(&id);
                        return KeyAction::Continue;
                    }
                    if self.slider_edit.as_ref().is_some_and(|edit| edit.id == id) {
                        return KeyAction::Continue;
                    }
                } else {
                    self.last_slider_click = None;
                }
                match self.states.get_mut(&id) {
                    Some(ControlState::Bool(value)) => *value = !*value,
                    Some(ControlState::Choice { options, selected }) => {
                        *selected = cycle(*selected, 1, options.len());
                    }
                    Some(ControlState::Text { value, cursor, .. }) => {
                        *cursor = value.chars().count();
                    }
                    Some(ControlState::Slider {
                        value,
                        min,
                        max,
                        step,
                    }) => {
                        // The rendered line is `[` + bar cells + `]` + ` ` +
                        // value. Map the click onto the bar cells only; using
                        // the full line width makes the filled bar land 1-3
                        // cells short of the clicked position.
                        let bar_width = (region.area.width as usize)
                            .saturating_sub(value.to_string().len())
                            .saturating_sub(4)
                            .max(1) as i128;
                        let cell = i128::from(column.saturating_sub(region.area.x))
                            .saturating_sub(1)
                            .clamp(1, bar_width);
                        let min = i128::from(*min);
                        let max = i128::from(*max);
                        let raw = min + (max - min) * cell / bar_width;
                        let step = i128::from((*step).max(1));
                        let snapped = min + (raw - min) / step * step;
                        *value = snapped.clamp(min, max) as i64;
                    }
                    Some(ControlState::Number { .. }) => {}
                    None => {}
                }
                KeyAction::Continue
            }
        }
    }

    /// Apply one wheel scroll input. Returns whether visible state moved so
    /// the event loop only paints animation frames that actually advance.
    pub fn handle_scroll(&mut self, column: u16, row: u16, direction: i32) -> bool {
        if let Some(id) = self.mouse_regions.iter().rev().find_map(|region| {
            if !region
                .area
                .contains(ratatui::layout::Position::new(column, row))
            {
                return None;
            }
            match &region.target {
                MouseTarget::ScrollBox(id) => Some(id.clone()),
                _ => None,
            }
        }) {
            let viewport_height = self
                .scroll_containers
                .get(&id)
                .map_or(0, |info| info.viewport.height);
            let delta = self.scroll_delta(
                direction,
                WHEEL_SCROLL_STEP,
                viewport_height,
                SCROLL_FRAME_MAX_LINES,
            );
            return self.scroll_container(&id, delta);
        }
        // A wheel over a select/radio should move through its options rather
        // than scrolling the dialog container (which is a no-op when the
        // dialog already fits on screen). Fall back to the focused choice so
        // scrolling works even when the pointer sits between option rows.
        let hovered = self
            .mouse_regions
            .iter()
            .rev()
            .find(|region| {
                region
                    .area
                    .contains(ratatui::layout::Position::new(column, row))
            })
            .and_then(|region| match &region.target {
                MouseTarget::ChoiceOption { id, .. } | MouseTarget::Control(id) => Some(id.clone()),
                MouseTarget::Button(_)
                | MouseTarget::MenuItem { .. }
                | MouseTarget::DateDay { .. }
                | MouseTarget::DateField(_)
                | MouseTarget::CodeCopy(_)
                | MouseTarget::ScrollBox(_)
                | MouseTarget::GraphItem { .. } => None,
            })
            .filter(|id| matches!(self.states.get(id), Some(ControlState::Choice { .. })));
        let from_pointer = hovered.is_some();
        let choice_id = hovered.or_else(|| {
            self.focused_control()
                .filter(|id| matches!(self.states.get(*id), Some(ControlState::Choice { .. })))
                .map(str::to_owned)
        });
        if let Some(id) = choice_id {
            let focus_before = self.focus;
            if from_pointer {
                // Wheel scrolling a list linked to a filter input should move
                // the selection without pulling focus out of that input.
                let linked_filter = self.filter_links.values().any(|(target, _)| target == &id);
                if !linked_filter
                    && let Some(position) = self
                        .focusables
                        .iter()
                        .position(|target| *target == FocusTarget::Control(id.clone()))
                {
                    self.focus = position;
                }
            }
            let length = match self.states.get(&id) {
                Some(ControlState::Choice { options, .. }) => options.len(),
                _ => 0,
            };
            let order = self.choice_order(&id, length);
            if let Some(position) = order
                .iter()
                .position(|candidate| *candidate == self.current_choice(&id))
            {
                let target = if direction < 0 {
                    position.saturating_sub(1)
                } else {
                    (position + 1).min(order.len() - 1)
                };
                if let Some(index) = order.get(target) {
                    let selected_before = self.current_choice(&id);
                    let radio_before = self.radio_focus.get(&id).copied();
                    self.move_choice_cursor(&id, *index);
                    return self.focus != focus_before
                        || self.current_choice(&id) != selected_before
                        || self.radio_focus.get(&id).copied() != radio_before;
                }
            }
            if self.focus != focus_before {
                return true;
            }
        }
        let viewport_height = self.content_height;
        let delta = self.scroll_delta(
            direction,
            WHEEL_SCROLL_STEP,
            viewport_height,
            SCROLL_FRAME_MAX_LINES,
        );
        let scroll_before = self.scroll;
        self.scroll_by(delta);
        self.scroll != scroll_before
    }

    /// Convert a scroll input and its accumulated force into a signed line
    /// delta. Rapid same-direction inputs multiply the base step; pausing or
    /// reversing direction resets the multiplier. A continuous gesture is also
    /// capped to 1.5 viewport heights times scroll_speed, and each call can be
    /// limited to `max_amount` rows (one rendered frame) so fast input cannot
    /// jump more than a couple of terminal rows at a time.
    fn scroll_delta(
        &mut self,
        direction: i32,
        base: u16,
        viewport_height: u16,
        max_amount: u16,
    ) -> i32 {
        if direction == 0 || base == 0 {
            return 0;
        }
        let step_direction = direction.signum();
        let now = Instant::now();
        let rapid_same_direction = self.last_scroll_direction == step_direction
            && self
                .last_scroll_at
                .is_some_and(|last| now.saturating_duration_since(last) <= SCROLL_FORCE_WINDOW);
        let continuous_gesture = rapid_same_direction
            && self.scroll_gesture_started.is_some_and(|started| {
                now.saturating_duration_since(started) <= SCROLL_SWIPE_WINDOW
            });
        if continuous_gesture {
            self.scroll_force = self.scroll_force.saturating_add(1).min(MAX_SCROLL_FORCE);
        } else {
            self.scroll_force = 1;
            self.scroll_gesture_started = Some(now);
            self.scroll_gesture_used = 0;
            self.scroll_remainder = 0.0;
        }
        self.last_scroll_at = Some(now);
        self.last_scroll_direction = step_direction;

        let speed = self.dialog.scroll_speed;
        let viewport = f64::from(viewport_height.max(1));
        let budget = (viewport * f64::from(SCROLL_SWIPE_NUMERATOR)
            / f64::from(SCROLL_SWIPE_DENOMINATOR)
            * speed)
            .floor()
            .clamp(1.0, f64::from(u16::MAX)) as u16;
        let remaining = budget.saturating_sub(self.scroll_gesture_used);
        let scaled = f64::from(base) * f64::from(self.scroll_force) * speed + self.scroll_remainder;
        let proposed = (scaled + 1e-9).floor().max(0.0);
        let limit = remaining.min(max_amount);
        let amount = (proposed.min(f64::from(limit)) as u16).min(limit);
        if remaining == 0 || proposed > f64::from(remaining) {
            self.scroll_remainder = 0.0;
        } else {
            self.scroll_remainder = (scaled - proposed).max(0.0);
        }
        self.scroll_gesture_used = self.scroll_gesture_used.saturating_add(amount);
        if amount == 0 {
            return 0;
        }
        step_direction.saturating_mul(i32::from(amount))
    }

    fn scroll_page(&mut self, direction: i32) {
        let viewport_height = self.content_height;
        let delta = self.scroll_delta(direction, self.scroll_step, viewport_height, u16::MAX);
        self.scroll_by(delta);
    }

    /// Apply a signed row delta to a local scroll container and report whether
    /// its offset actually changed.
    fn scroll_container(&mut self, id: &str, delta: i32) -> bool {
        self.active_scroll_container = Some(id.to_owned());
        let max_scroll = self.scroll_containers.get(id).map_or(u16::MAX, |info| {
            info.content_height.saturating_sub(info.viewport.height)
        });
        let offset = self.container_scroll.entry(id.to_owned()).or_default();
        let before = *offset;
        let amount = delta.unsigned_abs().min(u32::from(u16::MAX)) as u16;
        if delta < 0 {
            *offset = offset.saturating_sub(amount);
        } else {
            *offset = offset.saturating_add(amount);
        }
        *offset = (*offset).min(max_scroll);
        self.manual_scroll = false;
        *offset != before
    }

    fn scroll_focused_box(&mut self, direction: i32) -> bool {
        let focused_button = self
            .focused_button()
            .and_then(|index| self.dialog.buttons.get(index))
            .map(|button| button.name().to_owned());
        let target = self
            .focused_control()
            .map(str::to_owned)
            .or(focused_button)
            .or_else(|| {
                self.active_scroll_container
                    .clone()
                    .filter(|id| self.scroll_containers.contains_key(id))
            });
        let Some(control_id) = target else {
            return false;
        };
        let box_id = if self.scroll_containers.contains_key(&control_id) {
            control_id
        } else {
            let Some(found) = find_scroll_box_for_focus(
                &self.dialog.children,
                &control_id,
                &self.dialog.buttons,
                None,
            ) else {
                return false;
            };
            found
        };
        let viewport_height = self
            .scroll_containers
            .get(&box_id)
            .map_or(0, |info| info.viewport.height);
        let delta = self.scroll_delta(direction, self.scroll_step, viewport_height, u16::MAX);
        self.scroll_container(&box_id, delta);
        true
    }

    fn scroll_by(&mut self, delta: i32) {
        self.manual_scroll = true;
        if delta < 0 {
            self.scroll = self
                .scroll
                .saturating_sub(delta.unsigned_abs().min(u32::from(u16::MAX)) as u16);
        } else {
            self.scroll = self
                .scroll
                .saturating_add(delta.min(i32::from(u16::MAX)) as u16);
        }
    }

    fn activate_focused(&mut self) -> KeyAction {
        match self.focusables.get(self.focus).cloned() {
            Some(FocusTarget::Button(index)) if self.dialog.enter_submits => {
                let opens_menu = self.dialog.buttons.get(index).is_some_and(|button| {
                    !button.menu.is_empty() && button.dropdown_on.keyboard_enter_opens()
                });
                if opens_menu {
                    self.open_menu(index)
                } else {
                    self.activate_button(index)
                }
            }
            Some(FocusTarget::Button(_)) => KeyAction::Continue,
            Some(FocusTarget::Control(id))
                if matches!(
                    self.states.get(&id),
                    Some(ControlState::Slider { .. } | ControlState::Number { .. })
                ) =>
            {
                // Enter on a slider opens its numeric value editor; pressing
                // Enter again applies the typed number.
                self.begin_slider_edit(&id);
                KeyAction::Continue
            }
            Some(FocusTarget::Control(id))
                if self.radio_activation.get(&id) == Some(&RadioActivation::Enter) =>
            {
                let selected = match self.states.get(&id) {
                    Some(ControlState::Choice { options, selected }) => (*selected, options.len()),
                    _ => return KeyAction::Continue,
                };
                let (selected, length) = selected;
                let order = self.choice_order(&id, length);
                let candidate = self
                    .radio_focus
                    .get(&id)
                    .copied()
                    .filter(|candidate| order.contains(candidate))
                    .or_else(|| order.first().copied())
                    .unwrap_or(selected);
                if let Some(ControlState::Choice { selected, .. }) = self.states.get_mut(&id) {
                    *selected = candidate;
                }
                if let Some(cursor) = self.radio_focus.get_mut(&id) {
                    *cursor = candidate;
                }
                self.radio_active.insert(id.clone(), true);
                if self.radio_exit_on_enter.contains(&id) {
                    return self.submit(Some(format!("__radio:{id}")), None);
                }
                if !self.dialog.enter_submits {
                    return KeyAction::Continue;
                }
                if candidate != selected {
                    return KeyAction::Continue;
                }
                self.submit(None, None)
            }
            Some(FocusTarget::Control(_)) if !self.dialog.enter_submits => KeyAction::Continue,
            Some(FocusTarget::Control(_)) | None => self.submit(None, None),
        }
    }

    fn activate_button(&mut self, index: usize) -> KeyAction {
        let Some(button) = self.dialog.buttons.get(index) else {
            return KeyAction::Continue;
        };
        let name = button.name().to_owned();
        let action = button.action.clone();
        if matches!(action, ButtonAction::Cancel) {
            let mut outcome = self.finish(OutcomeAction::Cancel, Some(name.clone()));
            outcome.button_id = Some(name);
            outcome.button_action = Some("cancel".to_owned());
            return KeyAction::Finish(outcome);
        }
        let mut result = self.activate_action(action.clone(), Some(name.clone()));
        if let KeyAction::Finish(outcome) = &mut result {
            outcome.button_id = Some(name);
            outcome.button_action = Some(button_action_name(&action));
        }
        result
    }

    fn activate_action(&mut self, action: ButtonAction, button: Option<String>) -> KeyAction {
        self.activate_action_origin(action, button, None)
    }

    fn activate_action_origin(
        &mut self,
        action: ButtonAction,
        button: Option<String>,
        hotkey: Option<String>,
    ) -> KeyAction {
        match action {
            ButtonAction::Submit => self.submit_with_hotkey(button, None, hotkey),
            ButtonAction::Cancel => {
                let mut outcome = self.finish(OutcomeAction::Cancel, None);
                outcome.hotkey = hotkey;
                KeyAction::Finish(outcome)
            }
            ButtonAction::Reset => {
                self.reset_all();
                KeyAction::Continue
            }
            ButtonAction::ResetControl(id) => {
                self.reset_element(&id);
                KeyAction::Continue
            }
            ButtonAction::ResetBox(id) => {
                self.reset_box(&id);
                KeyAction::Continue
            }
            ButtonAction::Focus(id) => {
                if let Some(position) = self.focus_target_position(&id) {
                    self.set_focus(position);
                }
                KeyAction::Continue
            }
            ButtonAction::Scroll(id) => {
                self.scroll_to_target(&id);
                KeyAction::Continue
            }
            ButtonAction::Move(id) => {
                if let Some(position) = self.focus_target_position(&id) {
                    self.set_focus(position);
                }
                self.scroll_to_target(&id);
                KeyAction::Continue
            }
            ButtonAction::Navigate(id) => {
                if let Some(position) = self.focus_target_position(&id) {
                    self.set_focus(position);
                }
                self.scroll_to_target(&id);
                KeyAction::Continue
            }
            ButtonAction::FocusNext => {
                self.move_focus(1);
                KeyAction::Continue
            }
            ButtonAction::FocusPrevious => {
                self.move_focus(-1);
                KeyAction::Continue
            }
            ButtonAction::Toggle(id) => {
                if self.control_enabled(&id)
                    && let Some(ControlState::Bool(value)) = self.states.get_mut(&id)
                {
                    *value = !*value;
                }
                KeyAction::Continue
            }
            ButtonAction::ChoiceNext(id) => {
                self.navigate_choice(&id, 1, true);
                KeyAction::Continue
            }
            ButtonAction::ChoicePrevious(id) => {
                self.navigate_choice(&id, -1, true);
                KeyAction::Continue
            }
            ButtonAction::SubmitSection(id) => {
                let children = match Self::find_box_element(&self.dialog.children, &id) {
                    Some(Element::Box { children, .. })
                    | Some(Element::Layout { children, .. }) => children.clone(),
                    _ => return KeyAction::Continue,
                };
                self.submit_with_hotkey(Some(format!("section:{id}")), Some(&children), hotkey)
            }
        }
    }

    fn focus_target_position(&self, id: &str) -> Option<usize> {
        self.focusables.iter().position(|target| match target {
            FocusTarget::Control(control) => control == id,
            FocusTarget::Button(index) => self
                .dialog
                .buttons
                .get(*index)
                .is_some_and(|button| button.name() == id),
        })
    }

    fn scroll_to_target(&mut self, id: &str) {
        // Navigating to a scroll container itself shows its top.
        if self.scroll_containers.contains_key(id) {
            self.container_scroll.insert(id.to_owned(), 0);
            self.active_scroll_container = Some(id.to_owned());
        }
        let Some(target) = self.scroll_targets.get(id).cloned() else {
            if let Some(rect) = self.focus_rects.get(id).copied() {
                let height = self.content_height.max(1);
                if rect.y < self.scroll {
                    self.scroll = rect.y;
                } else if rect.bottom() > self.scroll.saturating_add(height) {
                    self.scroll = rect.bottom().saturating_sub(height);
                }
                self.manual_scroll = true;
            }
            return;
        };
        if target.container.is_some() {
            self.active_scroll_container = target.container.clone();
        }
        let mut container = target.container;
        let mut rect = target.rect;
        while let Some(container_id) = container {
            let Some(info) = self.scroll_containers.get(&container_id).cloned() else {
                break;
            };
            let view_height = info.viewport.height.max(1);
            let max_scroll = info.content_height.saturating_sub(view_height);
            let mut offset = self
                .container_scroll
                .get(&container_id)
                .copied()
                .unwrap_or(0)
                .min(max_scroll);
            if rect.y < offset || rect.bottom() > offset.saturating_add(view_height) {
                // Align the target's top edge when it is out of view so
                // navigation links land on the start of the target section.
                offset = rect.y;
            }
            offset = offset.min(max_scroll);
            self.container_scroll.insert(container_id, offset);
            rect = info.viewport;
            container = info.parent;
        }
        let height = self.content_height.max(1);
        if rect.y < self.scroll || rect.bottom() > self.scroll.saturating_add(height) {
            self.scroll = rect.y;
        }
        self.manual_scroll = true;
    }

    fn finish(&mut self, action: OutcomeAction, button: Option<String>) -> Outcome {
        let mut values = Map::new();
        for target in &self.focusables {
            if let FocusTarget::Control(id) = target
                && let Some(state) = self.states.get(id)
            {
                // A filtered list may have hidden the previously selected
                // option; submit the first visible match instead of a stale one.
                let value = match state {
                    ControlState::Choice { options, selected } => {
                        match self.visible_options.get(id) {
                            Some(order) if order.is_empty() => Value::String(String::new()),
                            Some(order) if !order.contains(selected) => options
                                .get(order[0])
                                .map_or(Value::Null, |option| Value::String(option.value.clone())),
                            _ => state.to_json(),
                        }
                    }
                    _ => state.to_json(),
                };
                values.insert(id.clone(), value);
            }
        }
        Outcome {
            action,
            button,
            button_id: None,
            button_action: None,
            menu_item: None,
            hotkey: None,
            values,
        }
    }

    fn submit(&mut self, button: Option<String>, scope: Option<&[Element]>) -> KeyAction {
        self.submit_with_hotkey(button, scope, None)
    }

    fn submit_with_hotkey(
        &mut self,
        button: Option<String>,
        scope: Option<&[Element]>,
        hotkey: Option<String>,
    ) -> KeyAction {
        let elements = scope.unwrap_or(&self.dialog.children);
        if let Some((id, message)) = self.validate_elements(elements) {
            self.validation_error = Some(format!("{id}: {message}"));
            if let Some(position) = self
                .focusables
                .iter()
                .position(|target| *target == FocusTarget::Control(id.clone()))
            {
                self.focus = position;
                self.manual_scroll = false;
            }
            return KeyAction::Continue;
        }
        self.validation_error = None;
        let mut outcome = self.finish(OutcomeAction::Submit, button);
        outcome.hotkey = hotkey;
        if let Some(scope) = scope {
            let mut ids = Vec::new();
            collect_control_ids(scope, &mut ids);
            outcome.values.retain(|key, _| ids.contains(key));
        }
        KeyAction::Finish(outcome)
    }

    fn validate_elements(&self, elements: &[Element]) -> Option<(String, String)> {
        for element in elements {
            match element {
                Element::Box {
                    children,
                    meta,
                    visibility,
                    ..
                } => {
                    if *visibility != crate::model::Visibility::Visible
                        || meta
                            .visible_when
                            .as_deref()
                            .is_some_and(|condition| !self.condition_matches(condition))
                    {
                        continue;
                    }
                    if let Some(error) = self.validate_elements(children) {
                        return Some(error);
                    }
                }
                Element::Text {
                    id,
                    min_length,
                    max_length,
                    pattern,
                    kind,
                    meta,
                    ..
                } => {
                    if !meta
                        .visible_when
                        .as_deref()
                        .is_none_or(|condition| self.condition_matches(condition))
                        || !self.control_enabled(id)
                    {
                        continue;
                    }
                    let value = match self.states.get(id) {
                        Some(ControlState::Text { value, .. }) => value.as_str(),
                        _ => "",
                    };
                    let required = meta.required
                        || meta
                            .required_when
                            .as_deref()
                            .is_some_and(|condition| self.condition_matches(condition));
                    if required && value.trim().is_empty() {
                        return Some((id.clone(), "a value is required".into()));
                    }
                    if !value.is_empty()
                        && min_length.is_some_and(|minimum| value.chars().count() < minimum)
                    {
                        return Some((
                            id.clone(),
                            format!(
                                "must contain at least {} characters",
                                min_length.unwrap_or_default()
                            ),
                        ));
                    }
                    if !value.is_empty()
                        && max_length.is_some_and(|maximum| value.chars().count() > maximum)
                    {
                        return Some((
                            id.clone(),
                            format!(
                                "must contain at most {} characters",
                                max_length.unwrap_or_default()
                            ),
                        ));
                    }
                    if !value.is_empty()
                        && pattern.as_deref().is_some_and(|pattern| {
                            regex::Regex::new(pattern).is_ok_and(|regex| !regex.is_match(value))
                        })
                    {
                        return Some((id.clone(), "does not match the required pattern".into()));
                    }
                    if !value.is_empty() && *kind == TextKind::Date && !valid_date(value) {
                        return Some((id.clone(), "enter a valid date as YYYY-MM-DD".into()));
                    }
                    if !value.is_empty() && *kind == TextKind::Time && !valid_time(value) {
                        return Some((
                            id.clone(),
                            "enter a valid time as HH:MM or HH:MM:SS".into(),
                        ));
                    }
                    if !value.is_empty() && *kind == TextKind::Color && !valid_hex_color(value) {
                        return Some((id.clone(), "enter a color as #RRGGBB".into()));
                    }
                }
                Element::Checkbox { id, meta, .. } => {
                    if !meta
                        .visible_when
                        .as_deref()
                        .is_none_or(|condition| self.condition_matches(condition))
                        || !self.control_enabled(id)
                    {
                        continue;
                    }
                    let required = meta.required
                        || meta
                            .required_when
                            .as_deref()
                            .is_some_and(|condition| self.condition_matches(condition));
                    if required && !matches!(self.states.get(id), Some(ControlState::Bool(true))) {
                        return Some((id.clone(), "must be enabled".into()));
                    }
                }
                Element::Radio { id, meta, .. } => {
                    if !self.control_visible(id) || !self.control_enabled(id) {
                        continue;
                    }
                    let required = meta.required
                        || meta
                            .required_when
                            .as_deref()
                            .is_some_and(|condition| self.condition_matches(condition));
                    if required && !self.radio_active.get(id).copied().unwrap_or(false) {
                        return Some((id.clone(), "choose an option".into()));
                    }
                }
                Element::Select { id, meta, .. } => {
                    if !self.control_visible(id) || !self.control_enabled(id) {
                        continue;
                    }
                    let required = meta.required
                        || meta
                            .required_when
                            .as_deref()
                            .is_some_and(|condition| self.condition_matches(condition));
                    if required
                        && matches!(self.states.get(id), Some(ControlState::Choice { options, .. }) if options.is_empty())
                    {
                        return Some((id.clone(), "choose an option".into()));
                    }
                }
                Element::Table { id, rows, meta, .. } => {
                    if !self.control_visible(id) || !self.control_enabled(id) {
                        continue;
                    }
                    let required = meta.required
                        || meta
                            .required_when
                            .as_deref()
                            .is_some_and(|condition| self.condition_matches(condition));
                    if required && rows.is_empty() {
                        return Some((id.clone(), "choose a row".into()));
                    }
                }
                Element::Number {
                    id,
                    min,
                    max,
                    pattern,
                    required,
                    required_when,
                    ..
                } => {
                    if !self.control_visible(id) || !self.control_enabled(id) {
                        continue;
                    }
                    let value = match self.states.get(id) {
                        Some(ControlState::Number { value, .. }) => *value,
                        _ => 0,
                    };
                    if *required
                        || required_when
                            .as_deref()
                            .is_some_and(|condition| self.condition_matches(condition))
                    { /* numeric inputs always carry a value */
                    }
                    if min.is_some_and(|minimum| value < minimum) {
                        return Some((
                            id.clone(),
                            format!("must be at least {}", min.unwrap_or_default()),
                        ));
                    }
                    if max.is_some_and(|maximum| value > maximum) {
                        return Some((
                            id.clone(),
                            format!("must be at most {}", max.unwrap_or_default()),
                        ));
                    }
                    if pattern.as_deref().is_some_and(|pattern| {
                        regex::Regex::new(pattern)
                            .is_ok_and(|regex| !regex.is_match(&value.to_string()))
                    }) {
                        return Some((id.clone(), "does not match the required pattern".into()));
                    }
                }
                Element::Row { children, .. }
                | Element::Column { children, .. }
                | Element::Grid { children, .. } => {
                    if let Some(error) = self.validate_elements(children) {
                        return Some(error);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn reset_all(&mut self) {
        self.validation_error = None;
        let mut states = HashMap::new();
        let mut controls = Vec::new();
        collect_state(&self.dialog.children, &mut states, &mut controls, true);
        self.radio_focus.clear();
        self.radio_activation.clear();
        self.option_navigation.clear();
        self.radio_exit_on_enter.clear();
        self.radio_active.clear();
        collect_radios(
            &self.dialog.children,
            &mut self.radio_focus,
            &mut self.radio_activation,
            &mut self.option_navigation,
            &mut self.radio_exit_on_enter,
            &mut self.radio_active,
            true,
        );
        self.states = states;
        self.focus = 0;
        self.scroll = 0;
        self.manual_scroll = false;
        self.scroll_force = 0;
        self.last_scroll_at = None;
        self.last_scroll_direction = 0;
        self.scroll_gesture_started = None;
        self.scroll_gesture_used = 0;
        self.scroll_remainder = 0.0;
        self.slider_edit = None;
        self.visible_options.clear();
        self.last_slider_click = None;
        self.menu = None;
        self.container_scroll.clear();
        self.open_date = None;
    }

    pub(crate) fn find_select_element<'a>(
        elements: &'a [Element],
        id: &str,
    ) -> Option<&'a Element> {
        for element in elements {
            if let Element::Select { id: select_id, .. } = element
                && select_id == id
            {
                return Some(element);
            }
            if let Some(children) = element.children()
                && let Some(found) = Self::find_select_element(children, id)
            {
                return Some(found);
            }
        }
        None
    }

    /// The dropdown select owning `id`, if `id` is a dropdown select or its
    /// inline search input.
    fn dropdown_owner(&self, id: &str) -> Option<String> {
        let select_id = id.strip_prefix("__ratl_search_").unwrap_or(id);
        let element = Self::find_select_element(&self.dialog.children, select_id)?;
        match element {
            Element::Select { dropdown: true, .. } => Some(select_id.to_owned()),
            _ => None,
        }
    }

    fn focus_position(&self, id: &str) -> Option<usize> {
        self.focusables
            .iter()
            .position(|target| *target == FocusTarget::Control(id.to_owned()))
    }

    /// Change focus, dismissing an open dropdown popup when focus leaves it.
    /// Dropdowns stay collapsed on focus; they are toggled by clicks, typing,
    /// or the search shortcut.
    fn set_focus(&mut self, position: usize) {
        self.focus = position;
        self.manual_scroll = false;
        let focused = self.focused_control().map(str::to_owned);
        let owner = focused.as_deref().and_then(|id| self.dropdown_owner(id));
        if owner != self.dropdown {
            self.dismiss_dropdown();
        }
    }

    /// Clear dropdown state without overriding the new focus position.
    fn dismiss_dropdown(&mut self) {
        let Some(id) = self.dropdown.take() else {
            return;
        };
        if let Some(ControlState::Text { value, cursor, .. }) =
            self.states.get_mut(&format!("__ratl_search_{id}"))
        {
            value.clear();
            *cursor = 0;
        }
        self.visible_options.remove(&id);
    }

    fn open_dropdown(&mut self, id: &str) {
        let Some(element) = Self::find_select_element(&self.dialog.children, id) else {
            return;
        };
        let Element::Select { search, .. } = element else {
            return;
        };
        if let Some(ControlState::Text { value, cursor, .. }) =
            self.states.get_mut(&format!("__ratl_search_{id}"))
        {
            value.clear();
            *cursor = 0;
        }
        self.visible_options.remove(id);
        self.dropdown = Some(id.to_owned());
        let target = if *search != crate::model::SearchMode::None {
            format!("__ratl_search_{id}")
        } else {
            id.to_owned()
        };
        if let Some(position) = self.focus_position(&target) {
            self.focus = position;
            self.manual_scroll = false;
        }
    }

    fn close_dropdown(&mut self) {
        let Some(id) = self.dropdown.take() else {
            return;
        };
        if let Some(ControlState::Text { value, cursor, .. }) =
            self.states.get_mut(&format!("__ratl_search_{id}"))
        {
            value.clear();
            *cursor = 0;
        }
        self.visible_options.remove(&id);
        let collapsed = format!("__ratl_search_{id}");
        let target = if self.focus_position(&collapsed).is_some() {
            collapsed
        } else {
            id
        };
        if let Some(position) = self.focus_position(&target) {
            self.focus = position;
        }
    }

    fn find_control_element<'a>(elements: &'a [Element], id: &str) -> Option<&'a Element> {
        for element in elements {
            if element.control_id() == Some(id) {
                return Some(element);
            }
            if let Element::Box {
                id: Some(box_id),
                search,
                ..
            } = element
                && format!("__ratl_search_{box_id}") == id
                && *search != crate::model::SearchMode::None
            {
                return Some(element);
            }
            if let Some(children) = element.children()
                && let Some(found) = Self::find_control_element(children, id)
            {
                return Some(found);
            }
        }
        None
    }

    fn reset_element(&mut self, id: &str) {
        self.validation_error = None;
        let Some(element) = Self::find_control_element(&self.dialog.children, id) else {
            return;
        };
        let mut states = HashMap::new();
        let mut focusables = Vec::new();
        collect_state(
            std::slice::from_ref(element),
            &mut states,
            &mut focusables,
            true,
        );
        for (key, value) in states {
            self.states.insert(key, value);
        }
        if let Element::Radio {
            id,
            selected,
            activation,
            navigation,
            exit_on_enter,
            start_unselected,
            ..
        } = element
        {
            let reset_selected = match self.states.get(id) {
                Some(ControlState::Choice { selected, .. }) => *selected,
                _ => *selected,
            };
            self.radio_focus.insert(id.clone(), reset_selected);
            self.radio_activation.insert(id.clone(), *activation);
            self.option_navigation.insert(id.clone(), *navigation);
            if *exit_on_enter {
                self.radio_exit_on_enter.insert(id.clone());
            } else {
                self.radio_exit_on_enter.remove(id);
            }
            self.radio_active.insert(id.clone(), !*start_unselected);
        }
        if id.starts_with("__ratl_search_") {
            self.visible_options.clear();
        }
    }

    fn find_box_element<'a>(elements: &'a [Element], id: &str) -> Option<&'a Element> {
        for element in elements {
            match element {
                Element::Box {
                    id: Some(box_id), ..
                }
                | Element::Layout {
                    id: Some(box_id), ..
                } if box_id == id => return Some(element),
                _ => {}
            }
            if let Some(children) = element.children()
                && let Some(found) = Self::find_box_element(children, id)
            {
                return Some(found);
            }
        }
        None
    }

    fn reset_box(&mut self, id: &str) {
        let (has_search, mut ids) = match Self::find_box_element(&self.dialog.children, id) {
            Some(Element::Box {
                search, children, ..
            }) => {
                let mut ids = Vec::new();
                collect_control_ids(children, &mut ids);
                (*search != crate::model::SearchMode::None, ids)
            }
            Some(Element::Layout { children, .. }) => {
                let mut ids = Vec::new();
                collect_control_ids(children, &mut ids);
                (false, ids)
            }
            _ => return,
        };
        if has_search {
            self.reset_element(&format!("__ratl_search_{id}"));
        }
        for control_id in ids.drain(..) {
            self.reset_element(&control_id);
        }
        self.container_scroll.insert(id.to_owned(), 0);
    }

    fn move_focus(&mut self, delta: i32) {
        if self.focusables.is_empty() {
            return;
        }
        let length = self.focusables.len() as i32;
        let step = if delta.is_negative() { -1 } else { 1 };
        for offset in 1..=length {
            let next = (self.focus as i32 + step * offset).rem_euclid(length) as usize;
            let enabled = match &self.focusables[next] {
                FocusTarget::Control(id) => self.control_visible(id) && self.control_enabled(id),
                FocusTarget::Button(_) => true,
            };
            if enabled {
                self.set_focus(next);
                break;
            }
        }
        self.manual_scroll = false;
    }

    fn focus_search(&mut self) -> bool {
        let scoped = self
            .focused_control()
            .and_then(|id| self.search_scopes.get(id))
            .cloned();
        let target = scoped
            .or_else(|| self.search_ids.first().cloned())
            .and_then(|id| {
                self.focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Control(id.clone()))
                    .map(|position| (id, position))
            });
        let Some((id, position)) = target else {
            return false;
        };
        self.set_focus(position);
        if let Some(owner) = self.dropdown_owner(&id) {
            self.open_dropdown(&owner);
        }
        if let Some(ControlState::Text { value, cursor, .. }) = self.states.get_mut(&id) {
            *cursor = value.chars().count();
        }
        true
    }

    fn vertical_key(&mut self, delta: i32) {
        let Some(FocusTarget::Control(id)) = self.focusables.get(self.focus).cloned() else {
            self.move_focus(delta);
            return;
        };
        if !self.control_visible(&id) || !self.control_enabled(&id) {
            self.move_focus(delta);
            return;
        }
        // Arrow keys on an open dropdown's search input or a connected filter
        // input move through the filtered list's options.
        let linked_choice = self
            .dropdown_owner(&id)
            .or_else(|| self.filter_links.get(&id).map(|(target, _)| target.clone()));
        if let Some(target) = linked_choice
            && matches!(self.states.get(&target), Some(ControlState::Choice { .. }))
        {
            self.navigate_choice(&target, delta, true);
            return;
        }
        if matches!(
            self.states.get(&id),
            Some(ControlState::Text {
                kind: TextKind::Date | TextKind::Time | TextKind::Color,
                ..
            })
        ) {
            self.adjust_special_text(&id, delta);
            return;
        }
        if matches!(
            self.states.get(&id),
            Some(ControlState::Text {
                multiline: true,
                ..
            })
        ) {
            self.move_text_vertical(&id, delta);
            return;
        }
        self.navigate_choice(&id, delta, false);
    }

    fn navigate_choice(&mut self, id: &str, delta: i32, stay_on_target: bool) {
        let navigation = self.option_navigation.get(id).copied().unwrap_or_default();
        if navigation == OptionNavigation::Focus {
            if !stay_on_target {
                self.move_focus(delta);
            }
            return;
        }

        let Some(ControlState::Choice { options, .. }) = self.states.get(id) else {
            if !stay_on_target {
                self.move_focus(delta);
            }
            return;
        };
        let order = self.choice_order(id, options.len());
        if order.is_empty() {
            if !stay_on_target {
                self.move_focus(delta);
            }
            return;
        }
        let effective_navigation = if stay_on_target {
            OptionNavigation::Options
        } else {
            navigation
        };
        let current = self.current_choice(id);
        let position = order.iter().position(|candidate| *candidate == current);
        let target = match (effective_navigation, position, delta.cmp(&0)) {
            (OptionNavigation::Options, None, direction) => Some(if direction.is_gt() {
                order[0]
            } else {
                *order.last().unwrap_or(&order[0])
            }),
            (OptionNavigation::Options, Some(position), _) => {
                Some(order[cycle(position, delta, order.len())])
            }
            (OptionNavigation::OptionsThenFocus, None, direction) => Some(if direction.is_gt() {
                order[0]
            } else {
                order.last().copied().unwrap_or(order[0])
            }),
            (OptionNavigation::OptionsThenFocus, Some(position), direction)
                if direction.is_gt() && position + 1 < order.len() =>
            {
                Some(order[position + 1])
            }
            (OptionNavigation::OptionsThenFocus, Some(position), direction)
                if direction.is_lt() && position > 0 =>
            {
                Some(order[position - 1])
            }
            (OptionNavigation::OptionsThenFocus, Some(_), _) => {
                self.move_focus(delta);
                None
            }
            (OptionNavigation::Focus, _, _) => None,
        };
        if let Some(target) = target {
            self.move_choice_cursor(id, target);
        }
    }

    fn move_text_vertical(&mut self, id: &str, delta: i32) {
        let Some(ControlState::Text { value, cursor, .. }) = self.states.get_mut(id) else {
            return;
        };
        let chars: Vec<char> = value.chars().collect();
        let current = (*cursor).min(chars.len());
        let line_start = chars[..current]
            .iter()
            .rposition(|character| *character == '\n')
            .map_or(0, |index| index + 1);
        let column = current - line_start;
        if delta < 0 {
            if line_start == 0 {
                return;
            }
            let previous_end = line_start - 1;
            let previous_start = chars[..previous_end]
                .iter()
                .rposition(|character| *character == '\n')
                .map_or(0, |index| index + 1);
            *cursor = previous_start + column.min(previous_end - previous_start);
        } else {
            let line_end = chars[current..]
                .iter()
                .position(|character| *character == '\n')
                .map_or(chars.len(), |offset| current + offset);
            if line_end == chars.len() {
                return;
            }
            let next_start = line_end + 1;
            let next_end = chars[next_start..]
                .iter()
                .position(|character| *character == '\n')
                .map_or(chars.len(), |offset| next_start + offset);
            *cursor = next_start + column.min(next_end - next_start);
        }
    }

    fn adjust_special_text(&mut self, id: &str, delta: i32) {
        let Some(ControlState::Text {
            value,
            cursor,
            kind,
            ..
        }) = self.states.get_mut(id)
        else {
            return;
        };
        match kind {
            TextKind::Time => {
                let parts: Vec<u32> = value
                    .split(':')
                    .map(|part| part.parse().unwrap_or(0))
                    .collect();
                let mut time = [0u32, 0, 0];
                for (target, part) in time.iter_mut().zip(parts) {
                    *target = part;
                }
                let part = (*cursor / 3).min(2);
                let maximum = if part == 0 { 23 } else { 59 };
                time[part] = (time[part] as i32 + delta).rem_euclid(maximum + 1) as u32;
                let include_seconds = value.matches(':').count() > 1;
                *value = if include_seconds {
                    format!("{:02}:{:02}:{:02}", time[0], time[1], time[2])
                } else {
                    format!("{:02}:{:02}", time[0], time[1])
                };
                *cursor = (*cursor).min(value.chars().count());
            }
            TextKind::Date => {
                let parts: Vec<i32> = value
                    .split('-')
                    .map(|part| part.parse().unwrap_or(1))
                    .collect();
                let mut date = [2000, 1, 1];
                for (target, part) in date.iter_mut().zip(parts) {
                    *target = part;
                }
                let part = if *cursor < 4 {
                    0
                } else if *cursor < 7 {
                    1
                } else {
                    2
                };
                if part == 0 {
                    date[0] = (date[0] + delta).clamp(1, 9999);
                }
                if part == 1 {
                    date[1] = (date[1] - 1 + delta).rem_euclid(12) + 1;
                }
                let days = days_in_month(date[0], date[1]);
                if part == 2 {
                    date[2] = (date[2] - 1 + delta).rem_euclid(days) + 1;
                }
                date[2] = date[2].clamp(1, days);
                *value = format!("{:04}-{:02}-{:02}", date[0], date[1], date[2]);
                *cursor = (*cursor).min(value.chars().count());
            }
            TextKind::Color => {
                let mut hex = value.strip_prefix('#').unwrap_or("000000").to_owned();
                if hex.len() != 6 {
                    hex = "000000".to_owned();
                }
                let byte = (*cursor / 2).min(2);
                if let Ok(number) = u8::from_str_radix(&hex[byte * 2..byte * 2 + 2], 16) {
                    let next = (i16::from(number) + delta as i16 * 4).rem_euclid(256) as u8;
                    hex.replace_range(byte * 2..byte * 2 + 2, &format!("{next:02X}"));
                }
                *value = format!("#{hex}");
                *cursor = (*cursor).min(value.chars().count());
            }
            _ => {}
        }
    }

    fn move_choice_cursor(&mut self, id: &str, target: usize) {
        if self.radio_activation.get(id) == Some(&RadioActivation::Enter) {
            self.radio_focus.insert(id.to_owned(), target);
        } else if let Some(ControlState::Choice { selected, .. }) = self.states.get_mut(id) {
            *selected = target;
            if let Some(cursor) = self.radio_focus.get_mut(id) {
                *cursor = target;
            }
            if self.radio_activation.contains_key(id) {
                self.radio_active.insert(id.to_owned(), true);
            }
        }
        self.manual_scroll = false;
    }

    fn horizontal_key(&mut self, delta: i32) {
        let Some(target) = self.focusables.get(self.focus).cloned() else {
            return;
        };
        match target {
            FocusTarget::Control(id) => {
                if !self.control_enabled(&id) {
                    return;
                }
                if matches!(self.states.get(&id), Some(ControlState::Choice { .. })) {
                    self.move_focus(delta);
                    return;
                }
                if !matches!(
                    self.states.get(&id),
                    Some(
                        ControlState::Slider { .. }
                            | ControlState::Number { .. }
                            | ControlState::Text { .. }
                    )
                ) {
                    self.move_focus(delta);
                    return;
                }
                match self.states.get_mut(&id) {
                    Some(ControlState::Slider {
                        value,
                        min,
                        max,
                        step,
                        ..
                    }) => {
                        let next = if delta < 0 {
                            value.saturating_sub(i64::from(*step))
                        } else {
                            value.saturating_add(i64::from(*step))
                        };
                        *value = next.clamp(*min, *max);
                    }
                    Some(ControlState::Number {
                        value,
                        min,
                        max,
                        step,
                    }) => {
                        let next = if delta < 0 {
                            value.saturating_sub(i64::from(*step))
                        } else {
                            value.saturating_add(i64::from(*step))
                        };
                        *value = next.clamp(*min, *max);
                    }
                    Some(ControlState::Text { cursor, value, .. }) => {
                        if delta < 0 {
                            *cursor = cursor.saturating_sub(1);
                        } else {
                            *cursor = (*cursor + 1).min(value.chars().count());
                        }
                    }
                    _ => {}
                }
            }
            FocusTarget::Button(_) => self.move_focus(delta),
        }
    }

    fn home_end_key(&mut self, home: bool) {
        let Some(id) = self.focused_control().map(str::to_owned) else {
            return;
        };
        if !self.control_visible(&id) || !self.control_enabled(&id) {
            return;
        }
        if self.radio_activation.get(&id) == Some(&RadioActivation::Enter) {
            let (length, selected) = match self.states.get(&id) {
                Some(ControlState::Choice { options, selected }) => (options.len(), *selected),
                _ => return,
            };
            let order = self.choice_order(&id, length);
            let target = if home {
                order.first().copied().unwrap_or(selected)
            } else {
                order.last().copied().unwrap_or(selected)
            };
            if let Some(cursor) = self.radio_focus.get_mut(&id) {
                *cursor = target;
            }
            return;
        }
        let length = match self.states.get(&id) {
            Some(ControlState::Choice { options, .. }) => options.len(),
            _ => 0,
        };
        let order = self.choice_order(&id, length);
        match self.states.get_mut(&id) {
            Some(ControlState::Text { value, cursor, .. }) => {
                *cursor = if home { 0 } else { value.chars().count() };
            }
            Some(ControlState::Choice { options, selected }) => {
                *selected = if home {
                    order.first().copied().unwrap_or(0)
                } else {
                    order
                        .last()
                        .copied()
                        .unwrap_or(options.len().saturating_sub(1))
                };
            }
            Some(ControlState::Slider {
                value, min, max, ..
            }) => {
                *value = if home { *min } else { *max };
            }
            _ => {}
        }
    }

    fn space_key(&mut self) -> Option<KeyAction> {
        match self.focusables.get(self.focus).cloned() {
            Some(FocusTarget::Button(index)) => {
                if self
                    .dialog
                    .buttons
                    .get(index)
                    .is_some_and(|button| !button.menu.is_empty())
                {
                    Some(self.open_menu(index))
                } else {
                    Some(self.activate_button(index))
                }
            }
            Some(FocusTarget::Control(id)) => {
                if !self.control_enabled(&id) {
                    return None;
                }
                if matches!(self.states.get(&id), Some(ControlState::Text { .. })) {
                    self.edit_text(|text| text.insert(' '));
                    return None;
                }
                if let Some(ControlState::Bool(value)) = self.states.get_mut(&id) {
                    *value = !*value;
                } else if self.radio_activation.get(&id) == Some(&RadioActivation::Enter)
                    || matches!(self.states.get(&id), Some(ControlState::Choice { .. }))
                {
                    self.change_choice(&id, 1);
                }
                None
            }
            None => None,
        }
    }

    fn change_choice(&mut self, id: &str, delta: i32) {
        if !self.control_visible(id) || !self.control_enabled(id) {
            return;
        }
        let length = match self.states.get(id) {
            Some(ControlState::Choice { options, .. }) => options.len(),
            _ => return,
        };
        let order = self.choice_order(id, length);
        if order.is_empty() {
            return;
        }
        let deferred = self.radio_activation.get(id) == Some(&RadioActivation::Enter);
        if deferred {
            let selected = match self.states.get(id) {
                Some(ControlState::Choice { selected, .. }) => *selected,
                _ => return,
            };
            let cursor = self.radio_focus.entry(id.to_owned()).or_insert(selected);
            let position = order
                .iter()
                .position(|candidate| candidate == cursor)
                .unwrap_or(0);
            *cursor = order[cycle(position, delta, order.len())];
            return;
        }

        let selected = match self.states.get_mut(id) {
            Some(ControlState::Choice { selected, .. }) => {
                let position = order
                    .iter()
                    .position(|candidate| candidate == selected)
                    .unwrap_or(0);
                *selected = order[cycle(position, delta, order.len())];
                *selected
            }
            _ => return,
        };
        if let Some(cursor) = self.radio_focus.get_mut(id) {
            *cursor = selected;
        }
        if self.radio_activation.contains_key(id) {
            self.radio_active.insert(id.to_owned(), true);
        }
    }

    /// Option indexes in the order the user sees them. A searchable box can
    /// hide options, and cycling must follow the filtered list, not the
    /// original one.
    fn choice_order(&self, id: &str, length: usize) -> Vec<usize> {
        match self.visible_options.get(id) {
            Some(order) if !order.is_empty() => order.clone(),
            Some(_) => Vec::new(),
            None => (0..length).collect(),
        }
    }

    /// The option index the cursor currently points at, accounting for
    /// radio groups that only move on Enter.
    fn current_choice(&self, id: &str) -> usize {
        let selected = match self.states.get(id) {
            Some(ControlState::Choice { selected, .. }) => *selected,
            _ => 0,
        };
        if self.radio_activation.get(id) == Some(&RadioActivation::Enter) {
            self.radio_focus.get(id).copied().unwrap_or(selected)
        } else {
            selected
        }
    }

    fn begin_slider_edit(&mut self, id: &str) {
        if !self.control_visible(id) || !self.control_enabled(id) {
            return;
        }
        if !matches!(
            self.states.get(id),
            Some(ControlState::Slider { .. } | ControlState::Number { .. })
        ) {
            return;
        }
        // Start from an empty buffer so typing a fresh number replaces the
        // current value instead of appending to it.
        self.slider_edit = Some(SliderEdit {
            id: id.to_owned(),
            cursor: 0,
            buffer: String::new(),
        });
    }

    fn slider_edit_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Esc => {
                self.slider_edit = None;
            }
            KeyCode::Enter => {
                self.commit_slider_edit();
            }
            KeyCode::Left => {
                if let Some(edit) = &mut self.slider_edit {
                    edit.cursor = edit.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if let Some(edit) = &mut self.slider_edit {
                    edit.cursor = (edit.cursor + 1).min(edit.buffer.chars().count());
                }
            }
            KeyCode::Home => {
                if let Some(edit) = &mut self.slider_edit {
                    edit.cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(edit) = &mut self.slider_edit {
                    edit.cursor = edit.buffer.chars().count();
                }
            }
            KeyCode::Backspace => {
                if let Some(edit) = &mut self.slider_edit
                    && edit.cursor > 0
                {
                    let end = char_to_byte(&edit.buffer, edit.cursor);
                    let start = char_to_byte(&edit.buffer, edit.cursor - 1);
                    edit.buffer.replace_range(start..end, "");
                    edit.cursor -= 1;
                }
            }
            KeyCode::Delete => {
                if let Some(edit) = &mut self.slider_edit
                    && edit.cursor < edit.buffer.chars().count()
                {
                    let start = char_to_byte(&edit.buffer, edit.cursor);
                    let end = char_to_byte(&edit.buffer, edit.cursor + 1);
                    edit.buffer.replace_range(start..end, "");
                }
            }
            KeyCode::Char(character)
                if character.is_ascii_digit() || matches!(character, '-' | '+') =>
            {
                if let Some(edit) = &mut self.slider_edit {
                    let index = char_to_byte(&edit.buffer, edit.cursor);
                    edit.buffer.insert(index, character);
                    edit.cursor += 1;
                }
            }
            _ => {}
        }
        KeyAction::Continue
    }

    fn commit_slider_edit(&mut self) {
        let Some(edit) = self.slider_edit.take() else {
            return;
        };
        if let Ok(parsed) = edit.buffer.trim().parse::<i64>() {
            match self.states.get_mut(&edit.id) {
                Some(ControlState::Slider {
                    value, min, max, ..
                })
                | Some(ControlState::Number {
                    value, min, max, ..
                }) => {
                    *value = parsed.clamp(*min, *max);
                }
                _ => {}
            }
        }
    }

    fn edit_text(&mut self, edit: impl FnOnce(&mut TextEdit<'_>)) {
        let Some(id) = self.focused_control().map(str::to_owned) else {
            return;
        };
        if !self.control_enabled(&id) {
            return;
        }
        // Typing in a collapsed dropdown's combined search field opens its popup.
        if self.dropdown.is_none()
            && let Some(owner) = self.dropdown_owner(&id)
        {
            self.open_dropdown(&owner);
        }
        let Some(ControlState::Text {
            value,
            cursor,
            max_length,
            readonly,
            ..
        }) = self.states.get_mut(&id)
        else {
            return;
        };
        if *readonly {
            return;
        }
        let previous = value.clone();
        let changed = {
            let mut text = TextEdit {
                value,
                cursor,
                max_length: *max_length,
            };
            edit(&mut text);
            *text.value != previous
        };
        if changed {
            let target = self
                .filter_links
                .get(&id)
                .map(|(target, _)| target.clone())
                .or_else(|| id.strip_prefix("__ratl_search_").map(str::to_owned));
            if let Some(target) = target
                && matches!(self.states.get(&target), Some(ControlState::Choice { .. }))
            {
                self.pending_filter_reset.insert(target);
            }
        }
    }
}

fn cycle(current: usize, delta: i32, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    (current as i32 + delta).rem_euclid(length as i32) as usize
}

pub(crate) fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn valid_date(value: &str) -> bool {
    let mut parts = value.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i32>(),
        month.parse::<i32>(),
        day.parse::<i32>(),
    ) else {
        return false;
    };
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn valid_time(value: &str) -> bool {
    let parts: Vec<_> = value.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return false;
    }
    let parsed: Option<Vec<u32>> = parts.iter().map(|part| part.parse::<u32>().ok()).collect();
    let Some(parsed) = parsed else {
        return false;
    };
    parsed[0] <= 23 && parsed[1] <= 59 && parsed.get(2).is_none_or(|seconds| *seconds <= 59)
}

fn valid_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 6 || hex.len() == 3) && hex.chars().all(|character| character.is_ascii_hexdigit())
}

fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    for (program, args) in [
        ("wl-copy", &[][..]),
        ("xclip", &["-selection", "clipboard"][..]),
        ("xsel", &["--clipboard", "--input"][..]),
        ("pbcopy", &[][..]),
    ] {
        let Ok(mut child) = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
        return;
    }
}

struct TextEdit<'a> {
    value: &'a mut String,
    cursor: &'a mut usize,
    max_length: Option<usize>,
}

impl TextEdit<'_> {
    fn insert(&mut self, character: char) {
        if self
            .max_length
            .is_some_and(|max| self.value.chars().count() >= max)
        {
            return;
        }
        let index = char_to_byte(self.value, *self.cursor);
        self.value.insert(index, character);
        *self.cursor += 1;
    }

    fn backspace(&mut self) {
        if *self.cursor == 0 {
            return;
        }
        let end = char_to_byte(self.value, *self.cursor);
        let start = char_to_byte(self.value, *self.cursor - 1);
        self.value.replace_range(start..end, "");
        *self.cursor -= 1;
    }

    fn delete(&mut self) {
        if *self.cursor >= self.value.chars().count() {
            return;
        }
        let start = char_to_byte(self.value, *self.cursor);
        let end = char_to_byte(self.value, *self.cursor + 1);
        self.value.replace_range(start..end, "");
    }
}

fn char_to_byte(value: &str, char_index: usize) -> usize {
    value
        .char_indices()
        .nth(char_index)
        .map_or(value.len(), |(index, _)| index)
}

fn load_images(
    elements: &[Element],
    base_dir: Option<&Path>,
) -> HashMap<String, Result<LoadedImage, String>> {
    let mut images = HashMap::new();
    collect_images(elements, base_dir, &mut images);
    images
}

fn collect_images(
    elements: &[Element],
    base_dir: Option<&Path>,
    images: &mut HashMap<String, Result<LoadedImage, String>>,
) {
    for element in elements {
        if let Element::Image { path, .. } = element {
            images
                .entry(path.clone())
                .or_insert_with(|| load_image(path, base_dir));
        }
        if let Some(children) = element.children() {
            collect_images(children, base_dir, images);
        }
    }
}

fn load_image(raw: &str, base_dir: Option<&Path>) -> Result<LoadedImage, String> {
    let path = resolve_image_path(raw, base_dir);
    let image =
        image::open(&path).map_err(|error| format!("cannot load {}: {error}", path.display()))?;
    Ok(LoadedImage {
        image: image.to_rgba8(),
    })
}

fn resolve_image_path(raw: &str, base_dir: Option<&Path>) -> PathBuf {
    let path = expand_home(raw);
    if path.is_absolute() {
        path
    } else if let Some(base_dir) = base_dir {
        base_dir.join(path)
    } else {
        path
    }
}

fn expand_home(raw: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    if raw == "~" {
        return home().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("${HOME}/") {
        return home()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("$HOME/") {
        return home()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(raw));
    }
    PathBuf::from(raw)
}

fn collect_radios(
    elements: &[Element],
    focus: &mut HashMap<String, usize>,
    activation: &mut HashMap<String, RadioActivation>,
    option_navigations: &mut HashMap<String, OptionNavigation>,
    exit_on_enter: &mut HashSet<String>,
    active: &mut HashMap<String, bool>,
    use_defaults: bool,
) {
    for element in elements {
        if let Element::Radio {
            id,
            selected,
            default,
            activation: behavior,
            navigation: option_navigation,
            exit_on_enter: exit,
            start_unselected,
            ..
        } = element
        {
            focus.insert(
                id.clone(),
                if use_defaults {
                    default.unwrap_or(*selected)
                } else {
                    *selected
                },
            );
            activation.insert(id.clone(), *behavior);
            option_navigations.insert(id.clone(), *option_navigation);
            if *exit {
                exit_on_enter.insert(id.clone());
            }
            active.insert(id.clone(), !*start_unselected);
        }
        if let Element::Select {
            id,
            navigation: option_navigation,
            ..
        }
        | Element::Table {
            id,
            interactive: true,
            navigation: option_navigation,
            ..
        } = element
        {
            option_navigations.insert(id.clone(), *option_navigation);
        }
        if let Some(children) = element.children() {
            collect_radios(
                children,
                focus,
                activation,
                option_navigations,
                exit_on_enter,
                active,
                use_defaults,
            );
        }
    }
}

fn collect_search_scopes(
    elements: &[Element],
    current_scope: Option<&str>,
    scopes: &mut HashMap<String, String>,
    search_ids: &mut Vec<String>,
) {
    for element in elements {
        let scope = match element {
            Element::Box {
                id: Some(id),
                search,
                ..
            } if *search != crate::model::SearchMode::None => {
                let search_id = format!("__ratl_search_{id}");
                scopes.insert(search_id.clone(), search_id.clone());
                search_ids.push(search_id.clone());
                Some(search_id)
            }
            Element::Select { id, search, .. } if *search != crate::model::SearchMode::None => {
                let search_id = format!("__ratl_search_{id}");
                scopes.insert(search_id.clone(), search_id.clone());
                search_ids.push(search_id.clone());
                Some(search_id)
            }
            _ => current_scope.map(str::to_owned),
        };

        if let (Some(control_id), Some(scope)) = (element.control_id(), scope.as_ref()) {
            scopes.insert(control_id.to_owned(), scope.clone());
        }
        if let Some(children) = element.children() {
            collect_search_scopes(children, scope.as_deref(), scopes, search_ids);
        }
    }
}

fn collect_filter_links(
    elements: &[Element],
    links: &mut HashMap<String, (String, crate::model::SearchMode)>,
) {
    for element in elements {
        if let Element::Text {
            id,
            filter: Some(target),
            filter_mode,
            ..
        } = element
        {
            links.insert(id.clone(), (target.clone(), *filter_mode));
        }
        if let Some(children) = element.children() {
            collect_filter_links(children, links);
        }
    }
}

fn collect_control_ids(elements: &[Element], ids: &mut Vec<String>) {
    for element in elements {
        if let Some(id) = element.control_id() {
            ids.push(id.to_owned());
        }
        if let Some(children) = element.children() {
            collect_control_ids(children, ids);
        }
    }
}

fn find_scroll_box_for_focus(
    elements: &[Element],
    focus_id: &str,
    buttons: &[crate::model::ButtonSpec],
    parent: Option<&str>,
) -> Option<String> {
    for element in elements {
        let scroll_box = match element {
            Element::Box {
                id: Some(id),
                overflow: crate::model::Overflow::Scroll,
                ..
            }
            | Element::Layout {
                id: Some(id),
                overflow: crate::model::Overflow::Scroll,
                ..
            } => Some(id.as_str()),
            _ => parent,
        };
        if element.control_id() == Some(focus_id) {
            return scroll_box.map(str::to_owned);
        }
        // Searchable boxes and selects expose synthetic search controls that
        // are focusable but are not returned by `Element::control_id`.
        match element {
            Element::Box {
                id: Some(id),
                search,
                ..
            } if *search != crate::model::SearchMode::None
                && format!("__ratl_search_{id}") == focus_id =>
            {
                return scroll_box.map(str::to_owned);
            }
            Element::Select { id, search, .. }
                if *search != crate::model::SearchMode::None
                    && format!("__ratl_search_{id}") == focus_id =>
            {
                return scroll_box.map(str::to_owned);
            }
            _ => {}
        }
        if let Element::Layout { button_indices, .. } | Element::Footer { button_indices, .. } =
            element
            && button_indices.iter().any(|&index| {
                buttons
                    .get(index)
                    .is_some_and(|button| button.name() == focus_id)
            })
        {
            return scroll_box.map(str::to_owned);
        }
        if let Some(children) = element.children()
            && let Some(found) = find_scroll_box_for_focus(children, focus_id, buttons, scroll_box)
        {
            return Some(found);
        }
    }
    None
}

fn collect_state(
    elements: &[Element],
    states: &mut HashMap<String, ControlState>,
    focusables: &mut Vec<FocusTarget>,
    use_defaults: bool,
) {
    for element in elements {
        match element {
            Element::Box {
                id: Some(id),
                search,
                ..
            } if *search != crate::model::SearchMode::None => {
                let search_id = format!("__ratl_search_{id}");
                states.insert(
                    search_id.clone(),
                    ControlState::Text {
                        value: String::new(),
                        cursor: 0,
                        max_length: Some(128),
                        kind: TextKind::Text,
                        multiline: false,
                        readonly: false,
                    },
                );
                focusables.push(FocusTarget::Control(search_id));
            }
            Element::Select { id, search, .. } if *search != crate::model::SearchMode::None => {
                let search_id = format!("__ratl_search_{id}");
                states.insert(
                    search_id.clone(),
                    ControlState::Text {
                        value: String::new(),
                        cursor: 0,
                        max_length: Some(128),
                        kind: TextKind::Text,
                        multiline: false,
                        readonly: false,
                    },
                );
                focusables.push(FocusTarget::Control(search_id));
            }
            Element::Checkbox {
                id, checked, meta, ..
            } => {
                let checked = if use_defaults {
                    meta.default
                        .as_ref()
                        .and_then(Value::as_bool)
                        .unwrap_or(*checked)
                } else {
                    *checked
                };
                states.insert(id.clone(), ControlState::Bool(checked));
                focusables.push(FocusTarget::Control(id.clone()));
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
                let options = options
                    .clone()
                    .into_iter()
                    .map(crate::model::ChoiceOptionDef::into_option)
                    .collect();
                states.insert(
                    id.clone(),
                    ControlState::Choice {
                        options,
                        selected: if use_defaults {
                            default.unwrap_or(*selected)
                        } else {
                            *selected
                        },
                    },
                );
                focusables.push(FocusTarget::Control(id.clone()));
            }
            Element::Table {
                id,
                interactive: true,
                selected,
                default,
                ..
            } => {
                let options = element.table_options().unwrap_or_default();
                states.insert(
                    id.clone(),
                    ControlState::Choice {
                        options,
                        selected: if use_defaults {
                            default.unwrap_or(*selected)
                        } else {
                            *selected
                        },
                    },
                );
                focusables.push(FocusTarget::Control(id.clone()));
            }
            Element::Text {
                id,
                value,
                max_length,
                kind,
                meta,
                ..
            } => {
                let value = if use_defaults {
                    meta.default
                        .as_ref()
                        .and_then(Value::as_str)
                        .unwrap_or(value)
                } else {
                    value
                };
                states.insert(
                    id.clone(),
                    ControlState::Text {
                        value: value.to_owned(),
                        cursor: value.chars().count(),
                        max_length: *max_length,
                        kind: *kind,
                        multiline: *kind == crate::model::TextKind::Textarea,
                        readonly: meta.readonly || meta.disabled,
                    },
                );
                focusables.push(FocusTarget::Control(id.clone()));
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
                states.insert(
                    id.clone(),
                    ControlState::Slider {
                        value: if use_defaults {
                            default.or(*value).unwrap_or(*min)
                        } else {
                            value.unwrap_or(*min)
                        },
                        min: *min,
                        max: *max,
                        step: *step,
                    },
                );
                focusables.push(FocusTarget::Control(id.clone()));
            }
            Element::Number {
                id,
                value,
                default,
                min,
                max,
                step,
                ..
            } => {
                states.insert(
                    id.clone(),
                    ControlState::Number {
                        value: (if use_defaults {
                            default.unwrap_or(*value)
                        } else {
                            *value
                        })
                        .clamp(min.unwrap_or(i64::MIN), max.unwrap_or(i64::MAX)),
                        min: min.unwrap_or(i64::MIN),
                        max: max.unwrap_or(i64::MAX),
                        step: *step,
                    },
                );
                focusables.push(FocusTarget::Control(id.clone()));
            }
            _ => {}
        }

        if let Some(children) = element.children() {
            collect_state(children, states, focusables, use_defaults);
        }
    }
}

fn button_action_name(action: &ButtonAction) -> String {
    match action {
        ButtonAction::Submit => "submit".to_owned(),
        ButtonAction::Cancel => "cancel".to_owned(),
        ButtonAction::Reset => "reset".to_owned(),
        ButtonAction::ResetControl(id) => format!("reset:{id}"),
        ButtonAction::ResetBox(id) => format!("reset_box:{id}"),
        ButtonAction::Focus(id) => format!("focus:{id}"),
        ButtonAction::Scroll(id) => format!("scroll:{id}"),
        ButtonAction::Move(id) => format!("move:{id}"),
        ButtonAction::Navigate(id) => format!("navigate:{id}"),
        ButtonAction::FocusNext => "focus-next".to_owned(),
        ButtonAction::FocusPrevious => "focus-previous".to_owned(),
        ButtonAction::SubmitSection(id) => format!("submit:{id}"),
        ButtonAction::Toggle(id) => format!("toggle:{id}"),
        ButtonAction::ChoiceNext(id) => format!("choice-next:{id}"),
        ButtonAction::ChoicePrevious(id) => format!("choice-previous:{id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> App {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"name","value":"Ada","max_length":5},
                    {"type":"checkbox","id":"loud","label":"Loud"}
                ],
                "buttons": [
                    {"label":"OK","action":"submit"},
                    {"label":"Cancel","action":"cancel"}
                ]
            }"#,
        )
        .unwrap();
        App::new(dialog).unwrap()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn edits_text_and_enforces_max_length() {
        let mut app = test_app();
        app.handle_key(key(KeyCode::Char('!')));
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(
            app.state("name").map(|state| state.to_json()),
            Some(Value::String("Ada! ".to_owned()))
        );
    }

    #[test]
    fn tab_reaches_and_toggles_checkbox() {
        let mut app = test_app();
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focused_control(), Some("loud"));
        app.handle_key(key(KeyCode::Char(' ')));
        assert_eq!(
            app.state("loud").map(ControlState::to_json),
            Some(Value::Bool(true))
        );
    }

    #[test]
    fn enter_submits_focused_control() {
        let mut app = test_app();
        let outcome = match app.handle_key(key(KeyCode::Enter)) {
            KeyAction::Finish(outcome) => outcome,
            KeyAction::Continue => panic!("expected submit"),
        };
        assert_eq!(outcome.action, OutcomeAction::Submit);
        assert_eq!(
            outcome.values.get("name"),
            Some(&Value::String("Ada".to_owned()))
        );
        assert_eq!(outcome.values.get("loud"), Some(&Value::Bool(false)));
    }

    #[test]
    fn escape_cancels() {
        let mut app = test_app();
        let outcome = match app.handle_key(key(KeyCode::Esc)) {
            KeyAction::Finish(outcome) => outcome,
            KeyAction::Continue => panic!("expected cancel"),
        };
        assert_eq!(outcome.action, OutcomeAction::Cancel);
    }

    #[test]
    fn choice_arrows_move_focus_instead_of_cycling_options() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"radio","id":"mode","options":["a","b","c"],"selected":1,"activation":"change"},
                    {"type":"checkbox","id":"enabled","label":"Enabled"}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Right));
        assert_eq!(app.focused_control(), Some("enabled"));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("b".to_owned()))
        );
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.focused_control(), Some("mode"));
        app.handle_key(key(KeyCode::Char(' ')));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("c".to_owned()))
        );
    }

    #[test]
    fn enter_can_commit_radio_without_submitting_dialog() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "enter_submits": false,
                "children": [
                    {"type":"radio","id":"mode","options":["a","b","c"],"activation":"enter"}
                ],
                "buttons": [{"label":"Apply","action":"submit"}]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Down));
        assert!(matches!(
            app.handle_key(key(KeyCode::Enter)),
            KeyAction::Continue
        ));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("b".to_owned()))
        );
        app.handle_key(key(KeyCode::Tab));
        assert!(matches!(
            app.handle_key(key(KeyCode::Enter)),
            KeyAction::Continue
        ));
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 1),
            target: MouseTarget::Button(0),
        });
        assert!(matches!(
            app.handle_mouse(1, 0, MouseButton::Left),
            KeyAction::Finish(_)
        ));
    }

    #[test]
    fn radio_mouse_selection_commits_without_submitting_dialog() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "enter_submits": false,
                "children": [
                    {"type":"radio","id":"mode","options":["a","b","c"],"activation":"enter"}
                ],
                "buttons": [{"label":"Apply","action":"submit"}]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 1),
            target: MouseTarget::ChoiceOption {
                id: "mode".to_owned(),
                index: 2,
            },
        });
        assert!(matches!(
            app.handle_mouse(1, 0, MouseButton::Left),
            KeyAction::Continue
        ));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("c".to_owned()))
        );
    }

    #[test]
    fn search_shortcut_focuses_the_search_for_the_current_box() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "search_shortcut": "/",
                "initial_focus": "second-choice",
                "children": [
                    {"type":"box","id":"first","search":"fuzzy","children":[
                        {"type":"radio","id":"first-choice","options":["a","b"]}
                    ]},
                    {"type":"box","id":"second","search":"fuzzy","children":[
                        {"type":"radio","id":"second-choice","options":["a","b"]}
                    ]}
                ],
                "buttons": []
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Char('/')));
        assert_eq!(app.focused_control(), Some("__ratl_search_second"));
        app.handle_key(key(KeyCode::Char('/')));
        assert_eq!(
            app.state("__ratl_search_second").map(ControlState::to_json),
            Some(Value::String("/".to_owned()))
        );
    }

    #[test]
    fn option_navigation_moves_through_choices_then_hands_off_focus() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"radio","id":"mode","options":["a","b","c"],"selected":1,"activation":"change"},
                    {"type":"checkbox","id":"loud","label":"Loud"}
                ],
                "buttons": []
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.focused_control(), Some("mode"));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("c".to_owned()))
        );
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.focused_control(), Some("loud"));
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.focused_control(), Some("mode"));
        app.handle_key(key(KeyCode::Up));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("b".to_owned()))
        );
        app.handle_key(key(KeyCode::Up));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("a".to_owned()))
        );
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.focused_control(), Some("loud"));
    }

    #[test]
    fn option_navigation_can_wrap_without_leaving_control() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"select","id":"mode","options":["a","b","c"],"selected":2,"navigation":"options"}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.focused_control(), Some("mode"));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("a".to_owned()))
        );
    }

    #[test]
    fn option_navigation_can_skip_options_and_move_focus() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"radio","id":"mode","options":["a","b","c"],"navigation":"focus"},
                    {"type":"checkbox","id":"enabled","label":"Enabled"}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.focused_control(), Some("enabled"));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("a".to_owned()))
        );
    }

    #[test]
    fn option_navigation_preserves_deferred_radio_preview() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"radio","id":"mode","options":["a","b","c"]}
                ],
                "buttons": []
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Down));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("a".to_owned()))
        );
        assert_eq!(app.radio_focus.get("mode"), Some(&1));
        assert!(matches!(
            app.handle_key(key(KeyCode::Enter)),
            KeyAction::Continue
        ));
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("b".to_owned()))
        );
    }

    #[test]
    fn enter_twice_sets_a_slider_value_above_one_hundred() {
        let dialog: Dialog = serde_json::from_str(&format!(
            r#"{{
                "children": [
                    {{"type":"slider","id":"level","min":0,"max":{},"value":100}}
                ]
            }}"#,
            i64::MAX
        ))
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Enter));
        assert!(app.slider_edit.is_some());
        for character in "937".chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert!(app.slider_edit.is_none());
        assert_eq!(
            app.state("level").map(ControlState::to_json),
            Some(Value::from(937))
        );
    }

    #[test]
    fn double_click_opens_slider_numeric_entry() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"slider","id":"level","min":0,"max":2000,"value":100}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 20, 1),
            target: MouseTarget::Control("level".to_owned()),
        });
        app.handle_mouse(10, 0, MouseButton::Left);
        app.handle_mouse(10, 0, MouseButton::Left);
        assert!(app.slider_edit.is_some());
        for character in "937".chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.state("level").map(ControlState::to_json),
            Some(Value::from(937))
        );
    }

    #[test]
    fn slider_numeric_entry_clamps_to_its_range() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"slider","id":"level","min":0,"max":100,"value":50}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Enter));
        for character in "150".chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.state("level").map(ControlState::to_json),
            Some(Value::from(100))
        );
    }

    #[test]
    fn rapid_scroll_is_frame_limited_and_swipe_distance_is_capped() {
        let mut app = test_app();
        app.dialog.scroll_speed = 1.0;
        app.scroll_containers.insert(
            "panel".to_owned(),
            ScrollContainerInfo {
                parent: None,
                viewport: Rect::new(0, 0, 10, 20),
                content_height: 400,
            },
        );
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 20),
            target: MouseTarget::ScrollBox("panel".to_owned()),
        });
        // At 1x baseline speed each wheel frame moves at most 2 rows; the
        // whole swipe is capped at 1.5 * 20 = 30 rows.
        for expected in (2..=30).step_by(2) {
            assert!(app.handle_scroll(1, 0, 1));
            let offset = app.container_scroll.get("panel").copied().unwrap_or(0);
            assert_eq!(offset, expected);
        }
        assert!(!app.handle_scroll(1, 0, 1));
        assert_eq!(app.container_scroll.get("panel"), Some(&30));
        // Reversing starts a fresh gesture from the capped offset.
        assert!(app.handle_scroll(1, 0, -1));
        assert_eq!(app.container_scroll.get("panel"), Some(&28));
    }

    #[test]
    fn scroll_speed_scales_distance_and_each_frame_moves_at_most_two_rows() {
        let mut app = test_app();
        // test_app uses the default 0.7x scroll speed.
        assert!((app.dialog.scroll_speed - 0.7).abs() < f64::EPSILON);
        app.scroll_containers.insert(
            "panel".to_owned(),
            ScrollContainerInfo {
                parent: None,
                viewport: Rect::new(0, 0, 10, 20),
                content_height: 400,
            },
        );
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 20),
            target: MouseTarget::ScrollBox("panel".to_owned()),
        });
        assert!(app.handle_scroll(1, 0, 1));
        assert_eq!(app.container_scroll.get("panel"), Some(&1));
        assert!(app.handle_scroll(1, 0, 1));
        assert_eq!(app.container_scroll.get("panel"), Some(&3));
        assert!(app.handle_scroll(1, 0, 1));
        assert_eq!(app.container_scroll.get("panel"), Some(&5));
        for _ in 0..20 {
            app.handle_scroll(1, 0, 1);
        }
        // 1.5 * 20 * 0.7 = 21 rows for the whole swipe, still at most two rows
        // per rendered frame.
        assert_eq!(app.container_scroll.get("panel"), Some(&21));
        assert!(app.handle_scroll(1, 0, -1));
        assert_eq!(app.container_scroll.get("panel"), Some(&20));

        // Even a very high configured speed is capped to two rows per call.
        app.dialog.scroll_speed = 100.0;
        app.container_scroll.insert("panel".to_owned(), 0);
        app.last_scroll_direction = 0;
        app.last_scroll_at = None;
        app.scroll_gesture_started = None;
        assert!(app.handle_scroll(1, 0, 1));
        assert_eq!(app.container_scroll.get("panel"), Some(&2));
    }

    #[test]
    fn wheel_scroll_cycles_focused_select_options() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"select","id":"theme","options":["one","two","three"],"selected":0}
                ],
                "buttons": [{"label":"OK","action":"submit"}]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_scroll(0, 0, 1);
        assert_eq!(
            app.state("theme").map(ControlState::to_json),
            Some(Value::String("two".to_owned()))
        );
        app.handle_scroll(0, 0, 1);
        assert_eq!(
            app.state("theme").map(ControlState::to_json),
            Some(Value::String("three".to_owned()))
        );
        app.handle_scroll(0, 0, 1);
        assert_eq!(
            app.state("theme").map(ControlState::to_json),
            Some(Value::String("three".to_owned()))
        );
        app.handle_scroll(0, 0, -1);
        assert_eq!(
            app.state("theme").map(ControlState::to_json),
            Some(Value::String("two".to_owned()))
        );
    }

    #[test]
    fn wheel_scroll_over_filtered_radio_keeps_input_focused() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"query","filter":"pick"},
                    {"type":"radio","id":"pick","options":["one","two","three"],"selected":0,
                     "activation":"immediate"}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        assert_eq!(app.focused_control(), Some("query"));
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 1),
            target: MouseTarget::ChoiceOption {
                id: "pick".to_owned(),
                index: 0,
            },
        });
        app.handle_scroll(1, 0, 1);
        assert_eq!(app.focused_control(), Some("query"));
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("two".to_owned()))
        );
    }

    #[test]
    fn slider_click_fills_bar_up_to_the_clicked_cell() {
        let json = r#"{
            "children": [
                {"type":"slider","id":"level","min":0,"max":100,"step":1,"value":0}
            ]
        }"#;
        let click_value = |column: u16| {
            let dialog: Dialog = serde_json::from_str(json).unwrap();
            let mut app = App::new(dialog).unwrap();
            app.mouse_regions.push(MouseRegion {
                area: Rect::new(0, 0, 50, 1),
                target: MouseTarget::Control("level".to_owned()),
            });
            app.handle_mouse(column, 0, MouseButton::Left);
            app.state("level").map(ControlState::to_json).unwrap()
        };
        // With a 50-wide line and a one-digit value the bar spans columns
        // 1..=45; the old full-line mapping landed 1-3 cells short.
        assert_eq!(click_value(1), Value::from(2));
        assert_eq!(click_value(23), Value::from(48));
        assert_eq!(click_value(46), Value::from(100));
    }

    #[test]
    fn wheel_scroll_over_option_focuses_and_selects_that_control() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"checkbox","id":"enabled","label":"Enabled"},
                    {"type":"select","id":"theme","options":["one","two","three"],"selected":0}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focused_control(), Some("theme"));
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focused_control(), None);
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 1),
            target: MouseTarget::ChoiceOption {
                id: "theme".to_owned(),
                index: 0,
            },
        });
        app.handle_scroll(1, 0, 1);
        assert_eq!(app.focused_control(), Some("theme"));
        assert_eq!(
            app.state("theme").map(ControlState::to_json),
            Some(Value::String("two".to_owned()))
        );
    }

    #[test]
    fn reset_action_restores_all_controls() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"name","value":"Ada"},
                    {"type":"checkbox","id":"loud","label":"Loud"},
                    {"type":"select","id":"mode","options":["a","b"],"selected":0}
                ],
                "buttons": [{"label":"Reset","action":"reset"}]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.states.insert(
            "name".into(),
            ControlState::Text {
                value: "Grace".into(),
                cursor: 5,
                max_length: None,
                kind: TextKind::Text,
                multiline: false,
                readonly: false,
            },
        );
        app.states.insert("loud".into(), ControlState::Bool(true));
        app.states.insert(
            "mode".into(),
            ControlState::Choice {
                options: vec![
                    ChoiceOption {
                        label: "a".into(),
                        value: "a".into(),
                    },
                    ChoiceOption {
                        label: "b".into(),
                        value: "b".into(),
                    },
                ],
                selected: 1,
            },
        );
        assert!(matches!(app.activate_button(0), KeyAction::Continue));
        assert_eq!(
            app.state("name").map(ControlState::to_json),
            Some(Value::String("Ada".into()))
        );
        assert_eq!(
            app.state("loud").map(ControlState::to_json),
            Some(Value::Bool(false))
        );
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("a".into()))
        );
    }

    #[test]
    fn reset_one_control_leaves_others_untouched() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"name","value":"Ada"},
                    {"type":"text","id":"note","value":"note"},
                    {"type":"radio","id":"mode","options":["a","b"],"selected":0}
                ],
                "buttons": [
                    {"label":"Reset name","action":"reset:name"},
                    {"label":"Reset mode","action":{"reset":"mode"}}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.states.insert(
            "name".into(),
            ControlState::Text {
                value: "Grace".into(),
                cursor: 5,
                max_length: None,
                kind: TextKind::Text,
                multiline: false,
                readonly: false,
            },
        );
        app.states.insert(
            "note".into(),
            ControlState::Text {
                value: "changed".into(),
                cursor: 7,
                max_length: None,
                kind: TextKind::Text,
                multiline: false,
                readonly: false,
            },
        );
        app.states.insert(
            "mode".into(),
            ControlState::Choice {
                options: vec![
                    ChoiceOption {
                        label: "a".into(),
                        value: "a".into(),
                    },
                    ChoiceOption {
                        label: "b".into(),
                        value: "b".into(),
                    },
                ],
                selected: 1,
            },
        );
        app.activate_button(0);
        assert_eq!(
            app.state("name").map(ControlState::to_json),
            Some(Value::String("Ada".into()))
        );
        assert_eq!(
            app.state("note").map(ControlState::to_json),
            Some(Value::String("changed".into()))
        );
        app.activate_button(1);
        assert_eq!(
            app.state("mode").map(ControlState::to_json),
            Some(Value::String("a".into()))
        );
    }

    #[test]
    fn reset_box_restores_only_controls_in_that_box() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"box","id":"left","children":[
                        {"type":"text","id":"a","value":"default"},
                        {"type":"text","id":"b","value":"default"}
                    ]},
                    {"type":"text","id":"outside","value":"default"}
                ],
                "buttons": [{"label":"Reset left","action":"reset_box:left"}]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        for id in ["a", "b", "outside"] {
            app.states.insert(
                id.into(),
                ControlState::Text {
                    value: "edited".into(),
                    cursor: 6,
                    max_length: None,
                    kind: TextKind::Text,
                    multiline: false,
                    readonly: false,
                },
            );
        }
        app.activate_button(0);
        assert_eq!(
            app.state("a").map(ControlState::to_json),
            Some(Value::String("default".into()))
        );
        assert_eq!(
            app.state("b").map(ControlState::to_json),
            Some(Value::String("default".into()))
        );
        assert_eq!(
            app.state("outside").map(ControlState::to_json),
            Some(Value::String("edited".into()))
        );
    }

    #[test]
    fn button_menu_left_action_and_right_dropdown() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [{"type":"label","text":"hi"}],
                "buttons": [{
                    "id":"part",
                    "label":"Partition",
                    "action":"submit",
                    "menu": [
                        {"label":"New","value":"new"},
                        {"label":"Delete","value":"delete"}
                    ]
                }]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 1),
            target: MouseTarget::Button(0),
        });
        // Left click runs the normal action.
        let KeyAction::Finish(outcome) = app.handle_mouse(1, 0, MouseButton::Left) else {
            panic!("expected submit");
        };
        assert_eq!(outcome.button.as_deref(), Some("part"));
        // Right click opens the dropdown.
        app.handle_mouse(1, 0, MouseButton::Right);
        assert!(app.menu.is_some());
        app.menu.as_mut().unwrap().selected = 1;
        let KeyAction::Finish(outcome) = app.handle_key(key(KeyCode::Enter)) else {
            panic!("expected menu submit");
        };
        assert_eq!(outcome.button.as_deref(), Some("__menu:part:delete"));
    }

    #[test]
    fn button_menu_both_sides_and_keyboard() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [{"type":"label","text":"hi"}],
                "buttons": [{
                    "label":"Menu",
                    "dropdown_on":"both",
                    "menu": [{"label":"Format"}]
                }]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 10, 1),
            target: MouseTarget::Button(0),
        });
        app.handle_mouse(1, 0, MouseButton::Left);
        assert!(app.menu.is_some());
        let KeyAction::Finish(outcome) = app.handle_key(key(KeyCode::Enter)) else {
            panic!("expected menu submit");
        };
        assert_eq!(outcome.button.as_deref(), Some("__menu:Menu:Format"));
    }

    #[test]
    fn graph_item_click_reports_value() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [{"type":"label","text":"hi"}]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(0, 0, 5, 2),
            target: MouseTarget::GraphItem {
                id: "map".into(),
                value: "2".into(),
            },
        });
        let KeyAction::Finish(outcome) = app.handle_mouse(1, 0, MouseButton::Left) else {
            panic!("expected graph click");
        };
        assert_eq!(outcome.button.as_deref(), Some("__graph:map:2"));
    }

    #[test]
    fn dropdown_select_starts_collapsed_and_esc_closes_popup() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "initial_focus": "zone",
                "children": [
                    {"type":"select","id":"zone","search":"contains","dropdown":true,"max_items":3,
                     "options":["UTC","Europe/London","Europe/Berlin","America/New_York"]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        assert_eq!(app.dropdown, None);
        assert_eq!(app.focused_control(), Some("__ratl_search_zone"));
        // Typing into the combined field opens the popup and filters it.
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.dropdown.as_deref(), Some("zone"));
        assert_eq!(
            app.state("__ratl_search_zone").map(ControlState::to_json),
            Some(Value::String("e".to_owned()))
        );
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.dropdown, None);
        assert_eq!(app.focused_control(), Some("__ratl_search_zone"));
        assert_eq!(
            app.state("__ratl_search_zone").map(ControlState::to_json),
            Some(Value::String(String::new()))
        );
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.dropdown, None);
    }

    #[test]
    fn hotkeys_quit_reset_and_focus() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "hotkeys": [
                    {"key":"q","action":"quit"},
                    {"key":"enter","action":"return"},
                    {"key":"ctrl+r","action":"reset"},
                    {"key":"f2","action":"focus","id":"second"}
                ],
                "children": [
                    {"type":"text","id":"first","value":"one"},
                    {"type":"text","id":"second","value":"two"}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(
            app.state("first").map(ControlState::to_json),
            Some(Value::String("onea".into()))
        );
        app.handle_key(key_with(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert_eq!(
            app.state("first").map(ControlState::to_json),
            Some(Value::String("one".into()))
        );
        app.handle_key(key(KeyCode::F(2)));
        assert_eq!(app.focused_control(), Some("second"));
        // Plain character hotkeys do not hijack typing in text controls.
        app.handle_key(key(KeyCode::Char('q')));
        assert_eq!(
            app.state("second").map(ControlState::to_json),
            Some(Value::String("twoq".into()))
        );
        let KeyAction::Finish(outcome) = app.handle_key(key(KeyCode::Enter)) else {
            panic!("expected submit");
        };
        assert_eq!(outcome.action, OutcomeAction::Submit);
        // Explicit modifier binding quits the dialog.
        let mut app = App::new(
            serde_json::from_str(
                r#"{
                "hotkeys": [{"key":"ctrl+q","action":"quit"}],
                "children": [{"type":"text","id":"first","value":"one"}]
            }"#,
            )
            .unwrap(),
        )
        .unwrap();
        let KeyAction::Finish(outcome) =
            app.handle_key(key_with(KeyCode::Char('q'), KeyModifiers::CONTROL))
        else {
            panic!("expected quit");
        };
        assert_eq!(outcome.action, OutcomeAction::Cancel);
    }

    #[test]
    fn while_typing_hotkey_submits_and_reports_hotkey() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "hotkeys": [
                    {"key":"r","action":"return","while_typing":true}
                ],
                "children": [
                    {"type":"text","id":"query","value":""}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let KeyAction::Finish(outcome) = app.handle_key(key(KeyCode::Char('r'))) else {
            panic!("expected submit");
        };
        assert_eq!(outcome.action, OutcomeAction::Submit);
        assert_eq!(outcome.hotkey.as_deref(), Some("r"));
        assert_eq!(outcome.to_json()["hotkey"], "r");
        assert_eq!(
            app.state("query").map(ControlState::to_json),
            Some(Value::String(String::new()))
        );
    }

    #[test]
    fn choice_hotkeys_navigate_filtered_radio_without_moving_focus() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "hotkeys": [
                    {"key":"j","action":"choice-next","id":"pick","while_typing":true},
                    {"key":"k","action":"choice-previous","id":"pick","while_typing":true},
                    {"key":"tab","action":"focus","id":"query"}
                ],
                "children": [
                    {"type":"text","id":"query","filter":"pick"},
                    {"type":"radio","id":"pick","selected":0,"activation":"immediate",
                     "start_unselected":false,
                     "options":["one","two","three"]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        assert_eq!(app.focused_control(), Some("query"));
        assert!(app.filter_input_focused("pick"));
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(app.focused_control(), Some("query"));
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("two".into()))
        );
        app.handle_key(key(KeyCode::Char('k')));
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(app.focused_control(), Some("query"));
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("three".into()))
        );
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focused_control(), Some("query"));
    }

    fn key_with(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn filtering_resets_choice_selection_even_when_order_is_unchanged() {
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
        // 'a' matches all three options, so the visible order does not change;
        // editing the query must still jump back to the first match.
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        let mut visible = HashMap::new();
        visible.insert("pick".to_owned(), vec![0, 1, 2]);
        app.sync_filtered_selections(&visible);
        app.visible_options = visible.clone();
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("alpha".into()))
        );
        // Moving afterwards is preserved across redraws without a query edit.
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.sync_filtered_selections(&visible);
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("beta".into()))
        );
        // Clearing the query also resets to the first row (the visible map is
        // empty when no filter is active).
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.sync_filtered_selections(&HashMap::new());
        app.visible_options.clear();
        assert_eq!(
            app.state("pick").map(ControlState::to_json),
            Some(Value::String("alpha".into()))
        );
    }

    #[test]
    fn filter_link_arrows_navigate_filtered_choice() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"query","filter":"pick"},
                    {"type":"radio","id":"pick","options":["alpha","beta","bravo","gamma"]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        assert_eq!(app.focused_control(), Some("query"));
        app.visible_options.insert("pick".into(), vec![1, 2, 3]);
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.radio_focus.get("pick"), Some(&1));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.radio_focus.get("pick"), Some(&2));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.radio_focus.get("pick"), Some(&3));
        assert_eq!(app.focused_control(), Some("query"));
    }

    #[test]
    fn submit_uses_first_visible_option_when_selection_is_filtered_out() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [
                    {"type":"text","id":"query","filter":"pick"},
                    {"type":"radio","id":"pick","options":["alpha","beta","bravo"]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.visible_options.insert("pick".into(), vec![1, 2]);
        let KeyAction::Finish(outcome) = app.handle_key(key(KeyCode::Enter)) else {
            panic!("expected submit");
        };
        assert_eq!(
            outcome.values.get("pick"),
            Some(&Value::String("beta".into()))
        );
        app.visible_options.insert("pick".into(), Vec::new());
        let KeyAction::Finish(outcome) = app.handle_key(key(KeyCode::Enter)) else {
            panic!("expected submit");
        };
        assert_eq!(
            outcome.values.get("pick"),
            Some(&Value::String(String::new()))
        );
    }

    #[test]
    fn button_outcome_reports_button_id_action_and_menu_item() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [{"type":"label","text":"test"}],
                "buttons": [
                    {"id":"quit","label":"Quit","action":"cancel"},
                    {"id":"ok","label":"Open","action":"submit"},
                    {"id":"actions","label":"Actions","action":"submit","dropdown_on":"both",
                     "menu":[{"label":"New","value":"new","action":"submit"}]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        let KeyAction::Finish(cancel) = app.activate_button(0) else {
            panic!("expected cancel");
        };
        let cancel_json = cancel.to_json();
        assert_eq!(cancel_json["action"], "cancel");
        assert_eq!(cancel_json["button"], "quit");
        assert_eq!(cancel_json["button_id"], "quit");
        assert_eq!(cancel_json["button_action"], "cancel");
        assert!(cancel_json.get("menu_item").is_none());

        let KeyAction::Finish(submit) = app.activate_button(1) else {
            panic!("expected submit");
        };
        let submit_json = submit.to_json();
        assert_eq!(submit_json["action"], "submit");
        assert_eq!(submit_json["button"], "ok");
        assert_eq!(submit_json["button_id"], "ok");
        assert_eq!(submit_json["button_action"], "submit");

        assert!(matches!(app.open_menu(2), KeyAction::Continue));
        let KeyAction::Finish(item) = app.activate_menu_item() else {
            panic!("expected menu finish");
        };
        let item_json = item.to_json();
        assert_eq!(item_json["action"], "submit");
        assert_eq!(item_json["button"], "__menu:actions:new");
        assert_eq!(item_json["button_id"], "actions");
        assert_eq!(item_json["button_action"], "submit");
        assert_eq!(item_json["menu_item"], "new");

        let KeyAction::Finish(esc) = app.handle_key(key(KeyCode::Esc)) else {
            panic!("expected esc cancel");
        };
        let esc_json = esc.to_json();
        assert_eq!(esc_json["action"], "cancel");
        assert!(esc_json.get("button_id").is_none());
        assert!(esc_json.get("button_action").is_none());
    }

    #[test]
    fn clicking_open_dropdown_button_toggles_menu_closed() {
        let dialog: Dialog = serde_json::from_str(
            r#"{
                "children": [{"type":"label","text":"test"}],
                "buttons": [
                    {"id":"actions","label":"Actions","action":"submit","dropdown_on":"both",
                     "menu":[{"label":"Info","value":"info"},{"label":"New","value":"new"}]}
                ]
            }"#,
        )
        .unwrap();
        let mut app = App::new(dialog).unwrap();
        app.mouse_regions.push(MouseRegion {
            area: Rect::new(10, 10, 10, 1),
            target: MouseTarget::Button(0),
        });
        assert!(app.menu.is_none());
        assert!(matches!(
            app.handle_mouse(12, 10, MouseButton::Left),
            KeyAction::Continue
        ));
        assert_eq!(app.menu.as_ref().map(|open| open.button), Some(0));
        if let Some(open) = &mut app.menu {
            open.area = Rect::new(10, 11, 10, 2);
        }
        assert!(matches!(
            app.handle_mouse(12, 10, MouseButton::Left),
            KeyAction::Continue
        ));
        assert!(app.menu.is_none());
        assert!(matches!(
            app.handle_mouse(12, 10, MouseButton::Left),
            KeyAction::Continue
        ));
        assert_eq!(app.menu.as_ref().map(|open| open.button), Some(0));
    }
}
