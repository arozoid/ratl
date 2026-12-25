# ratl

`ratl` renders declarative terminal dialogs with [ratatui](https://ratatui.rs/). Dialogs use `.ratml`, an XML format designed for terminal layouts and controls.

## Build and run

```sh
cargo build --release
install -Dm755 target/release/ratl ~/.local/bin/ratl
ratl ratl.ratml
```

With no file argument, `ratl` reads `./ratl.ratml`. Use `-` to read a file from stdin, or pipe a `.ratml` document into `ratl`. JSON files are opened explicitly with `--json`; JSON objects remain accepted on stdin for programmatic callers.

```sh
ratl examples/form.ratml
cat dialog.ratml | ratl
ratl --json settings.json
ratl --validate ratl.ratml
ratl --schema
```

The dialog is drawn on the controlling terminal and the result is printed as JSON on stdout, so shell scripts can capture it:

```sh
result=$(ratl settings.ratml)
```

Submit exits with status `0`; cancel exits with status `1`; invalid input exits with status `2`.

## `.ratml`

`.ratml` uses well formed UTF-8 XML. Use quoted attribute values, including for booleans and numbers. Escape XML text such as `&` as `&amp;`. A complete demo is in [ratl.ratml](ratl.ratml); `ratl --schema` opens a scrollable reference dialog.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<ratl title="Settings" width="80%" min-width="50" max-width="100" padding="1">
    <theme>
        <color name="accent" value="#a6e3a1"/>
        <color name="background" value="#1e1e2e"/>
    </theme>

    <box title="Profile" direction="column" padding="1" gap="1">
        <text id="name" label="Name" value="Ada" placeholder="Your name"/>
        <checkbox id="notifications" label="Desktop notifications" checked="true"/>
    </box>

    <buttons>
        <button action="cancel">Cancel</button>
        <button action="submit" kind="primary">Save</button>
    </buttons>
</ratl>
```

Element and attribute names use kebab-case. Containers (`box`, `row`, `column`, `grid`) contain child elements. Labels use their text content. Other controls use attributes for their values. Element style can be set directly with `fg`, `bg`, `bold`, `italic`, `underlined`, and `dim` attributes.

### Dialog settings

The `<ratl>` element accepts `title`, `width`, `min-width`, `max-width`, `padding`, `fullscreen`, `enter-submits`, `initial-focus`, `search-shortcut`, `gap`, and `buttons-align`.

Set colors inside `<theme>` with `<color name="..." value="..."/>`. Set control glyphs inside `<symbols>` with `<symbol name="..." value="..."/>`. Colors accept named colors and hex strings.

### Layout and visuals

- Text: `<label>`, `<separator/>`, `<spacer height="1" flex="1"/>`.
- Containers: `<box>`, `<row>`, `<column>`, and `<grid>`. Box attributes include `title`, `direction`, `border`, `padding`, `gap`, `width`, `height`, `flex`, `overflow`, and `visibility`. Rows support `wrap`; rows and columns support `align` and `justify`. A box with `overflow="scroll"` and an `id` gets its own wheel and Page Up/Page Down scrolling.
- Images: `<image path="..." height="12" width="80%" fit="contain"/>`. Paths are relative to the `.ratml` file; `~/` and `$HOME/` are expanded.
- Graphs: `<shape-graph>`, `<bar-graph>`, and `<line-graph>`, containing `<item>`, `<bar>`, or `<series>` elements. Graphs support labels, colors, proportions, coordinates, axes, and clickable shape values.
- Tables: `<table>` contains `<header>` and `<row value="...">` elements; each row contains `<cell>` entries. Set `align`, `height`, `border`, and `borders`. Use `padding-left`, `padding-right`, `padding-top`, `padding-bottom`, and matching `margin-*` attributes for per-side table spacing.

### Controls

Interactive controls need unique IDs. Their values are returned in the JSON `values` object.

```xml
<radio id="mode" label="Startup mode" selected="0">
    <option value="normal">Normal</option>
    <option value="safe">Safe</option>
</radio>

<select id="theme" label="Theme">
    <option>Catppuccin</option>
    <option value="nord">Nord</option>
</select>

<slider id="volume" label="Volume" min="0" max="100" step="5" value="60"/>
<number id="port" label="Port" min="1" max="65535" step="1" value="8080"/>
<password id="secret" label="Password" required="true" min-length="8"/>
<textarea id="notes" label="Notes" rows="5" placeholder="Write a note"/>
<file id="config" label="Config file"/>
<date id="start" label="Start date" value="2026-12-25"/>
<time id="wake" label="Wake time" value="07:30"/>
<color id="accent" label="Accent color" value="#82AAFF"/>
<switch id="quiet" label="Quiet mode" checked="true"/>
<progress label="Download" value="45" max="100"/>
```

`radio` and `select` support `selected` and `navigation`. Radio also supports `activation`, `start-unselected`, and `exit-on-enter`. Text controls support `placeholder`, `password`, `max-length`, `min-length`, `pattern`, `description`, `tooltip`, and `help`. `.ratml` also accepts `<password>`, `<textarea>`, `<file>`, `<date>`, `<time>`, and `<color>` input elements. `<number>` returns an integer, `<progress>` displays progress, and `<switch>` is a compact checkbox.

Validation runs when a submit action is chosen. `required`, `min-length`, `max-length`, and `pattern` apply to text-like controls; `min`, `max`, and `step` constrain numbers. Patterns use Rust regular-expression syntax. Failed submissions show the first error and focus the field that needs attention.

`readonly="true"` prevents edits while keeping the value in the result. `disabled="true"` prevents edits and skips validation. `description` and `help` render below controls; `tooltip` appears while a supported control has focus.

`visible-when`, `enabled-when`, and `required-when` accept a control ID, a negated ID such as `!advanced`, or an equality such as `mode=manual`. A false `visible-when` collapses a control or fieldset, and `enabled-when` prevents edits while its condition is false.

```xml
<checkbox id="advanced" label="Advanced settings"/>
<fieldset title="Advanced" visible-when="advanced">
    <text id="config-path" label="Configuration path" required-when="advanced"/>
    <checkbox id="debug" label="Enable debugging" enabled-when="advanced"/>
</fieldset>
```

The initial `value` is used when a control has no explicit `default`. Reset returns controls to their declared default, falling back to the initial value. Text-like controls return JSON strings, numbers return JSON numbers, checkbox and switch controls return booleans, and choices return the selected option's string value. Missing optional values use their declared initial value; empty text inputs return an empty string.

Tables return the selected row's `value`, or `null` when there are no rows. Progress indicators are display-only and are not included in the result.

The result wraps those values with the action and selected button:

```json
{
  "action": "submit",
  "button": "Save",
  "values": {
    "name": "Ada Lovelace",
    "notifications": true,
    "volume": 60,
    "mode": "normal"
  }
}
```

Controls without an explicit value start at their type's initial value: empty string for text, false for booleans, the first selected option for choices, and the declared minimum (or zero) for numbers and sliders. Setting `default` changes what reset restores without changing the initial value.

### Buttons and menus

`<buttons>` contains `<button>` elements. Button text supplies its label; set `id`, `action`, and `kind` as attributes. Actions are `submit`, `cancel`, `reset`, `reset:<id>`, `reset_box:<id>`, `focus:<id>`, `focus-next`, `focus-previous`, `submit:<fieldset-id>`, and `toggle:<checkbox-id>`.

```xml
<buttons>
    <button id="actions" action="submit" dropdown-on="both">
        Actions
        <menu>
            <item label="Refresh" value="refresh"/>
            <item label="Delete" value="delete" kind="danger"/>
        </menu>
    </button>
    <button id="ok" action="submit" kind="primary">OK</button>
</buttons>
```

`dropdown-on` accepts `left`, `right`, or `both`. Actions also include `focus-next`, `focus-previous`, `submit:<id>`, and `toggle:<id>`. Selecting a menu item returns a button value like `__menu:actions:refresh`.

## Keyboard and mouse

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` | Move focus |
| `Up` / `Down` | Move through choices or focus |
| `Left` / `Right` | Adjust sliders, move text cursor, or focus |
| `Space` | Toggle or activate the focused control |
| `Home` / `End` | Jump to a field or range boundary |
| `Enter` | Activate the focused control or submit |
| `Page Up` / `Page Down` | Scroll a long dialog |
| `Esc` / `Ctrl+C` | Cancel |

Mouse clicks focus controls, toggle checkboxes, choose options, adjust sliders, activate buttons, and select clickable graph items. Right-click opens a button menu by default. Double-clicking a slider opens its numeric editor.
