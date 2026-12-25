//! Runtime state, keyboard handling, and result serialization.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::RgbaImage;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton};
use ratatui::layout::Rect;
use serde_json::{Map, Value};

use crate::model::{
    ButtonAction, ChoiceOption, Dialog, Element, MenuItemAction, OptionNavigation, RadioActivation,
};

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
    ChoiceOption { id: String, index: usize },
    Button(usize),
    MenuItem { button: usize, index: usize },
    GraphItem { id: String, value: String },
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
}

impl App {
    pub fn new(dialog: Dialog) -> Result<Self, String> {
        dialog.validate()?;

        let mut states = HashMap::new();
        let mut focusables = Vec::new();
        collect_state(&dialog.children, &mut states, &mut focusables);
        let mut search_scopes = HashMap::new();
        let mut search_ids = Vec::new();
        collect_search_scopes(&dialog.children, None, &mut search_scopes, &mut search_ids);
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

        Ok(Self {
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
        })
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

    pub fn handle_key(&mut self, key: KeyEvent) -> KeyAction {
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
                self.scroll_page(-1);
                return KeyAction::Continue;
            }
            KeyCode::PageDown => {
                self.scroll_page(1);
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
        let action = match item.action {
            MenuItemAction::Submit => OutcomeAction::Submit,
            MenuItemAction::Cancel => OutcomeAction::Cancel,
        };
        let name = format!("__menu:{}:{}", button.name(), item.value());
        KeyAction::Finish(self.finish(action, Some(name)))
    }

    /// Handle a mouse click, with the mouse button deciding between a button's
    /// normal click action and its dropdown menu (when configured).
    pub fn handle_mouse(&mut self, column: u16, row: u16, mouse_button: MouseButton) -> KeyAction {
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
            return KeyAction::Continue;
        };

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
                    self.focus = position;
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
                KeyAction::Finish(
                    self.finish(OutcomeAction::Submit, Some(format!("__graph:{id}:{value}"))),
                )
            }
            MouseTarget::Button(index) => {
                if let Some(position) = self
                    .focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Button(index))
                {
                    self.focus = position;
                }
                let Some(button) = self.dialog.buttons.get(index) else {
                    return KeyAction::Continue;
                };
                if mouse_button == MouseButton::Right && button.menu.is_empty() {
                    return KeyAction::Continue;
                }
                if !button.menu.is_empty() && button.dropdown_on.opens_on(mouse_button) {
                    return self.open_menu(index);
                }
                self.activate_button(index)
            }
            MouseTarget::ChoiceOption { id, index } => {
                if let Some(position) = self
                    .focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Control(id.clone()))
                {
                    self.focus = position;
                }
                let valid_choice = matches!(
                    self.states.get(&id),
                    Some(ControlState::Choice { options, .. }) if index < options.len()
                );
                if !valid_choice {
                    return KeyAction::Continue;
                }
                if let Some(ControlState::Choice { selected, .. }) = self.states.get_mut(&id) {
                    *selected = index;
                }
                if let Some(cursor) = self.radio_focus.get_mut(&id) {
                    *cursor = index;
                }
                self.radio_active.insert(id.clone(), true);
                if self.radio_exit_on_enter.contains(&id)
                    || self.radio_activation.get(&id) == Some(&RadioActivation::Immediate)
                {
                    KeyAction::Finish(
                        self.finish(OutcomeAction::Submit, Some(format!("__radio:{id}"))),
                    )
                } else {
                    KeyAction::Continue
                }
            }
            MouseTarget::Control(id) => {
                if let Some(position) = self
                    .focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Control(id.clone()))
                {
                    self.focus = position;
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

    pub fn handle_scroll(&mut self, column: u16, row: u16, direction: i32) {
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
            if from_pointer {
                if let Some(position) = self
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
                    self.move_choice_cursor(&id, *index);
                    return;
                }
            }
        }
        self.scroll_by(direction.saturating_mul(3));
    }

    fn scroll_page(&mut self, direction: i32) {
        self.scroll_by(direction.saturating_mul(i32::from(self.scroll_step)));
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
                    return KeyAction::Finish(
                        self.finish(OutcomeAction::Submit, Some(format!("__radio:{id}"))),
                    );
                }
                if !self.dialog.enter_submits {
                    return KeyAction::Continue;
                }
                if candidate != selected {
                    return KeyAction::Continue;
                }
                KeyAction::Finish(self.finish(OutcomeAction::Submit, None))
            }
            Some(FocusTarget::Control(_)) if !self.dialog.enter_submits => KeyAction::Continue,
            Some(FocusTarget::Control(_)) | None => {
                KeyAction::Finish(self.finish(OutcomeAction::Submit, None))
            }
        }
    }

    fn activate_button(&mut self, index: usize) -> KeyAction {
        let Some(button) = self.dialog.buttons.get(index) else {
            return KeyAction::Continue;
        };
        let name = button.name().to_owned();
        match button.action.clone() {
            ButtonAction::Submit => {
                KeyAction::Finish(self.finish(OutcomeAction::Submit, Some(name)))
            }
            ButtonAction::Cancel => {
                KeyAction::Finish(self.finish(OutcomeAction::Cancel, Some(name)))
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
                if let Some(position) = self
                    .focusables
                    .iter()
                    .position(|target| *target == FocusTarget::Control(id.clone()))
                {
                    self.focus = position;
                    self.manual_scroll = false;
                }
                KeyAction::Continue
            }
            ButtonAction::FocusNext => {
                if !self.focusables.is_empty() {
                    self.focus = (self.focus + 1) % self.focusables.len();
                }
                KeyAction::Continue
            }
            ButtonAction::FocusPrevious => {
                if !self.focusables.is_empty() {
                    self.focus = (self.focus + self.focusables.len() - 1) % self.focusables.len();
                }
                KeyAction::Continue
            }
            ButtonAction::Toggle(id) => {
                if let Some(ControlState::Bool(value)) = self.states.get_mut(&id) {
                    *value = !*value;
                }
                KeyAction::Continue
            }
            ButtonAction::SubmitSection(id) => {
                let mut outcome = self.finish(OutcomeAction::Submit, Some(format!("section:{id}")));
                let mut section_ids = Vec::new();
                if let Some(Element::Box { children, .. }) =
                    Self::find_box_element(&self.dialog.children, &id)
                {
                    collect_control_ids(children, &mut section_ids);
                }
                outcome.values.retain(|key, _| section_ids.contains(key));
                KeyAction::Finish(outcome)
            }
        }
    }

    fn finish(&mut self, action: OutcomeAction, button: Option<String>) -> Outcome {
        let mut values = Map::new();
        for target in &self.focusables {
            if let FocusTarget::Control(id) = target
                && let Some(state) = self.states.get(id)
            {
                values.insert(id.clone(), state.to_json());
            }
        }
        Outcome {
            action,
            button,
            values,
        }
    }

    fn reset_all(&mut self) {
        let mut states = HashMap::new();
        let mut controls = Vec::new();
        collect_state(&self.dialog.children, &mut states, &mut controls);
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
        );
        self.states = states;
        self.focus = 0;
        self.scroll = 0;
        self.manual_scroll = false;
        self.slider_edit = None;
        self.visible_options.clear();
        self.last_slider_click = None;
        self.menu = None;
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
        let Some(element) = Self::find_control_element(&self.dialog.children, id) else {
            return;
        };
        let mut states = HashMap::new();
        let mut focusables = Vec::new();
        collect_state(std::slice::from_ref(element), &mut states, &mut focusables);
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
            self.radio_focus.insert(id.clone(), *selected);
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
            if let Element::Box {
                id: Some(box_id), ..
            } = element
                && box_id == id
            {
                return Some(element);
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
            _ => return,
        };
        if has_search {
            self.reset_element(&format!("__ratl_search_{id}"));
        }
        for control_id in ids.drain(..) {
            self.reset_element(&control_id);
        }
    }

    fn move_focus(&mut self, delta: i32) {
        if self.focusables.is_empty() {
            return;
        }
        let length = self.focusables.len() as i32;
        let next = (self.focus as i32 + delta).rem_euclid(length);
        self.focus = next as usize;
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
        self.focus = position;
        if let Some(ControlState::Text { value, cursor, .. }) = self.states.get_mut(&id) {
            *cursor = value.chars().count();
        }
        self.manual_scroll = false;
        true
    }

    fn vertical_key(&mut self, delta: i32) {
        let Some(FocusTarget::Control(id)) = self.focusables.get(self.focus).cloned() else {
            self.move_focus(delta);
            return;
        };
        let navigation = self.option_navigation.get(&id).copied().unwrap_or_default();
        if navigation == OptionNavigation::Focus {
            self.move_focus(delta);
            return;
        }

        let Some(ControlState::Choice { options, .. }) = self.states.get(&id) else {
            self.move_focus(delta);
            return;
        };
        let order = self.choice_order(&id, options.len());
        if order.is_empty() {
            self.move_focus(delta);
            return;
        }
        let current = self.current_choice(&id);
        let position = order.iter().position(|candidate| *candidate == current);
        let target = match (navigation, position, delta.cmp(&0)) {
            (OptionNavigation::Options, position, direction) => {
                let position = position.unwrap_or_else(|| {
                    if direction.is_gt() {
                        order.len() - 1
                    } else {
                        0
                    }
                });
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
            self.move_choice_cursor(&id, target);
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
                if matches!(self.states.get(&id), Some(ControlState::Text { .. })) {
                    self.edit_text(|text| text.insert(' '));
                    return None;
                }
                if let Some(ControlState::Bool(value)) = self.states.get_mut(&id) {
                    *value = !*value;
                } else if self.radio_activation.get(&id) == Some(&RadioActivation::Enter) {
                    self.change_choice(&id, 1);
                } else if matches!(self.states.get(&id), Some(ControlState::Choice { .. })) {
                    self.change_choice(&id, 1);
                }
                None
            }
            None => None,
        }
    }

    fn change_choice(&mut self, id: &str, delta: i32) {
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
        let mut text = TextEdit {
            value,
            cursor,
            max_length: *max_length,
        };
        edit(&mut text);
    }
}

fn cycle(current: usize, delta: i32, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    (current as i32 + delta).rem_euclid(length as i32) as usize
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
) {
    for element in elements {
        if let Element::Radio {
            id,
            selected,
            activation: behavior,
            navigation: option_navigation,
            exit_on_enter: exit,
            start_unselected,
            ..
        } = element
        {
            focus.insert(id.clone(), *selected);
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

fn collect_state(
    elements: &[Element],
    states: &mut HashMap<String, ControlState>,
    focusables: &mut Vec<FocusTarget>,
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
                        multiline: false,
                        readonly: false,
                    },
                );
                focusables.push(FocusTarget::Control(search_id));
            }
            Element::Checkbox {
                id, checked, meta, ..
            } => {
                let checked = meta
                    .default
                    .as_ref()
                    .and_then(Value::as_bool)
                    .unwrap_or(*checked);
                states.insert(id.clone(), ControlState::Bool(checked));
                focusables.push(FocusTarget::Control(id.clone()));
            }
            Element::Radio {
                id,
                options,
                selected,
                ..
            }
            | Element::Select {
                id,
                options,
                selected,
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
                        selected: *selected,
                    },
                );
                focusables.push(FocusTarget::Control(id.clone()));
            }
            Element::Table { id, selected, .. } => {
                let options = element.table_options().unwrap_or_default();
                states.insert(
                    id.clone(),
                    ControlState::Choice {
                        options,
                        selected: *selected,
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
                let value = meta
                    .default
                    .as_ref()
                    .and_then(Value::as_str)
                    .unwrap_or(value);
                states.insert(
                    id.clone(),
                    ControlState::Text {
                        value: value.to_owned(),
                        cursor: value.chars().count(),
                        max_length: *max_length,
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
                ..
            } => {
                states.insert(
                    id.clone(),
                    ControlState::Slider {
                        value: value.unwrap_or(*min),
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
                        value: default
                            .unwrap_or(*value)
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
            collect_state(children, states, focusables);
        }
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
            },
        );
        app.states.insert(
            "note".into(),
            ControlState::Text {
                value: "changed".into(),
                cursor: 7,
                max_length: None,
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
}
