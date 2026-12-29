# ratl

ratl renders interactive terminal dialogs from `.ratml` documents. `.ratml` is a small, XML-based interface format for layout, controls, styling, validation, and actions.

## quick start

```sh
ratl dialog.ratml
ratl --json settings.json
ratl --schema
```

`ratl FILE` reads `.ratml`. `ratl --json FILE` reads the JSON dialog representation. Without a file, ratl reads `./ratl.ratml`, or JSON from standard input when stdin is piped. `ratl --validate FILE` checks a document without opening the dialog.

## element reference

Each element entry follows the same order: definition, options, value behavior, example. The static reference is available with `ratl --schema` and in [reference.ratml](reference.ratml).

### `<ratl>`: dialog document

Contains a theme, symbols, hotkeys, layout elements, and an optional footer. Global options include `title`, `width`, `min-width`, `max-width`, `padding`, `gap`, `fullscreen`, `initial-focus`, `search-shortcut`, `enter-submits`, `buttons-align`, and `border`.

`border` accepts `rounded`/`curved` (default), `plain`/`square`, `double`, `thick`, `dashed`, `curved_dashed`, `triple`, `quadruple`, `heavy_dashed`, `heavy_triple`, `heavy_quadruple`, `left`, or `none`. `none` removes the bounding box and draws an unframed card. Top-level `<footer>` elements are pinned to the terminal edge outside the card; other children stay inside the card.

```xml
<ratl title="settings" width="80%" min-width="60" padding="1" border="rounded">
    <label>network settings</label>
</ratl>
```

### `<box>`, `<fieldset>`, `<row>`, `<column>`, `<grid>`: layout

Containers group and place elements. Options vary by element and include `id`, `title`, `direction`, `width`, `height`, `align`, `justify`, `wrap`, `flex`, `overflow`, `visibility`, `gap`, `padding`, `border`, `borders`, `border-style`, `border-color` (`border-fg`), `background`, and `search`. A searchable box or fieldset uses `search="contains"` or `search="fuzzy"`; its title, ids, labels, descriptions, and child content are searchable. Search inputs can be styled with `search-style` / `search-*` attributes (for example `search-fg`, `search-bg`, `search-bold`). `overflow="scroll"` on a box with an `id` scrolls that box locally while surrounding content stays fixed; `overflow="clip"` clips overflow, and `overflow="visible"` (default) does not clip.

```xml
<fieldset id="network" title="network" search="contains">
    <text id="hostname" label="hostname" placeholder="example.local"/>
    <number id="port" label="port" value="22" min="1" max="65535"/>
</fieldset>
```

### `<layout>` and `<footer>`: boundless layout

A top-level `<layout>` replaces the centered dialog card and is positioned directly on the terminal canvas without an outer box. Multiple layouts can share the canvas.

Options include `id`, `title`, `direction`, `border`, `borders`, `border-style`, `border-color` (`border-fg`), `x`, `y`, `width`, `height`, `align`, `justify`, `cross-align`, `padding`, `gap`, `overflow`, `buttons-direction`, `background`, `style`, and flattened control metadata (`visible-when`, `enabled-when`, `required-when`, etc.). Positions and sizes accept cells or percentages; an explicit layout height percentage resolves against the canvas height remaining after pinned top/bottom footers. `overflow` accepts `visible`, `clip`, or `scroll`; `scroll` requires a non-empty `id` and scrolls only that layout's content, so one pane can scroll while another stays fixed. `buttons-direction` arranges inline layout buttons in a `row` (default) or `column`. Inline `<buttons>` inside a layout are added to dialog focus and actions.

`border` is a legacy side shortcut and glyph style; `borders` (`none`/`all`/`horizontal`/`vertical`/`top`/`right`/`bottom`/`left`) overrides side selection, `border-style` selects the glyph independently, and `border-color` overrides the border foreground. `background` fills the layout or box, including borders and title, and is inherited by descendants unless overridden.

A `<footer>` pins a label or button row to the top or bottom edge. Options are `position` (`top` or `bottom`, default `bottom`), `alignment` (`left`, `center`, or `right`), `separator`, and `style`. Inline `<buttons>` are supported inside a footer. Top-level footers stay outside the centered dialog card as well as in boundless layout mode.

```xml
<ratl border="none">
    <layout id="side" x="0" y="0" width="30%" height="100%" border="left"
            overflow="scroll" padding="1">
        <label>navigation</label>
    </layout>
    <layout id="main" x="30%" y="0" width="70%" height="100%" border="none"
            overflow="scroll" padding="1" gap="1">
        <label>content</label>
        <buttons>
            <button label="close" action="cancel"/>
        </buttons>
    </layout>
    <footer position="bottom" alignment="center" separator="true">
        <label dim="true">esc cancels</label>
    </footer>
</ratl>
```

### `<hotkeys>` and `<hotkey>`: global shortcuts

Hotkeys are resolved before control input. Each `<hotkey>` accepts `key`, `action`, an optional `id` for element-targeted actions, and optional `while-typing` (`"true"` to let a plain-character binding fire while a text control is focused; default ignored while typing). Keys support combos such as `ctrl+s`, `ctrl+r`, `esc`, `enter`, `f2`, and `shift+tab`.

Actions are `quit`/`exit`/`cancel`, `return`/`save`/`submit`, `reset` (optionally with `id`), `focus` (with `id`), `scroll` (with `id`), `move` (focus and scroll with `id`), `navigate` (with `id`; focuses the target when focusable and scrolls it into view), `focus-next`, `focus-previous`, `choice-next` (with `id`), and `choice-previous` (with `id`). Plain-letter bindings are ignored while typing in a text control unless `while-typing` is enabled.

```xml
<hotkeys>
    <hotkey key="ctrl+s" action="return"/>
    <hotkey key="ctrl+r" action="reset"/>
    <hotkey key="f2" action="focus" id="username"/>
</hotkeys>
```

### `<label>`, `<separator>`, `<spacer>`, `<image>`, `<progress>`: display

These elements display text, spacing, images, or progress without accepting input. Style options include `fg`, `bg`, `bold`, `italic`, `underlined`, and `dim`. `image` also accepts `path`, `width`, `height`, `fit`, `align`, `valign`, and `alt`; `progress` accepts numeric `value` and `max`.

Labels, choice options, buttons, headers, and table cells also support inline `<color ...>text</color>` markup in their decoded text: `fg`/`color`, `bg`/`background`, `bold`/`b`, `italic`/`i`, `underline`/`u`, `dim`, and `highlight`/`reverse` (a boolean for reversed video, or a colour for background highlight). Because `.ratml` is XML, escape the markup angle brackets as XML entities in `.ratml` source (JSON strings use the literal tags directly). Focused or selected rows strip markup so the focus highlight stays readable, and filtering ignores markup tags. Escape literal markup with `\<color` and `\</color>` (in `.ratml` source, `\&lt;color` and `\&lt;/color&gt;`); malformed or unmatched tags stay literal.

```xml
<label bold="true" fg="#89b4fa">connected</label>
<label>&lt;color fg="#6aa84f" bold&gt;r&lt;/color&gt;
    &lt;color bg="#252825"&gt;run&lt;/color&gt;</label>
<progress label="copy" value="45" max="100"/>
```

### `<text>`, `<password>`, `<textarea>`, `<file>`: string input

These controls return strings. Options include `id`, `label`, `value`, `default`, `placeholder`, `description`, `tooltip`, `help`, `required`, `min-length`, `max-length`, `pattern`, `readonly`, `disabled`, `visible-when`, `enabled-when`, and `required-when`. `password` masks the value, `textarea` uses `rows` for its visible height, and `file` edits a path without launching a picker.

Set `filter="id"` on an input (or textarea) to filter another element as you type: labels, lines, checkboxes, radio/select options, table rows, or children of a container with that `id`. `filter-mode` defaults to `contains` and also accepts `fuzzy`; each non-empty line of a textarea is a separate OR term. The input and the filtered list keep their own `style`, borders, and colors. Arrow keys on the input move through a filtered choice list.

```xml
<text id="username" label="username" required="true" min-length="3" max-length="24"/>
<password id="token" label="access token"/>
<textarea id="notes" label="notes" rows="4"/>
<file id="config" label="configuration path"/>
```

### `<number>` and `<slider>`: numeric input

Both return JSON numbers. `number` accepts `value`, `default`, `min`, `max`, and `step`; `slider` accepts the same bounds and a visible range control.

```xml
<number id="port" label="port" value="8080" min="1" max="65535" step="1"/>
<slider id="volume" label="volume" min="0" max="100" step="5" value="60"/>
```

### `<checkbox>` and `<switch>`: boolean input

Both return JSON booleans and accept `id`, `label`, `checked`, `default`, `description`, `disabled`, and conditional attributes. `switch` uses the compact toggle style.

```xml
<checkbox id="notifications" label="desktop notifications" checked="true"/>
<switch id="autosave" label="auto-save"/>
```

### `<radio>` and `<select>`: choice input

Both return the selected option value as a JSON string. Options are child `<option>` elements; each accepts optional `value`. Controls accept `id`, `label`, `selected`, `default`, `navigation`, `disabled`, and (for `select`) `search` (`contains` or `fuzzy`), `dropdown`, `max-items`, plus `search-style`/`search-*` styling for the filter input.

`dropdown="true"` shows a collapsed field by default. Click the field or start typing to open the option list as a modal popup; click the field again or press Esc to close it. The search input is merged into the collapsed field. An empty filter shows all options up to `max-items`, which limits how many option rows are visible at once.

```xml
<select id="theme" label="theme" selected="0" search="contains" dropdown="true" max-items="8">
    <option value="catppuccin">catppuccin</option>
    <option value="nord">nord</option>
</select>
```

### `<date>`, `<time>`, `<color>`: formatted string input

Each returns a string. `date` is a compact dropdown that opens a calendar and returns `YYYY-MM-DD`. `time` uses scrolling segments and returns `HH:MM` or `HH:MM:SS`. `color` accepts `#RGB` or `#RRGGBB` and displays a swatch.

```xml
<date id="birthday" label="date" value="2026-12-25"/>
<time id="alarm" label="time" value="07:30"/>
<color id="accent" label="accent" value="#89b4fa"/>
```

### `<table>`: aligned data and selection

Options include `id`, `label`, `headers`, `interactive`, `selected`, `default`, `height`, `align`, `navigation`, `border`, `borders`, `padding`, and `margin`. `interactive` defaults to true; selectable tables return their selected row `value`. `interactive="false"` makes a static table with no focus, selection marker, or returned control value. Child `<row value="...">` elements contain `<cell>` elements.

```xml
<table id="devices" headers="name|state" height="4">
    <row value="wifi"><cell>wifi</cell><cell>on</cell></row>
    <row value="bluetooth"><cell>bluetooth</cell><cell>off</cell></row>
</table>
```

### `<code>`: wrapped code text

`code` wraps text and can scroll in a bounded viewport. Options are `id`, `width`, `height`, `copy`, and the usual style attributes. With `copy="true"`, a copy button uses `wl-copy`, `xclip`, `xsel`, or `pbcopy` when available. Punctuation characters `<>:;"'()[]{}\|`` use the theme muted color. Nested inside a `<button>`, code text becomes the button label and its style applies to that label.

```xml
<code id="command" width="60" height="4" copy="true">ratl --json settings.json</code>
```

### `<buttons>` and `<button>`: actions

Buttons accept `id`, `action`, `kind`, `dropdown-on`, `label-style`, and an optional `<menu>` containing `<item>` elements. Actions are `submit`, `cancel`, `reset`, `reset:<id>`, `reset_box:<id>`, `focus:<id>`, `scroll:<id>`, `move:<id>`, `navigate:<id>`, `focus-next`, `focus-previous`, `submit:<id>`, `toggle:<id>`, `choice-next:<id>`, and `choice-previous:<id>`. `return`/`save` alias `submit`, and `quit`/`exit` alias `cancel`. `navigate:<id>` scrolls a control, box/layout, graph, code block, progress element, table, or button into view, focusing controls and buttons when possible; navigating to a scroll container's id resets that container's scroll offset to the top.

```xml
<buttons>
    <button id="cancel" action="cancel">cancel</button>
    <button id="save" action="submit" kind="primary">save</button>
</buttons>
```

## value contract

Submitted output is a JSON object containing `action`, `button`, `values`, and optional `button_id`, `button_action`, `menu_item`, and `hotkey` fields when a button, dropdown menu item, or hotkey triggered the outcome. String controls return strings; checkbox and switch return booleans; number and slider return numbers; radio and select return the selected option value; tables return the selected row value or `null` when no row is selected. Display elements do not appear in `values`.

Focused text controls styled with explicit `fg`/`bg` colors keep those colors instead of the theme focus highlight. When a filter input is focused, the linked radio's selected row keeps the focus highlight and arrow marker.

Initial values come from `value`/`checked`/`selected`. Reset restores `default` when provided, otherwise the original initial value. When a value is missing, ratl uses the control's initial value, then its default, then a type-specific empty value (`""`, `false`, `0`, or the first available choice).

```json
{
  "name": "Ada Lovelace",
  "notifications": true,
  "volume": 60,
  "mode": "normal"
}
```

Validation runs when the dialog submits. `required`, `min-length`, `max-length`, and `pattern` apply to strings; `min`, `max`, and `step` apply to numbers. Conditions use a control id, an optional `=value`, or a `!` prefix to invert the match.

## json dialog representation

JSON uses the same element model as `.ratml`. Each child has a `type`; nested elements use `children`. For example:

```json
{
  "title": "profile",
  "children": [
    {"type": "text", "id": "name", "label": "name", "value": "Ada Lovelace"},
    {"type": "checkbox", "id": "notifications", "label": "desktop notifications", "checked": true},
    {"type": "slider", "id": "volume", "min": 0, "max": 100, "value": 60},
    {"type": "radio", "id": "mode", "selected": 0, "options": [
      {"label": "normal", "value": "normal"},
      {"label": "safe", "value": "safe"}
    ]}
  ]
}
```

## keyboard and pointer

Tab and Shift+Tab move focus. Arrow keys change choices and values. Space toggles boolean controls. Enter activates the focused control or button. Esc closes an open menu, dropdown, or date popup, then cancels. Page Up and Page Down scroll the local scroll container containing the focused control or button, falling back to the global dialog viewport. Mouse clicks focus and activate controls; wheel scrolling over a scrollable layout or box moves only that container, leaving others fixed. `navigate:<id>` actions bring other elements into view and focus them when focusable. `ratl --schema` opens the full two-pane API reference (left table of contents and searchable symbol index, right documentation) built from the same `.ratml` format.

## development

Build offline with `cargo build --release --offline`. The project targets Rust 2024 and uses ratatui for terminal rendering.
