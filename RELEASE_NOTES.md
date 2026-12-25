# Releases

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
