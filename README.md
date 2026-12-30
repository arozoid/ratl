# ratl

**declarative terminal interfaces, powered by ratatui.**

ratl renders interactive terminal dialogs from `.ratml` documents. `.ratml` is a lightweight XML-based interface format for defining layouts, controls, styling, validation, and actions.

interfaces can be written in `.ratml` or JSON, with support for keyboard and mouse interaction, nested layouts, local scrolling, and conditional behaviour.

## getting started

### installation

build from source:

```sh
cargo build --release --offline
```

### running a dialog

```sh
ratl dialog.ratml
```

ratl also supports JSON documents:

```sh
ratl --json settings.json
```

without a file, ratl looks for `./ratl.ratml`. when standard input is piped, it reads JSON from stdin.

to validate a document without opening the interface:

```sh
ratl --validate dialog.ratml
```

to open the complete API reference:

```sh
ratl --schema
```

## a simple example

a `.ratml` document describes an interface through elements and their attributes.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<ratl title="settings" width="80%" padding="1">

    <label>network settings</label>

    <text id="hostname"
          label="hostname"
          placeholder="example.local"/>

    <number id="port"
            label="port"
            value="8080"
            min="1"
            max="65535"/>

    <checkbox id="notifications"
              label="desktop notifications"
              checked="true"/>

    <buttons>
        <button action="cancel">cancel</button>
        <button action="submit" kind="primary">save</button>
    </buttons>

</ratl>
```

elements can be nested to create more complex interfaces, with styling, layout, validation, and interaction defined directly in the document.

## interface structure

ratl provides several types of elements, each serving a different purpose.

### document

`<ratl>` is the root element. it contains the interface, including its theme, layout, controls, hotkeys, and optional footer.

common attributes include:

| attribute | description |
|---|---|
| `title` | dialog title |
| `width` | dialog width |
| `min-width` | minimum width |
| `max-width` | maximum width |
| `padding` | inner spacing |
| `gap` | spacing between elements |
| `fullscreen` | use the available terminal space |
| `border` | dialog border style |
| `scrollbar` | show scrollbars |
| `scroll-speed` | scrolling speed multiplier |
| `initial-focus` | initially focused element |
| `enter-submits` | allow Enter to submit |
| `buttons-align` | button alignment |

border styles include `rounded`, `plain`, `double`, `thick`, `dashed`, `triple`, `quadruple`, and `none`, among others.

### layout containers

containers organise elements and control how they are positioned.

| element | purpose |
|---|---|
| `<box>` | general-purpose container |
| `<fieldset>` | grouped content with an optional title |
| `<row>` | horizontal arrangement |
| `<column>` | vertical arrangement |
| `<grid>` | grid-based arrangement |
| `<layout>` | independently positioned terminal layout |

containers support attributes for sizing, alignment, spacing, borders, colours, visibility, and overflow.

layouts can be positioned directly on the terminal canvas using `x`, `y`, `width`, and `height`. multiple layouts can share the same canvas, allowing interfaces with independent panels and scrolling areas.

```xml
<ratl border="none">

    <layout id="sidebar"
            x="0" y="0"
            width="30%" height="100%"
            border="right">

        <label>navigation</label>

    </layout>

    <layout id="content"
            x="30%" y="0"
            width="70%" height="100%"
            padding="1">

        <label>content</label>

    </layout>

</ratl>
```

`overflow` supports `visible`, `clip`, and `scroll`. scrollable containers require an `id` and maintain their own scroll position.

### footers

`<footer>` pins content to the top or bottom of the terminal.

```xml
<footer position="bottom"
        alignment="center"
        separator="true">

    <label dim="true">esc cancels</label>

</footer>
```

footers can contain labels and buttons and remain outside the main dialog card.

## controls

ratl includes several types of interactive controls.

### text input

| element | returned value | purpose |
|---|---|---|
| `<text>` | string | single-line text input |
| `<password>` | string | masked text input |
| `<textarea>` | string | multiline text input |
| `<file>` | string | filesystem path input |

common attributes include `id`, `label`, `value`, `default`, `placeholder`, `description`, `required`, `readonly`, `disabled`, `min-length`, `max-length`, and `pattern`.

### numeric input

| element | returned value | purpose |
|---|---|---|
| `<number>` | number | numeric input |
| `<slider>` | number | adjustable range |

both support `min`, `max`, `step`, `value`, and `default`.

### boolean input

| element | returned value | purpose |
|---|---|---|
| `<checkbox>` | boolean | checkbox |
| `<switch>` | boolean | compact toggle |

both support `checked`, `default`, `label`, `description`, and conditional attributes.

### selection

| element | returned value | purpose |
|---|---|---|
| `<radio>` | string | option selection |
| `<select>` | string | dropdown or option list |

options are defined using `<option>` elements:

```xml
<select id="theme"
        label="theme"
        selected="0"
        search="contains"
        dropdown="true">

    <option value="catppuccin">catppuccin</option>
    <option value="nord">nord</option>

</select>
```

selection controls support keyboard navigation, optional filtering, and custom option values.

### formatted input

| element | returned value | purpose |
|---|---|---|
| `<date>` | string | calendar input (`YYYY-MM-DD`) |
| `<time>` | string | time input (`HH:MM` or `HH:MM:SS`) |
| `<color>` | string | hexadecimal colour input |

### tables

`<table>` displays aligned data and optionally allows row selection.

```xml
<table id="devices"
       headers="name|state"
       height="4">

    <row value="wifi">
        <cell>wifi</cell>
        <cell>on</cell>
    </row>

    <row value="bluetooth">
        <cell>bluetooth</cell>
        <cell>off</cell>
    </row>

</table>
```

tables are interactive by default. set `interactive="false"` to display data without selection or focus.

### display elements

these elements display information without accepting input.

| element | purpose |
|---|---|
| `<label>` | text |
| `<separator>` | visual separator |
| `<spacer>` | empty space |
| `<image>` | terminal image |
| `<progress>` | progress indicator |
| `<code>` | wrapped code text with optional copying |

## styling

ratl supports styling through element attributes and document themes.

common style attributes include:

- `fg` and `bg` for foreground and background colours.
- `bold` and `italic` for text emphasis.
- `underlined` for underlined text.
- `dim` for subdued text.
- `border-color` and `border-style` for container borders.

colours can use named theme values or hexadecimal colours.

inline colour markup is also supported inside labels, buttons, choice options, headers, and table cells.

```xml
<label>
    &lt;color fg="#6aa84f" bold&gt;connected&lt;/color&gt;
</label>
```

available inline attributes include `fg`, `bg`, `bold`, `italic`, `underline`, `dim`, and `highlight`.

## interaction

ratl supports both keyboard and pointer interaction.

| input | behaviour |
|---|---|
| `tab` | next control |
| `shift+tab` | previous control |
| `enter` | activate focused control |
| `space` | toggle boolean controls |
| arrow keys | navigate choices and values |
| `esc` | close popup or cancel |
| `page up/down` | scroll the active container |

mouse clicks can focus and activate controls, while wheel scrolling works with individual scrollable containers.

scrolling is animated and supports acceleration for repeated input. the root `scroll-speed` attribute controls the overall speed.

### hotkeys

global shortcuts can be defined using `<hotkeys>` and `<hotkey>`.

```xml
<hotkeys>

    <hotkey key="ctrl+s" action="return"/>
    <hotkey key="ctrl+r" action="reset"/>
    <hotkey key="f2" action="focus" id="username"/>

</hotkeys>
```

available actions include:

- `submit`, `return`, and `save`
- `cancel`, `quit`, and `exit`
- `reset`
- `focus`
- `scroll`
- `move`
- `navigate`
- `focus-next` and `focus-previous`
- `choice-next` and `choice-previous`

actions can target specific elements using the `id` attribute.

## validation and conditions

controls can define validation rules directly in their attributes.

string controls support:

- `required`
- `min-length`
- `max-length`
- `pattern`

numeric controls support:

- `min`
- `max`
- `step`

conditional attributes allow controls and elements to respond to other values:

- `visible-when`
- `enabled-when`
- `required-when`

conditions can reference another control by its `id`, compare against a value, or invert a match using `!`.

## filtering and search

ratl supports filtering for both containers and individual controls.

containers can use:

```xml
<fieldset id="network"
          title="network"
          search="contains">
    ...
</fieldset>
```

`search` supports `contains` and `fuzzy` matching.

inputs can also filter another element using `filter`:

```xml
<text id="search"
      label="search"
      filter="applications"
      filter-mode="fuzzy"/>
```

filtering supports choice options, table rows, text lines, and container children. arrow keys can be used to navigate filtered choice lists.

## actions and submission

buttons define what happens when an interface is submitted or an action is triggered.

```xml
<button action="cancel">cancel</button>
<button action="submit" kind="primary">save</button>
```

additional actions can target other controls, including resetting values, changing focus, navigating to elements, and moving through choices.

buttons also support dropdown menus containing `<item>` elements.

## output

when a dialog is submitted, ratl returns a JSON object containing the action, button information, and control values.

for example:

```json
{
    "action": "submit",
    "button": "save",
    "values": {
        "hostname": "example.local",
        "port": 8080,
        "notifications": true
    }
}
```

values retain their respective JSON types:

| control | JSON type |
|---|---|
| text, password, textarea, file | string |
| date, time, color | string |
| number, slider | number |
| checkbox, switch | boolean |
| radio, select | string |
| table | selected row value or null |

display elements do not appear in the returned values.

initial values can be set with `value`, `checked`, or `selected`. resetting a control restores its `default` value when provided, otherwise its original initial value.

## JSON documents

ratl also accepts JSON as an alternative to `.ratml`.

each element uses a `type` field, with nested elements defined through `children`.

```json
{
    "title": "profile",
    "children": [
        {
            "type": "text",
            "id": "name",
            "label": "name",
            "value": "Ada Lovelace"
        },
        {
            "type": "checkbox",
            "id": "notifications",
            "label": "desktop notifications",
            "checked": true
        },
        {
            "type": "slider",
            "id": "volume",
            "min": 0,
            "max": 100,
            "value": 60
        }
    ]
}
```

both formats use the same underlying element model and support the same interface functionality.

## API reference

the complete element and attribute reference is available directly inside ratl:

```sh
ratl --schema
```

the reference is built using ratl itself and includes a searchable symbol index, navigation, and detailed element documentation.

a static version is also available in [`reference.ratml`](reference.ratml).

## development

ratl is written in rust and uses ratatui for terminal rendering.

build the project offline:

```sh
cargo build --release --offline
```

the project targets rust 2024.
