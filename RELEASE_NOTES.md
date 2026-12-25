# Releases

`$ ratl v1.0.0`

this release replaces the YAML dialog format with `.ratml`, an XML-based format for terminal layouts, controls, appearance, and actions.

features:
- `.ratml` files use nested elements and kebab-case attributes for dialogs, containers, controls, tables, graphs, themes, and button menus
- new controls include password, number, textarea, progress, switch, file, date, time, and color
- controls support defaults, descriptions, placeholders, and value constraints; fieldsets group related controls
- layouts support alignment, justification, wrapping, sizing, spacing, and visibility options
- button actions include reset, focus, focus-next, focus-previous, submit-by-id, and toggle-by-id
- `ratl --schema` opens a scrollable `.ratml` reference dialog
- `ratl FILE` loads `.ratml`; `ratl --json FILE` loads a JSON dialog; `--output-format json` selects JSON results
- results preserve JSON value types, including strings, booleans, numbers, arrays, objects, and null

fixes:
- reset restores control defaults and initial values
- the default dialog file is `ratl.ratml`

https://github.com/arozoid/ratl/compare/v0.6.2...v1.0.0
