# Releases

`$ ratl v1.8.0`

this release adds layout and box styling controls, navigation actions, independent container scrolling, and a full two-pane `--schema` API reference.

features:
- layouts and boxes accept `borders` (explicit side selection), `border-style` (independent glyph style), `border-color` / JSON alias `border_fg`, and `background` (panel fill inherited by descendants and applied to borders and titles)
- new `navigate:<id>` button and hotkey action scrolls a control, box, layout, graph, code block, progress element, table, or button into view and focuses it when focusable; JSON accepts `{"navigate": "<id>"}`
- `overflow="scroll"` on a layout or box with an `id` scrolls that container independently while other layouts and boxes stay fixed; wheel scrolling and Page Up/Page Down respect local scroll containers
- layouts support `buttons-direction="row"` / `"column"` for arranging inline buttons, and explicit percentage heights resolve against the canvas height remaining after pinned footers
- `ratl --schema` now opens a comprehensive, source-verified API reference in two independent scroll layouts: a left table of contents with a searchable symbol index and a larger right documentation pane with cross-links, copyable code examples, field tables, and anchors

fixes:
- searchable boxes show all children when the search query is empty or whitespace-only
- graph and panel renderers respect configured background colors instead of falling back to the theme background

schema:
- regenerated `schema.json` with 61 definitions covering new layout/box styling fields, navigation actions, container scrolling, button direction, dimension/spacing constraints, and schema defaults
- tightened schema validation for non-blank required ids and labels, mutually exclusive `bg`/`background` and `border_color`/`border_fg`, scrollable/searchable id requirements, and runtime-permissive action/option objects

https://github.com/arozoid/ratl/compare/v1.7.0...v1.8.0

`$ ratl v1.7.0`

this release adds explicit button outcome fields and toggles open button dropdowns on repeated clicks.

features:
- outcomes triggered by a button or dropdown menu item include `button_id`, `button_action`, and (for menu items) `menu_item`, alongside the existing `action`, `button`, `hotkey`, and `values` fields
- clicking a button whose dropdown menu is already open toggles that dropdown closed instead of reopening it

https://github.com/arozoid/ratl/compare/v1.6.0...v1.7.0

`$ ratl v1.6.0`

this release adds inline `<color>` text markup and centers cards and layouts on the full terminal canvas.

features:
- inline `<color ...>text</color>` markup supports `fg`/`color`, `bg`/`background`, `bold`/`b`, `italic`/`i`, `underline`/`u`, `dim`, and `highlight`/`reverse` (reversed video or background color) in labels, radio/select options, checkboxes, buttons, headers, and table cells
- focused/selected choice rows strip markup so focus styling stays readable, and text filtering ignores markup tags
- literal markup can be escaped with `\<color` and `\</color>`; malformed or unmatched tags stay literal
- centered dialog cards and boundless `<layout align="center" justify="center">` panels center against the full terminal dimensions while staying clear of pinned footers

https://github.com/arozoid/ratl/compare/v1.5.1...v1.6.0

`$ ratl v1.5.1`

this release fixes plain `f` hotkeys.

fixes:
- single-letter `f` hotkeys parse as the `f` character key instead of a malformed function key, so dialogs can bind `f` alongside `f1`–`f12`

https://github.com/arozoid/ratl/compare/v1.5.0...v1.5.1

`$ ratl v1.5.0`

this release adds dashed and multi-dash border styles, pins top-level footers outside the dialog card, and resets filtered choices on every query edit.

features:
- new border styles: `square`/`plain`, `curved`/`rounded`, `double`, `thick`, `dashed`, `curved_dashed`, `triple`, `quadruple`, `heavy_dashed`, `heavy_triple`, and `heavy_quadruple`
- top-level `<footer>` elements are pinned to the terminal edge outside centered cards, not only in boundless layouts
- editing a connected filter input resets its choice list to the first visible match even when the visible order is unchanged

https://github.com/arozoid/ratl/compare/v1.4.0...v1.5.0

`$ ratl v1.4.0`

this release adds while-typing hotkeys, reports which hotkey triggered an outcome, and keeps explicitly styled inputs unhighlighted when focused.

features:
- `<hotkey while-typing="true">` (JSON `while_typing`) lets plain-character hotkeys fire while a text control is focused; plain-letter bindings are still ignored while typing by default
- new `choice-next` and `choice-previous` actions (with an `id`) move a radio or select selection, including via hotkeys while a filter input stays focused
- submitted JSON includes `hotkey` when a configured hotkey triggered the outcome
- focused text inputs with explicit `fg`/`bg` styling keep their own colors and weight instead of the theme focus highlight, and the cursor uses the field background
- a radio linked to a focused filter input keeps the focus highlight and selected marker on its active row while focus stays in the input
- filtering a choice list resets its selection to the first visible match, and wheel scrolling over a filtered list keeps focus in the input

https://github.com/arozoid/ratl/compare/v1.3.3...v1.4.0

`$ ratl v1.3.3`

this release adds configurable dialog borders and hotkeys, boundless layouts, and refined dropdown selects.

features:
- `select` dropdowns (`dropdown="true"`) start collapsed and toggle with clicks or Esc; the search input is merged into the collapsed field and typing opens the popup
- empty dropdown filters show all options up to `max-items`
- `<hotkeys>` / `<hotkey>` configure global key combos such as `ctrl+s`, `ctrl+r`, `esc`, `enter`, `f2`, and `shift+tab` for quit, return, reset, focus, scroll, and move actions
- `<ratl border="rounded|plain|double|thick|left|none">` customizes the dialog frame; `none` removes the bounding box
- new `<layout>` elements draw boundless positioned panels directly on the terminal canvas, with percentages, alignment, justification, and inline buttons; multiple layouts are supported
- new `<footer position="bottom" alignment="center" separator="true">` pins labels or buttons to a terminal edge with an optional separator
- `ratl --schema` uses a boundless multi-layout reference with more available space

fixes:
- an empty filtered radio list reserves a row and shows `(no options)`
- empty filtered lists record an empty option order so submitting returns no value

https://github.com/arozoid/ratl/compare/v1.3.2...v1.3.3

`$ ratl v1.3.2`

this release prevents submitting hidden choices when a filter has no matches.

fixes:
- submitting an empty filtered choice list returns an empty value instead of a stale selection

https://github.com/arozoid/ratl/compare/v1.3.1...v1.3.2

`$ ratl v1.3.1`

this release polishes filtered choice submission and empty results.

fixes:
- submitting while a filter hides the selected option picks the first visible option
- filtered radio lists with no matches show `(no options)` instead of a blank area

https://github.com/arozoid/ratl/compare/v1.3.0...v1.3.1

`$ ratl v1.3.0`

this release adds focus-only dropdown selects, visible item limits, and connected filter inputs for searchable lists.

features:
- `select` supports `dropdown="true"` to show only a collapsed field until focused, then open the options as a modal popup
- `select` supports `max-items` to limit the number of visible option rows
- text inputs and textareas support `filter="id"` and `filter-mode` (`contains` or `fuzzy`) to filter a separate radio, checkbox, label, table, or container list as you type
- filtered inputs and lists keep independent styling, borders, and colors; arrow keys on the input move through filtered options

fixes:
- `select` inline search now actually filters its own option list

https://github.com/arozoid/ratl/compare/v1.2.0...v1.3.0

`$ ratl v1.2.0`

this release adds searchable dropdown selects, customizable search input styling, and release binaries.

features:
- `select` elements can show an inline filter with `search="contains"` or `search="fuzzy"`
- searchable boxes and searchable selects accept `search_style` / `search-*` styling attributes for the search input
- `--schema` loads the packaged `reference.ratml` file from installed locations
- GitHub releases include prebuilt binaries

fixes:
- `<code>` punctuation keeps the same background as surrounding code text

https://github.com/arozoid/ratl/compare/v1.1.0...v1.2.0

`$ ratl v1.1.0`

this release expands `.ratml` with compact date controls, code blocks, static tables, and a static api reference.

features:
- `<date>` opens its calendar from a compact dropdown field
- new `<code>` element wraps and scrolls text, colors punctuation with the muted theme color, and optionally copies to the clipboard
- code elements nested in buttons provide styled button labels
- tables support interactive row selection or static, noninteractive display
- `ratl --schema` and `README.md` use a lowercase data and api reference format

fixes:
- table column widths account for selection markers and spacing consistently
- queueing an rparted operation no longer opens a duplicate layout preview
- queued partition deletion resolves the target after earlier operations in the queue

https://github.com/arozoid/ratl/compare/v1.0.0...v1.1.0

`$ ratl v1.0.0`

this release replaces the YAML dialog format with `.ratml`, an XML-based format for terminal layouts, controls, appearance, and actions.

features:
- `.ratml` files use nested elements and kebab-case attributes for dialogs, containers, controls, tables, graphs, themes, and button menus
- new controls include password, number, textarea, progress, switch, file, date, time, and color
- date inputs have clickable calendars; time inputs use arrow-adjustable segments; color inputs show a preview swatch
- controls support separate initial/default values, readonly and disabled states, descriptions, placeholders, and validation
- conditional visibility, enabled state, and required rules support control values and negated conditions
- layouts support alignment, justification, wrapping, flex sizing, per-box scrolling, spacing, and visibility options
- button actions include reset, focus, focus-next, focus-previous, submit-by-id, and toggle-by-id
- `ratl --schema` opens a scrollable `.ratml` reference dialog
- `ratl FILE` loads `.ratml`; `ratl --json FILE` loads a JSON dialog; `--output-format json` selects JSON results
- output values use consistent JSON strings, booleans, numbers, and null for empty table selections

fixes:
- reset restores control defaults and initial values
- the default dialog file is `ratl.ratml`

https://github.com/arozoid/ratl/compare/v0.6.2...v1.0.0
