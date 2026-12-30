//! .ratml XML parsing and conversion into ratl's validated dialog model.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Map, Number, Value};

use crate::model::Dialog;

#[derive(Debug, Default)]
struct Node {
    name: String,
    attrs: BTreeMap<String, String>,
    children: Vec<Node>,
    text: String,
}

pub fn parse_dialog(source: &str) -> Result<Dialog> {
    let root = parse_tree(source)?;
    if root.name != "ratl" {
        bail!(".ratml root element must be <ratl>");
    }
    let mut object = attrs_to_value(&root.attrs);
    let mut children = Vec::new();
    for child in &root.children {
        match child.name.as_str() {
            "theme" => {
                object.insert("theme".into(), parse_named_values(child, "color")?);
            }
            "symbols" => {
                object.insert("symbols".into(), parse_named_values(child, "symbol")?);
            }
            "buttons" => {
                let buttons = child
                    .children
                    .iter()
                    .filter(|node| node.name == "button")
                    .map(parse_button)
                    .collect::<Result<Vec<_>>>()?;
                object.insert("buttons".into(), Value::Array(buttons));
            }
            "hotkeys" => {
                let hotkeys = child
                    .children
                    .iter()
                    .filter(|node| node.name == "hotkey")
                    .map(|node| Ok(Value::Object(attrs_to_value(&node.attrs))))
                    .collect::<Result<Vec<_>>>()?;
                object.insert("hotkeys".into(), Value::Array(hotkeys));
            }
            _ => children.push(parse_element(child)?),
        }
    }
    object.insert("children".into(), Value::Array(children));
    let mut dialog: Dialog =
        serde_json::from_value(Value::Object(object)).context("invalid .ratml dialog")?;
    dialog.hoist_layout_buttons();
    Ok(dialog)
}

fn parse_tree(source: &str) -> Result<Node> {
    let mut reader = Reader::from_str(source);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<Node> = Vec::new();
    let mut root = None;
    loop {
        match reader.read_event().context("invalid .ratml XML")? {
            Event::Start(element) => {
                let mut node = Node {
                    name: xml_name(element.name().as_ref())?,
                    ..Node::default()
                };
                for attribute in element.attributes().with_checks(true) {
                    let attribute = attribute.context("invalid .ratml attribute")?;
                    let key = xml_name(attribute.key.as_ref())?;
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .context("invalid .ratml attribute value")?
                        .into_owned();
                    if node.attrs.insert(key.clone(), value).is_some() {
                        bail!("duplicate .ratml attribute {key:?}");
                    }
                }
                stack.push(node);
            }
            Event::Empty(element) => {
                let mut node = Node {
                    name: xml_name(element.name().as_ref())?,
                    ..Node::default()
                };
                for attribute in element.attributes().with_checks(true) {
                    let attribute = attribute.context("invalid .ratml attribute")?;
                    let key = xml_name(attribute.key.as_ref())?;
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .context("invalid .ratml attribute value")?
                        .into_owned();
                    if node.attrs.insert(key.clone(), value).is_some() {
                        bail!("duplicate .ratml attribute {key:?}");
                    }
                }
                attach_node(node, &mut stack, &mut root)?;
            }
            Event::Text(text) => {
                if let Some(node) = stack.last_mut() {
                    let decoded = text.xml_content(quick_xml::XmlVersion::Implicit1_0);
                    node.text.push_str(
                        quick_xml::escape::unescape(decoded.as_ref())
                            .context("invalid .ratml text escape")?
                            .as_ref(),
                    );
                } else if !text
                    .xml_content(quick_xml::XmlVersion::Implicit1_0)
                    .trim()
                    .is_empty()
                {
                    bail!("text outside the .ratml root element");
                }
            }
            Event::CData(text) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(
                        text.xml_content(quick_xml::XmlVersion::Implicit1_0)
                            .as_ref(),
                    );
                }
            }
            Event::End(_) => {
                let node = stack.pop().context("unexpected .ratml closing tag")?;
                attach_node(node, &mut stack, &mut root)?;
            }
            Event::DocType(_) => bail!(".ratml does not allow document type declarations"),
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        bail!("unclosed .ratml element <{}>", stack.last().unwrap().name);
    }
    root.context(".ratml document has no root element")
}

fn attach_node(node: Node, stack: &mut [Node], root: &mut Option<Node>) -> Result<()> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.replace(node).is_some() {
        bail!(".ratml document has more than one root element");
    }
    Ok(())
}

fn xml_name(name: &str) -> Result<String> {
    Ok(name.to_owned())
}

fn snake(name: &str) -> String {
    name.replace('-', "_")
}

fn scalar(key: &str, value: &str) -> Value {
    const BOOLS: &[&str] = &[
        "checked",
        "compact",
        "disabled",
        "password",
        "readonly",
        "required",
        "copy",
        "interactive",
        "wrap",
        "exit_on_enter",
        "start_unselected",
        "bold",
        "italic",
        "underlined",
        "dim",
        "fullscreen",
        "scrollbar",
        "enter_submits",
        "legend",
        "axes",
        "dropdown",
        "separator",
        "while_typing",
    ];
    const INTEGERS: &[&str] = &[
        "min_width",
        "max_width",
        "padding",
        "gap",
        "height",
        "flex",
        "columns",
        "column_gap",
        "row_gap",
        "row_height",
        "rows",
        "selected",
        "step",
        "min",
        "max",
        "max_length",
        "min_length",
        "max_items",
        "margin",
        "margin_top",
        "margin_right",
        "margin_bottom",
        "margin_left",
        "padding_top",
        "padding_right",
        "padding_bottom",
        "padding_left",
    ];
    let key = snake(key);
    if BOOLS.contains(&key.as_str()) {
        return match value {
            "" | "true" | "1" => Value::Bool(true),
            "false" | "0" => Value::Bool(false),
            _ => Value::String(value.to_owned()),
        };
    }
    if INTEGERS.contains(&key.as_str())
        && let Ok(number) = value.parse::<i64>()
    {
        return Value::Number(Number::from(number));
    }
    if matches!(key.as_str(), "scroll_speed")
        && let Ok(number) = value.parse::<f64>()
        && let Some(number) = Number::from_f64(number)
    {
        return Value::Number(number);
    }
    Value::String(value.to_owned())
}

fn attrs_to_value(attrs: &BTreeMap<String, String>) -> Map<String, Value> {
    attrs
        .iter()
        .map(|(key, value)| (snake(key), scalar(key, value)))
        .collect()
}

fn parse_named_values(node: &Node, child_name: &str) -> Result<Value> {
    let mut object = attrs_to_value(&node.attrs);
    for child in node
        .children
        .iter()
        .filter(|child| child.name == child_name)
    {
        let name = child
            .attrs
            .get("name")
            .context(format!("<{}> requires a name attribute", child.name))?;
        let value = child
            .attrs
            .get("value")
            .context(format!("<{}> requires a value attribute", child.name))?;
        object.insert(snake(name), Value::String(value.clone()));
    }
    Ok(Value::Object(object))
}

fn parse_button(node: &Node) -> Result<Value> {
    let mut object = attrs_to_value(&node.attrs);
    if let Some(code) = node.children.iter().find(|child| child.name == "code") {
        let parsed = parse_element(code)?;
        if let Some(text) = parsed.get("text") {
            object.insert("label".into(), text.clone());
        }
        if let Some(style) = parsed.get("style") {
            object.insert("label_style".into(), style.clone());
        }
    }
    if !node.text.trim().is_empty() {
        object.insert("label".into(), Value::String(compact_text(&node.text)));
    }
    if let Some(menu) = node.children.iter().find(|child| child.name == "menu") {
        let items = menu
            .children
            .iter()
            .filter(|child| child.name == "item")
            .map(parse_menu_item)
            .collect::<Result<Vec<_>>>()?;
        object.insert("menu".into(), Value::Array(items));
    }
    Ok(Value::Object(object))
}

fn parse_menu_item(node: &Node) -> Result<Value> {
    let mut object = attrs_to_value(&node.attrs);
    if !node.text.trim().is_empty() {
        object.insert("label".into(), Value::String(compact_text(&node.text)));
    }
    Ok(Value::Object(object))
}

fn parse_element(node: &Node) -> Result<Value> {
    let mut object = attrs_to_value(&node.attrs);
    // Promote search_* style attrs into a nested search_style object.
    let mut search_style = Map::new();
    for key in [
        "search_fg",
        "search_bg",
        "search_bold",
        "search_italic",
        "search_underlined",
        "search_dim",
    ] {
        if let Some(value) = object.remove(key) {
            let real = key.trim_start_matches("search_").to_string();
            search_style.insert(real, value);
        }
    }
    if !search_style.is_empty() {
        object.insert("search_style".into(), Value::Object(search_style));
    }
    let element_type = match node.name.as_str() {
        "password" | "textarea" | "file" | "date" | "time" | "color" => "text",
        "switch" => "checkbox",
        "fieldset" => "box",
        other => other,
    };
    object.insert("type".into(), Value::String(snake(element_type)));
    if matches!(
        node.name.as_str(),
        "password" | "textarea" | "file" | "date" | "time" | "color"
    ) {
        object.insert("kind".into(), Value::String(snake(&node.name)));
    }
    if matches!(node.name.as_str(), "file" | "date" | "time" | "color")
        && !object.contains_key("placeholder")
    {
        let placeholder = match node.name.as_str() {
            "file" => "Path",
            "date" => "YYYY-MM-DD",
            "time" => "HH:MM",
            "color" => "#RRGGBB",
            _ => unreachable!(),
        };
        object.insert("placeholder".into(), Value::String(placeholder.into()));
    }
    if node.name == "password" {
        object.insert("password".into(), Value::Bool(true));
    }
    if node.name == "textarea" && !node.text.trim().is_empty() {
        object.insert("value".into(), Value::String(compact_text(&node.text)));
    }
    if node.name == "switch" {
        object.insert("compact".into(), Value::Bool(true));
    }
    if node.name == "fieldset" && !object.contains_key("direction") {
        object.insert("direction".into(), Value::String("column".into()));
    }

    if node.name == "number" {
        for key in ["value", "default"] {
            if let Some(Value::String(value)) = object.get(key)
                && let Ok(number) = value.parse::<i64>()
            {
                object.insert(key.to_owned(), Value::Number(Number::from(number)));
            }
        }
    }
    if matches!(node.name.as_str(), "radio" | "select" | "table")
        && let Some(Value::String(value)) = object.get("default")
        && let Ok(index) = value.parse::<usize>()
    {
        object.insert("default".into(), Value::Number(Number::from(index as u64)));
    }
    if node.name == "slider"
        && let Some(Value::String(value)) = object.get("default")
        && let Ok(number) = value.parse::<i64>()
    {
        object.insert("default".into(), Value::Number(Number::from(number)));
    }
    if matches!(node.name.as_str(), "checkbox" | "switch") {
        for key in ["checked", "default"] {
            if let Some(Value::String(value)) = object.get(key) {
                match value.as_str() {
                    "true" | "1" => {
                        object.insert(key.to_owned(), Value::Bool(true));
                    }
                    "false" | "0" => {
                        object.insert(key.to_owned(), Value::Bool(false));
                    }
                    _ => {}
                }
            }
        }
    }
    if node.name == "progress" {
        for key in ["value", "max"] {
            if let Some(Value::String(value)) = object.get(key)
                && let Ok(number) = value.parse::<f64>()
                && let Some(number) = Number::from_f64(number)
            {
                object.insert(key.to_owned(), Value::Number(number));
            }
        }
    }

    let mut style = Map::new();
    for name in ["fg", "bg", "bold", "italic", "underlined", "dim"] {
        if let Some(value) = object.remove(name) {
            style.insert(name.to_owned(), value);
        }
    }
    // Layouts and boxes have a dedicated `background` field that overrides
    // `style.bg`. Other elements only have the nested style, so promote a
    // top-level background attribute into `style.bg` for them.
    if !matches!(node.name.as_str(), "layout" | "box" | "fieldset")
        && let Some(value) = object.remove("background")
    {
        if style.contains_key("bg") {
            bail!("conflicting bg and background attributes");
        }
        style.insert("bg".into(), value);
    }
    if !style.is_empty() {
        object.insert("style".into(), Value::Object(style));
    }

    match node.name.as_str() {
        "code" => {
            let text = node.text.trim_matches('\n').trim_matches('\r');
            object.insert("text".into(), Value::String(text.to_owned()));
        }
        "label" => {
            if !node.text.trim().is_empty() {
                object.insert("text".into(), Value::String(compact_text(&node.text)));
            }
        }
        "radio" | "select" => {
            object.insert(
                "options".into(),
                Value::Array(
                    node.children
                        .iter()
                        .filter(|child| child.name == "option")
                        .map(parse_option)
                        .collect(),
                ),
            );
        }
        "box" | "fieldset" | "row" | "column" | "grid" => {
            object.insert(
                "children".into(),
                Value::Array(
                    node.children
                        .iter()
                        .map(parse_element)
                        .collect::<Result<Vec<_>>>()?,
                ),
            );
        }
        "footer" => {
            let mut children = Vec::new();
            let mut buttons = Vec::new();
            for child in &node.children {
                if child.name == "buttons" {
                    buttons.extend(
                        child
                            .children
                            .iter()
                            .filter(|item| item.name == "button")
                            .map(parse_button)
                            .collect::<Result<Vec<_>>>()?,
                    );
                } else if child.name == "button" {
                    buttons.push(parse_button(child)?);
                } else {
                    children.push(parse_element(child)?);
                }
            }
            object.insert("children".into(), Value::Array(children));
            object.insert("buttons".into(), Value::Array(buttons));
        }
        "layout" => {
            let mut children = Vec::new();
            let mut buttons = Vec::new();
            for child in &node.children {
                if child.name == "buttons" {
                    buttons.extend(
                        child
                            .children
                            .iter()
                            .filter(|item| item.name == "button")
                            .map(parse_button)
                            .collect::<Result<Vec<_>>>()?,
                    );
                } else if child.name == "button" {
                    buttons.push(parse_button(child)?);
                } else {
                    children.push(parse_element(child)?);
                }
            }
            object.insert("children".into(), Value::Array(children));
            object.insert("buttons".into(), Value::Array(buttons));
        }
        "table" => {
            parse_table_children(node, &mut object)?;
            if let Some(Value::String(value)) = object.get("align") {
                let alignments = value
                    .split('|')
                    .map(|entry| Value::String(entry.trim().to_owned()))
                    .collect();
                object.insert("align".into(), Value::Array(alignments));
            }
            for property in ["margin", "padding"] {
                let mut sides = Map::new();
                for side in ["top", "right", "bottom", "left"] {
                    let key = format!("{property}_{side}");
                    if let Some(value) = object.remove(&key) {
                        sides.insert(side.to_owned(), value);
                    }
                }
                if !sides.is_empty() {
                    object.insert(property.to_owned(), Value::Object(sides));
                }
            }
        }
        "shape-graph" | "shape_graph" => {
            object.insert("items".into(), parse_specs(node, "item")?);
        }
        "bar-graph" | "bar_graph" => {
            object.insert("bars".into(), parse_specs(node, "bar")?);
        }
        "line-graph" | "line_graph" => {
            object.insert("series".into(), parse_specs(node, "series")?);
        }
        _ if !node.children.is_empty() => {
            bail!("element <{}> does not accept child elements", node.name);
        }
        _ => {}
    }
    if node.name == "slider"
        && let Some(Value::String(value)) = object.get("value")
        && let Ok(number) = value.parse::<i64>()
    {
        object.insert("value".into(), Value::Number(Number::from(number)));
    }
    if node.name == "bar-graph"
        && let Some(Value::String(value)) = object.get("max")
        && let Ok(number) = value.parse::<f64>()
        && let Some(number) = Number::from_f64(number)
    {
        object.insert("max".into(), Value::Number(number));
    }
    if node.name == "line-graph" {
        for key in ["y_min", "y_max"] {
            if let Some(Value::String(value)) = object.get(key)
                && let Ok(number) = value.parse::<f64>()
                && let Some(number) = Number::from_f64(number)
            {
                object.insert(key.to_owned(), Value::Number(number));
            }
        }
    }
    Ok(Value::Object(object))
}

fn parse_option(node: &Node) -> Value {
    let label = node
        .attrs
        .get("label")
        .cloned()
        .unwrap_or_else(|| compact_text(&node.text));
    match node.attrs.get("value") {
        Some(value) => serde_json::json!({"label":label,"value":value}),
        None => Value::String(label),
    }
}

fn parse_specs(node: &Node, expected: &str) -> Result<Value> {
    Ok(Value::Array(
        node.children
            .iter()
            .filter(|child| child.name == expected)
            .map(parse_spec)
            .collect::<Result<Vec<_>>>()?,
    ))
}

fn parse_spec(node: &Node) -> Result<Value> {
    let mut object: Map<String, Value> = node
        .attrs
        .iter()
        .map(|(key, value)| {
            let key = snake(key);
            let parsed = if [
                "size", "x", "y", "width", "height", "y_min", "y_max", "value", "max",
            ]
            .contains(&key.as_str())
            {
                value
                    .parse::<f64>()
                    .ok()
                    .and_then(Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(value.clone()))
            } else {
                scalar(&key, value)
            };
            (key, parsed)
        })
        .collect();
    if !node.text.trim().is_empty() {
        object.insert("text".into(), Value::String(compact_text(&node.text)));
    }
    for child in &node.children {
        if child.name == "point" {
            let point = child
                .attrs
                .get("value")
                .cloned()
                .unwrap_or_else(|| child.text.clone());
            let number = compact_text(&point)
                .parse::<f64>()
                .context("line graph point must be a number")?;
            let point = Number::from_f64(number).context("line graph point must be finite")?;
            match object.get_mut("points") {
                Some(Value::Array(points)) => points.push(Value::Number(point)),
                Some(existing) => {
                    *existing = Value::Array(vec![existing.clone(), Value::Number(point)])
                }
                None => {
                    object.insert("points".into(), Value::Array(vec![Value::Number(point)]));
                }
            }
            continue;
        }
        let name = snake(&child.name);
        let value = if child.children.is_empty() && child.attrs.is_empty() {
            Value::String(compact_text(&child.text))
        } else {
            parse_spec(child)?
        };
        match object.get_mut(&name) {
            Some(Value::Array(items)) => items.push(value),
            Some(existing) => *existing = Value::Array(vec![existing.clone(), value]),
            None => {
                object.insert(name, value);
            }
        }
    }
    Ok(Value::Object(object))
}

fn parse_table_children(node: &Node, object: &mut Map<String, Value>) -> Result<()> {
    let mut headers: Vec<Value> = node
        .children
        .iter()
        .filter(|child| child.name == "header")
        .map(|child| Value::String(compact_text(&child.text)))
        .collect();
    if headers.is_empty()
        && let Some(Value::String(attribute)) = object.get("headers")
    {
        headers = attribute
            .split('|')
            .map(|header| Value::String(header.trim().to_owned()))
            .collect();
    }
    if !headers.is_empty() {
        object.insert("headers".into(), Value::Array(headers));
    }
    let mut rows = Vec::new();
    for row in node.children.iter().filter(|child| child.name == "row") {
        let cells: Vec<Value> = row
            .children
            .iter()
            .filter(|child| child.name == "cell")
            .map(|child| Value::String(compact_text(&child.text)))
            .collect();
        let mut row_object = Map::new();
        row_object.insert("cells".into(), Value::Array(cells));
        if let Some(value) = row.attrs.get("value") {
            row_object.insert("value".into(), Value::String(value.clone()));
        }
        rows.push(Value::Object(row_object));
    }
    object.insert("rows".into(), Value::Array(rows));
    Ok(())
}

fn compact_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
