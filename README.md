# ratl

`ratl` is a small terminal dialog tool, somewhat like `zenity`, `yad` or `gtkdialog`, except dialogs are written in YAML and rendered using [ratatui](https://ratatui.rs/).

it's mainly meant for shell scripts, installer frontends and little settings tools that need more than a plain prompt, without having to pull in a graphical toolkit. all you have to do is to describe the layout in YAML, pass it to `ratl`, and then `ratl` just passes the values and states of each element.

## build

```sh
cargo build --release
install -Dm755 target/release/ratl ~/.local/bin/ratl
```

## run

running `ratl` without arguments looks for `./ratl.yaml`:

```sh
ratl
```

you can also pass a file, inline YAML, or pipe a document into it:

```sh
ratl examples/form.yaml
ratl --yaml $'title: Hi\nchildren:\n  - type: label\n    text: Hello'
cat dialog.yaml | ratl
```

`ratl.yaml` in the repository is the full demo, while `examples/form.yaml` is a smaller example that's easier to copy and modify.

one thing worth noting is that `stdin` doesn't need to be a terminal. the dialog YAML can come from a pipe, while key events and raw mode use the controlling terminal (`/dev/tty`), which crossterm opens itself. this also means you can capture the result from a shell script:

```sh
result=$(ratl examples/form.yaml)
```

the dialog still gets drawn on the terminal, and the JSON result goes to stdout. if there's no controlling terminal, `ratl` exits with status `2`; use `--validate` if you only need to check a document.

## validation

you can check a dialog without actually opening it:

```sh
ratl --validate ratl.yaml
# {"buttons":3,"controls":9,"schema":"./schema.yaml","title":"ratl demo","valid":true}
```

the YAML field reference can also be printed directly:

```sh
ratl --schema > schema.yaml
```

## keyboard

| key | action |
| --- | --- |
| `Tab` / `Shift+Tab` | move focus |
| `Up` / `Down` | move through radio/select options, then to an adjacent control; other controls move focus |
| `Left` / `Right` | adjust a slider, move a text cursor, or move focus |
| `Space` | toggle a checkbox, preview/cycle a choice, or press a button |
| `Home` / `End` | jump to the start/end of a field, choice list, or range |
| `Enter` | activate the focused control/button, or submit the dialog |
| configured search shortcut | focus the active searchable box |
| `Esc` / `Ctrl+C` | cancel |

pressing `Enter` on a slider (or double-clicking it) opens an inline numeric editor. type a value and press `Enter` to apply it, or `Esc` to close it without changing anything. values are clamped to the slider's `min` and `max`, including ranges above 100.

set `"enter_submits": false` if you don't want Enter to submit the dialog or activate a focused button. radio options can still be committed with Enter, and buttons can still be clicked with the mouse.

you can also set `"search_shortcut": "/"` to make `/` focus the search field in the currently focused box, or the first searchable box if focus is somewhere else. this is ignored while editing a text field.

long dialogs scroll to keep the focused control visible. Page Up/Page Down and the mouse wheel can be used to scroll manually, although moving focus switches back to automatic scrolling.

## mouse

mouse input works in terminals with xterm mouse protocol support. clicking a field focuses it, clicking a checkbox toggles it, clicking a radio/select option commits that choice, and clicking a `shape_graph` rectangle reports `__graph:<id>:<value>`. sliders can be adjusted by clicking their track, and footer buttons can be clicked normally. right-clicking a button with a `menu` opens its dropdown.

double-clicking a slider opens the numeric editor. text fields receive focus at the end of their current value and can then be edited with the keyboard.

## json output

when a dialog is submitted, the selected values are printed as JSON and `ratl` exits with status `0`:

```json
{"action":"submit","button":"ok","values":{"name":"Ada Lovelace","email":"ada@example.com","handle":"@ada","notifications":true,"autosave":false,"theme":"Catppuccin","volume":60,"mode":"normal","remember":false}}
```

cancelling exits with status `1` and still prints the current values, but with `"action":"cancel"`. invalid YAML, duplicate control IDs or a missing controlling terminal exit with status `2` and print an error to stderr.

## layout

a dialog is just a tree of elements, with containers holding other elements and controls providing the values returned when it's closed.

- **containers:** `column`, `row`, `grid` and `box`.
  - `row`/`column`: `gap`, `justify` (`start|center|end|space_between|space_around`), `align` (`stretch|start|center|end`).
  - `box`: bordered container with optional `title`, `padding`, `gap`, `direction` (`column|row`), and `border` (`rounded|plain|double|thick|left|none`). In a `row`, a box can set `width` (cells or `%`) so sidebars/panels stay fixed while siblings flex.
  - `grid`: `columns`, `column_gap`, `row_gap`, optional `row_height`.
- **text:** `label`, `separator`, `spacer` (`height`, optional `width`, `flex` to fill remaining row/column space).
- **images:** `image` (PNG, JPEG, WebP, GIF, BMP and TIFF).
- **graphs:** `shape_graph`, `bar_graph`, `line_graph`.
- **controls:** `checkbox`, `radio`, `text`, `select`, `slider`.
- **buttons:** a footer array with `submit`, `cancel`, `reset`, `reset:<id>`, `reset_box:<id>`, `focus:<id>` actions and optional dropdown `menu` items. Use `buttons_align: left|center|right` on the dialog to position them.

rows split width between children (fixed-width items keep their size; others share the rest). columns allocate natural height; a `spacer` with `flex: 1` can push content apart. longer forms scroll with Page Up/Page Down or the mouse wheel, and focus navigation keeps the current control visible.

### minimal example

```yaml
title: Hello
children:
- type: label
  text: What should I call you?
- type: text
  id: name
  label: Name
  value: Ada
- type: checkbox
  id: loud
  label: Be enthusiastic
```

### images

the `image` element loads a local file and draws it using true-colour half blocks. this works in terminals with 24-bit colour support (including `foot`), without needing Sixel or Kitty graphics support.

paths are relative to the directory containing the dialog YAML, and `~/` or `$HOME/` are expanded.

```yaml
type: image
path: wallpapers/forest.png
height: 12
width: 80%
fit: contain
align: center
valign: center
alt: Wallpaper preview
```

- `height` is in terminal rows (default `12`).
- `width` can be a cell count or percentage. if omitted, the image uses the available width.
- `fit` can be `contain` (default), `cover` or `stretch`.
- `align` can be `left`, `center` (default) or `right`.
- `valign` can be `top`, `center` (default) or `bottom`.
- `alt` is shown if the image can't be decoded.

images are loaded when the dialog opens, rather than on every redraw. it's just a terminal preview, not a graphics protocol.

### graphs

three graph element types share the same colour format as themes (names, hex strings, ANSI indexes or RGB arrays):

- **`shape_graph`**: coloured rectangles, either proportional left-to-right (`layout: flow`, default) or placed with normalised coordinates (`layout: absolute`, `x`/`y`/`width`/`height` in `0.0..=1.0`). Each `item` has `label`, `size` (relative weight in flow layout), optional `color`, `text_color`, `value`, and optional multi-line label (`\n`). `height` sets rows (default `3`), and `legend: true` lists full labels under the diagram in two columns. Giving the graph an `id` makes its rectangles clickable; clicking reports `button: "__graph:<id>:<value>"` (falling back to the item label).
- **`bar_graph`**: `bars` (`label`, `value`, optional `color`) with `direction: vertical|horizontal`, `height` (default `3`), and optional `max`. Vertical bars reserve one row underneath for labels.
- **`line_graph`**: `series` (`name`, optional `color`, `points`) rendered as a braille plot with `height` (default `3`), optional `y_min`/`y_max`, optional `label` above, and `axes: true` (default) for right-aligned min/max labels on the left.

```yaml
- type: shape_graph
  id: disk_map
  height: 2
  legend: true
  items:
  - label: "300MiB\nESP"
    size: 300
    color: "#659bd5"
    value: "1"
  - label: "unallocated"
    size: 1
    color: "#303030"
    value: "free"
```

### buttons and dropdown menus

button `action` values:

| action | effect |
| --- | --- |
| `submit` / `cancel` | finish the dialog (default: `submit`) |
| `reset` | reset **all** controls to their declared defaults and stay open |
| `reset:<id>` (or `{"reset":"<id>"}`) | reset one control to its default |
| `reset_box:<id>` (or `{"reset_box":"<id>"}`) | reset every control inside a named `box` |
| `focus:<id>` | move keyboard focus to a control |

a button can also carry a `menu`, turning the right mouse button (or left, or both) into a dropdown:

```yaml
buttons:
- id: partition
  label: Partition
  action: submit          # normal left-click action
  dropdown_on: right      # left|right|both (default: right)
  menu:
  - label: New partition
    value: new
  - label: Delete
    value: delete
    kind: danger
```

`dropdown_on: right` keeps normal left-click behaviour and opens the menu on right click (keyboard: `Space` opens it). `dropdown_on: left` maps left click to the menu and right click to `action` (keyboard `Enter` opens the menu). `dropdown_on: both` opens the menu from both mouse buttons. Selecting a menu item finishes the dialog with `button: "__menu:<button>:<value>"` (or `"action": "cancel"` for an item with `action: cancel`).

### options and controls

radio and select controls use the same option format:

```yaml
type: radio
id: mode
label: Startup mode
options:
- label: Normal
  value: normal
- label: Safe
  value: safe
selected: 0
activation: enter
navigation: options_then_focus
```

radio controls start without an active marker, even if they already have keyboard focus. `Up` and `Down` move a preview marker through the options, and Enter commits the highlighted choice. clicking an option commits it immediately. once a choice is committed, its marker stays active while you move the cursor around.

set `"start_unselected": false` to activate the configured `selected` value on startup. `"exit_on_enter": true` submits the dialog after an option is committed with Enter or a mouse click. `"initial_focus"` accepts a control or button ID and sets where keyboard focus starts.

`select` uses the same option format, but displays a scrolling window of up to eight options. longer lists also show a `[current/total]` count beside the label.

both controls accept a `navigation` setting for Up/Down behaviour:

- `options_then_focus` (default) moves through the options, then moves focus to the previous/next control at either end.
- `options` wraps around the options without leaving the control.
- `focus` skips the options and moves directly between controls.

text fields support `placeholder`, `password` and `max_length`. sliders support `min`, `max`, `step` and `value`, with values stored as `i64`. this means they can handle larger ranges, like raw backlight levels, without being limited to 100.

every interactive control needs a unique `id`, which becomes its key in the returned `values` object.

### control symbols

the dialog-level `symbols` object lets you change the markers used by controls and buttons. anything you leave out keeps its default.

```yaml
symbols:
  checkbox_checked: ●
  checkbox_unchecked: ○
  radio_selected: ●
  radio_unselected: ○
  select_selected: ›
  select_unselected: ' '
  slider_left: ''
  slider_right: ''
  slider_filled: ━
  slider_empty: ─
  button_left: ''
  button_right: ''
children:
- type: label
  text: Theme preview
```

### theming

colours can be names (`"cyan"`, `"dark_gray"`, `"reset"`), hex strings (`"#89b4fa"`), ANSI indexes (`12`) or RGB arrays (`[137, 180, 250]`).

pick a built-in preset for a good-looking menu with one line:

```yaml
theme: dark   # forest (default), dark, catppuccin, nord, light, mono
```

or start from a preset and override specific colors:

```yaml
theme:
  preset: nord
  accent: '#a6e3a1'
  border: '#88c0d0'
```

full custom theme (all fields optional; missing ones fall back to defaults):

```yaml
theme:
  foreground: '#cdd6f4'
  background: '#1e1e2e'
  label: '#cdd6f4'
  muted: '#6c7086'
  border: '#89b4fa'
  title: '#89b4fa'
  accent: '#a6e3a1'
  focus_foreground: '#1e1e2e'
  focus_background: '#89b4fa'
  input_foreground: '#cdd6f4'
  input_background: '#313244'
  danger: '#f38ba8'
  error: '#f38ba8'
```

individual elements can also have a `style` object with `fg`, `bg`, `bold`, `italic`, `underlined` and `dim`. `schema.yaml` has the full list of fields and their defaults.

### searchable boxes

boxes can set `search` to `fuzzy` or `contains`, but they need an `id` as well. ratl adds a query field that filters the labels, IDs, titles and choices of the elements inside the box.

radio and select controls filter their own options too, without moving around in the layout. this is useful for long category or theme lists where scrolling through everything gets tedious.

the generated field ID is `__ratl_search_<box-id>`.

### fullscreen dialogs

set `"fullscreen": true` to use the entire terminal without the outer border and title card. this is useful for settings tools that build their own layout using nested boxes, backgrounds and padding.
