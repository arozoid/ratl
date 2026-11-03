# ratl

`ratl` is a small declarative terminal-dialog tool in the spirit of `zenity`,
`yad`, and `gtkdialog` — except that every dialog is described in JSON and
rendered with [ratatui](https://ratatui.rs/).

It is intended for shell scripts, installer frontends, and quick forms that
need more structure than a plain prompt but should not pull in a graphical
toolkit.

```text
+─ ratl demo ─────────────────────────────────────────────+
│ A JSON-described form rendered entirely in the terminal.│
│ ┌ Profile ─────────────────────────────────────────────┐ │
│ │ Name                                                │ │
│ │ Ada Lovelace▏                                        │ │
│ │ Email                    Handle                      │ │
│ │ ada@example.com          @ada                        │ │
│ └──────────────────────────────────────────────────────┘ │
│ [x] Desktop notifications  [ ] Auto-save changes        │
│ Theme                      Volume                        │
│ (*) Catppuccin             [████████████░░░░] 60        │
│ ( ) Nord                                                 │
│ ( ) Solarized                                            │
│ ┌ Session ─────────────────────────────────────────────┐ │
│ │ Startup mode                                         │ │
│ │ (*) Normal                                           │ │
│ │ ( ) Safe                                             │ │
│ │ ( ) Recovery                                         │ │
│ │ [ ] Remember this choice                             │ │
│ └──────────────────────────────────────────────────────┘ │
│                                      [ Reset ] [ Cancel ] [ Save ] │
+──────────────────────────────────────────────────────────+
```

## Build

```sh
cargo build --release
install -Dm755 target/release/ratl ~/.local/bin/ratl
```

## Run

With no arguments, `ratl` loads `./ratl.json`:

```sh
ratl
```

Or pass a file / inline JSON:

```sh
ratl examples/form.json
ratl --json '{"title":"Hi","children":[{"type":"label","text":"Hello"}]}'
cat dialog.json | ratl
```

The repository's `ratl.json` is a complete demo, and
`examples/form.json` is a smaller ready-to-copy example.

`stdin` does not have to be a terminal: the dialog JSON can arrive on a pipe
(`cat dialog.json | ratl`). Key events and raw mode come from the controlling
terminal (`/dev/tty`), which crossterm opens itself. If `stdout` is redirected
or captured, the dialog is still drawn on the terminal and the JSON result goes
to stdout:

```sh
result=$(ratl examples/form.json)
```

Without a terminal, `ratl` exits `2`; use `--validate` for non-interactive
checks.

Validate a document without opening the TUI:

```sh
ratl --validate ratl.json
# {"buttons":3,"controls":8,"schema":"./schema.json","title":"ratl demo","valid":true}
```

Print the machine-readable schema:

```sh
ratl --schema > schema.json
```

## Keyboard

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` | Move focus |
| `Up` / `Down` | Move through radio/select options, then to an adjacent control; other controls move focus |
| `Left` / `Right` | Adjust a slider, move a text cursor, or move focus |
| `Space` | Toggle a checkbox, preview/cycle a choice, or press a button |
| `Home` / `End` | Jump to start/end of a field, choice list, or range |
| `Enter` | Activate the focused control/button, or submit the dialog |
| Configured search shortcut | Focus the active searchable box |
| `Esc` / `Ctrl+C` | Cancel |

Pressing `Enter` on a slider (or double-clicking it) opens an inline numeric
editor. Type a value and press `Enter` again to apply it; `Esc` closes the
editor without changing anything. Typed values are clamped to the slider's
`min`/`max`, including ranges above 100.

Set `"enter_submits": false` to prevent Enter from submitting the dialog or
activating a focused button. Radio options can still be committed with Enter,
and buttons remain clickable with the mouse.
Set `"search_shortcut": "/"` to make `/` focus the fuzzy/contains search field
for the currently focused box (or the first searchable box when focus is
outside one). The shortcut is ignored while editing a text field.

Long content scrolls automatically to keep the focused control visible. Use Page Up/Page Down or the mouse wheel to scroll manually; changing focus resumes automatic scrolling.

## Mouse

Mouse input works in terminals that support the xterm mouse protocol. Click a
field to focus it, a checkbox to toggle it, a radio/select option to choose it,
a slider track to set its value, or a footer button to activate it. Double-click
a slider to type an exact value. Text fields receive focus at the end of their
current value and can then be edited with the keyboard.

## JSON output

On submit, the selected values are printed as JSON and the process exits `0`:

```json
{"action":"submit","button":"ok","values":{"name":"Ada Lovelace","email":"ada@example.com","handle":"@ada","notifications":true,"autosave":false,"theme":"Catppuccin","volume":60,"mode":"normal","remember":false}}
```

Cancel exits `1` and still prints the current values with
`"action":"cancel"`. Invalid JSON, duplicate control IDs, or a missing
controlling terminal exits `2` with a diagnostic on stderr.

## Layout model

The document is a tree of elements:

- **Containers**: `column`, `row`, `grid`, and `box` (a bordered container
  with a title, padding, gap, and a `column`/`row` direction). A box inside a
  row may set `width` (cells or a percentage) to keep a fixed size while its
  siblings share the remaining space.
- **Text**: `label`, `separator`, `spacer`.
- **Images**: `image` (PNG, JPEG, WebP, GIF, BMP, TIFF).
- **Controls**: `checkbox`, `radio`, `text`, `select`, `slider`.
- **Buttons**: a footer array with `submit`, `cancel`, and `reset` actions.

Rows and grids divide their available width evenly. Columns allocate the
natural height of each child. Long forms support Page Up/Page Down and mouse-wheel scrolling, while focus navigation keeps controls visible.

### Minimal example

```json
{
  "title": "Hello",
  "children": [
    { "type": "label", "text": "What should I call you?" },
    { "type": "text", "id": "name", "label": "Name", "value": "Ada" },
    { "type": "checkbox", "id": "loud", "label": "Be enthusiastic" }
  ]
}
```

### Images

`image` decodes a local file and paints it with true-colour half blocks, so it
works in any terminal that supports 24-bit colour (including `foot`). Paths are
relative to the directory containing the dialog JSON; `~/` and `$HOME/` are
expanded.

```json
{
  "type": "image",
  "path": "wallpapers/forest.png",
  "height": 12,
  "width": "80%",
  "fit": "contain",
  "align": "center",
  "valign": "center",
  "alt": "Wallpaper preview"
}
```

- `height` is in terminal rows (default `12`).
- `width` is an optional cell count or percentage; without it the image uses
  the available width.
- `fit` is `contain` (default), `cover`, or `stretch`.
- `align` is `left`, `center` (default), or `right`.
- `valign` is `top`, `center` (default), or `bottom`.
- `alt` is shown instead of the image when the file cannot be decoded.

Images are loaded once when the dialog opens, not on every redraw. The preview
is a terminal rendering, not a graphics protocol: it is deliberately portable
and does not need sixel or Kitty support.

### Options and controls

```json
{
  "type": "radio",
  "id": "mode",
  "label": "Startup mode",
  "options": [
    { "label": "Normal", "value": "normal" },
    { "label": "Safe", "value": "safe" }
  ],
  "selected": 0,
  "activation": "enter",
  "navigation": "options_then_focus"
}
```

Radio controls start without an active marker, even when they receive keyboard
focus. `Up`/`Down` move a neutral cursor marker; Enter commits the keyboard
preview. Mouse clicks commit the clicked option immediately. A committed marker
stays active while the cursor moves. Set `"start_unselected": false` to show the
configured `selected` value as active on startup. Set `"exit_on_enter": true`
to submit the dialog after Enter or a mouse click commits an option. Set
`"initial_focus"` to a control or button ID to choose the initial keyboard focus.

`select` uses the same option format. It shows a scrolling window of up to
eight options, marks the current choice, and adds a `[current/total]` count to
the label when the list is longer. Radio and select controls accept a
`navigation` setting for `Up`/`Down`: `options_then_focus` (default) walks
through their options and hands focus to the previous/next control at either
end; `options` wraps through the options without leaving the control; `focus`
skips the options and moves focus through controls. `text` supports
`placeholder`, `password`, and `max_length`. `slider` supports `min`,
`max`, `step`, and `value`; values are `i64`, so large ranges such as a raw
backlight level are supported. Every interactive control needs a unique `id`; that
id becomes the key in the result object.

### Control symbols

Override the dialog-level `symbols` object to change the text markers used by
controls and buttons. Omitted fields keep their defaults.

```json
{
  "symbols": {
    "checkbox_checked": "●",
    "checkbox_unchecked": "○",
    "radio_selected": "●",
    "radio_unselected": "○",
    "select_selected": "›",
    "select_unselected": " ",
    "slider_left": "",
    "slider_right": "",
    "slider_filled": "━",
    "slider_empty": "─",
    "button_left": "",
    "button_right": ""
  },
  "children": [{"type":"label", "text":"Theme preview"}]
}
```

### Theming

Colors can be names (`"cyan"`, `"dark_gray"`, `"reset"`), hex strings
(`"#89b4fa"`), ANSI indexes (`12`), or RGB arrays (`[137, 180, 250]`). The
built-in default is a forest-green palette; a document `theme` replaces it.

```json
{
  "theme": {
    "foreground": "#cdd6f4",
    "background": "#1e1e2e",
    "label": "#cdd6f4",
    "muted": "#6c7086",
    "border": "#89b4fa",
    "title": "#89b4fa",
    "accent": "#a6e3a1",
    "focus_foreground": "#1e1e2e",
    "focus_background": "#89b4fa",
    "input_foreground": "#cdd6f4",
    "input_background": "#313244",
    "danger": "#f38ba8",
    "error": "#f38ba8"
  }
}
```

Individual elements also accept a `style` object with `fg`, `bg`, `bold`,
`italic`, `underlined`, and `dim`. `schema.json` is the authoritative list of
fields and defaults.

### Searchable boxes

Boxes may set `search` to `fuzzy` or `contains` and must then have an `id`. Ratl
adds a query field that filters child element labels, IDs, titles, and choices.
Radio and select controls keep their place and filter their individual options,
so searching a long category or theme list narrows the choices in place. The
field ID is `__ratl_search_<box-id>`.

### Fullscreen dialogs

Set `"fullscreen": true` to draw the dialog across the entire terminal without
the outer border and title card. This is useful for settings applications that
compose their own layout from nested boxes, backgrounds, and padding.
