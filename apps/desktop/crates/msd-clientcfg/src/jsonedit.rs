//! Minimal JSON / JSONC editor that touches only one member.
//!
//! The file is parsed with span tracking; an edit splices text at those spans, so every other
//! byte of the user's file (key order, spacing, comments in JSONC) stays exactly as it was.
//! After an edit the result is parsed again and compared with the original, minus our key.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError(pub String);

#[derive(Debug, Clone)]
struct Member {
    key: String,
    /// Byte offset where the key's opening quote starts.
    start: usize,
    value: Node,
}

#[derive(Debug, Clone)]
enum Kind {
    Object(Vec<Member>),
    Other,
}

#[derive(Debug, Clone)]
struct Node {
    start: usize,
    end: usize,
    kind: Kind,
    value: Value,
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    comments: bool,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn error<T>(&self, message: &str) -> Result<T, ParseError> {
        let line = self.text[..self.pos.min(self.text.len())]
            .matches('\n')
            .count()
            + 1;
        Err(ParseError(format!("{message} (line {line})")))
    }

    fn skip_ws(&mut self) -> Result<(), ParseError> {
        loop {
            while self.pos < self.bytes.len()
                && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
            {
                self.pos += 1;
            }
            if self.comments && self.bytes[self.pos..].starts_with(b"//") {
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            if self.comments && self.bytes[self.pos..].starts_with(b"/*") {
                match self.text[self.pos + 2..].find("*/") {
                    Some(end) => self.pos += 2 + end + 2,
                    None => return self.error("Unclosed comment"),
                }
                continue;
            }
            if !self.comments
                && (self.bytes[self.pos..].starts_with(b"//")
                    || self.bytes[self.pos..].starts_with(b"/*"))
            {
                return self.error("Comments are not allowed in this file");
            }
            return Ok(());
        }
    }

    fn value(&mut self) -> Result<Node, ParseError> {
        self.skip_ws()?;
        let start = self.pos;
        let Some(&byte) = self.bytes.get(self.pos) else {
            return self.error("Unexpected end of file");
        };
        match byte {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => {
                let text = self.string()?;
                Ok(Node {
                    start,
                    end: self.pos,
                    kind: Kind::Other,
                    value: Value::String(text),
                })
            }
            b't' | b'f' | b'n' => {
                for (word, value) in [
                    ("true", Value::Bool(true)),
                    ("false", Value::Bool(false)),
                    ("null", Value::Null),
                ] {
                    if self.text[self.pos..].starts_with(word) {
                        self.pos += word.len();
                        return Ok(Node {
                            start,
                            end: self.pos,
                            kind: Kind::Other,
                            value,
                        });
                    }
                }
                self.error("Unexpected word")
            }
            b'-' | b'0'..=b'9' => {
                while self.pos < self.bytes.len()
                    && matches!(
                        self.bytes[self.pos],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.pos += 1;
                }
                let raw = &self.text[start..self.pos];
                let value: Value = serde_json::from_str(raw)
                    .map_err(|_| ParseError(format!("Bad number {raw}")))?;
                Ok(Node {
                    start,
                    end: self.pos,
                    kind: Kind::Other,
                    value,
                })
            }
            _ => self.error("Unexpected character"),
        }
    }

    fn string(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'"' => {
                    self.pos += 1;
                    return serde_json::from_str::<String>(&self.text[start..self.pos])
                        .map_err(|_| ParseError("Bad string".into()));
                }
                b'\\' => self.pos += 2,
                0x00..=0x1f => return self.error("Control character in a string"),
                _ => self.pos += 1,
            }
        }
        self.error("Unclosed string")
    }

    fn enter(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > 128 {
            return self.error("Nesting is too deep");
        }
        Ok(())
    }

    fn object(&mut self) -> Result<Node, ParseError> {
        self.enter()?;
        let start = self.pos;
        self.pos += 1;
        let mut members = Vec::new();
        let mut map = Map::new();
        loop {
            self.skip_ws()?;
            match self.bytes.get(self.pos) {
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b'"') => {
                    let key_start = self.pos;
                    let key = self.string()?;
                    self.skip_ws()?;
                    if self.bytes.get(self.pos) != Some(&b':') {
                        return self.error("Expected ':'");
                    }
                    self.pos += 1;
                    let value = self.value()?;
                    if map.contains_key(&key) {
                        return self.error("Duplicate key");
                    }
                    map.insert(key.clone(), value.value.clone());
                    members.push(Member {
                        key,
                        start: key_start,
                        value,
                    });
                    self.skip_ws()?;
                    match self.bytes.get(self.pos) {
                        Some(b',') => {
                            self.pos += 1;
                            if !self.comments {
                                self.skip_ws()?;
                                if self.bytes.get(self.pos) == Some(&b'}') {
                                    return self.error("Trailing comma");
                                }
                            }
                        }
                        Some(b'}') => {}
                        _ => return self.error("Expected ',' or '}'"),
                    }
                }
                _ => return self.error("Expected a key"),
            }
        }
        self.depth -= 1;
        Ok(Node {
            start,
            end: self.pos,
            kind: Kind::Object(members),
            value: Value::Object(map),
        })
    }

    fn array(&mut self) -> Result<Node, ParseError> {
        self.enter()?;
        let start = self.pos;
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws()?;
            if self.bytes.get(self.pos) == Some(&b']') {
                self.pos += 1;
                break;
            }
            let item = self.value()?;
            items.push(item.value);
            self.skip_ws()?;
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                    if !self.comments {
                        self.skip_ws()?;
                        if self.bytes.get(self.pos) == Some(&b']') {
                            return self.error("Trailing comma");
                        }
                    }
                }
                Some(b']') => {}
                _ => return self.error("Expected ',' or ']'"),
            }
        }
        self.depth -= 1;
        Ok(Node {
            start,
            end: self.pos,
            kind: Kind::Other,
            value: Value::Array(items),
        })
    }
}

fn parse_root(text: &str, comments: bool) -> Result<Node, ParseError> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        comments,
        depth: 0,
    };
    let root = parser.value()?;
    parser.skip_ws()?;
    if parser.pos != text.len() {
        return parser.error("Extra text after the end");
    }
    if !matches!(root.kind, Kind::Object(_)) {
        return Err(ParseError("The file is not a JSON object".into()));
    }
    Ok(root)
}

/// Parses `text` (an object). `comments` allows `//`, `/* */` and trailing commas (JSONC).
pub fn parse(text: &str, comments: bool) -> Result<Value, ParseError> {
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    parse_root(text, comments).map(|root| root.value)
}

#[derive(Debug, Clone, Copy)]
struct Style<'a> {
    unit: &'a str,
    newline: &'a str,
}

fn line_indent(text: &str, offset: usize) -> &str {
    let line_start = text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let rest = &text[line_start..offset];
    let width = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    &rest[..width]
}

fn detect_style(text: &str, root: &Node) -> (String, &'static str) {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut unit = "  ".to_string();
    if let Kind::Object(members) = &root.kind {
        if let Some(first) = members.first() {
            let indent = line_indent(text, first.start);
            let base = line_indent(text, root.start);
            if text[root.start..first.start].contains('\n') && indent.len() > base.len() {
                unit = indent[base.len()..].to_string();
            }
        }
    }
    (unit, newline)
}

/// Pretty-prints `value` with `unit` indentation, starting at `base` indentation, keeping the
/// key order given by `order` for objects (other keys follow alphabetically).
fn pretty(value: &Value, style: Style, base: &str, order: &[&str]) -> String {
    match value {
        Value::Object(map) if !map.is_empty() => {
            let inner = format!("{base}{}", style.unit);
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by_key(|key| {
                (
                    order.iter().position(|o| o == key).unwrap_or(usize::MAX),
                    (*key).clone(),
                )
            });
            let parts: Vec<String> = keys
                .iter()
                .map(|key| {
                    format!(
                        "{inner}{}: {}",
                        Value::String((*key).clone()),
                        pretty(&map[key.as_str()], style, &inner, order)
                    )
                })
                .collect();
            format!(
                "{{{nl}{}{nl}{base}}}",
                parts.join(&format!(",{}", style.newline)),
                nl = style.newline
            )
        }
        Value::Array(items)
            if !items.is_empty() && items.iter().all(|i| !i.is_object() && !i.is_array()) =>
        {
            let parts: Vec<String> = items.iter().map(Value::to_string).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Array(items) if !items.is_empty() => {
            let inner = format!("{base}{}", style.unit);
            let parts: Vec<String> = items
                .iter()
                .map(|item| format!("{inner}{}", pretty(item, style, &inner, order)))
                .collect();
            format!(
                "[{nl}{}{nl}{base}]",
                parts.join(&format!(",{}", style.newline)),
                nl = style.newline
            )
        }
        other => other.to_string(),
    }
}

fn find<'n>(members: &'n [Member], key: &str) -> Option<&'n Member> {
    members.iter().find(|m| m.key == key)
}

/// Sets `parents[..] / key` to `value`, creating missing parent objects. Returns the new text.
/// Errors when the file does not parse or a parent exists but is not an object.
pub fn set_member(
    text: &str,
    comments: bool,
    parents: &[&str],
    key: &str,
    value: &Value,
    order: &[&str],
) -> Result<String, ParseError> {
    let source = if text.trim().is_empty() { "{}" } else { text };
    let root = parse_root(source, comments)?;
    let (unit, newline) = detect_style(source, &root);
    let style = Style {
        unit: &unit,
        newline,
    };

    // Walk down the existing parents.
    let mut node = &root;
    let mut depth = 0;
    while depth < parents.len() {
        let Kind::Object(members) = &node.kind else {
            unreachable!()
        };
        match find(members, parents[depth]) {
            Some(member) => {
                if !matches!(member.value.kind, Kind::Object(_)) {
                    return Err(ParseError(format!(
                        "\"{}\" is not an object",
                        parents[depth]
                    )));
                }
                node = &member.value;
                depth += 1;
            }
            None => break,
        }
    }
    // Build what goes into `node`: either our member, or the missing parents around it.
    let mut new_value = value.clone();
    let mut new_key = key.to_string();
    for parent in parents[depth..].iter().rev() {
        let mut wrapper = Map::new();
        wrapper.insert(new_key, new_value);
        new_value = Value::Object(wrapper);
        new_key = parent.to_string();
    }
    let Kind::Object(members) = &node.kind else {
        unreachable!()
    };
    let member_indent = match members.first() {
        Some(first) if source[node.start..first.start].contains('\n') => {
            line_indent(source, first.start).to_string()
        }
        _ => format!("{}{}", line_indent(source, node.start), unit),
    };
    let mut out = String::with_capacity(source.len() + 256);
    if depth == parents.len() {
        if let Some(existing) = find(members, key) {
            out.push_str(&source[..existing.value.start]);
            out.push_str(&pretty(&new_value, style, &member_indent, order));
            out.push_str(&source[existing.value.end..]);
            return finish(out, text, comments, parents, key);
        }
    }
    let member_text = format!(
        "{}: {}",
        Value::String(new_key.clone()),
        pretty(&new_value, style, &member_indent, order)
    );
    match members.last() {
        Some(last) => {
            out.push_str(&source[..last.value.end]);
            out.push(',');
            out.push_str(newline);
            out.push_str(&member_indent);
            out.push_str(&member_text);
            out.push_str(&source[last.value.end..]);
        }
        None => {
            let closing_indent = line_indent(source, node.start);
            out.push_str(&source[..node.start + 1]);
            out.push_str(newline);
            out.push_str(&member_indent);
            out.push_str(&member_text);
            out.push_str(newline);
            out.push_str(closing_indent);
            out.push_str(&source[node.end - 1..]);
        }
    }
    if text.trim().is_empty() {
        out.push_str(newline);
    }
    finish(out, text, comments, parents, key)
}

/// Removes `parents[..] / key`. Returns `Ok(None)` when it is not there.
pub fn remove_member(
    text: &str,
    comments: bool,
    parents: &[&str],
    key: &str,
) -> Result<Option<String>, ParseError> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let root = parse_root(text, comments)?;
    let mut node = &root;
    for parent in parents {
        let Kind::Object(members) = &node.kind else {
            return Ok(None);
        };
        match find(members, parent) {
            Some(member) if matches!(member.value.kind, Kind::Object(_)) => node = &member.value,
            _ => return Ok(None),
        }
    }
    let Kind::Object(members) = &node.kind else {
        return Ok(None);
    };
    let Some(index) = members.iter().position(|m| m.key == key) else {
        return Ok(None);
    };
    let member = &members[index];
    let (from, to) = if index > 0 {
        (members[index - 1].value.end, member.value.end)
    } else if let Some(next) = members.get(1) {
        (member.start, next.start)
    } else {
        (node.start + 1, node.end - 1)
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..from]);
    out.push_str(&text[to..]);
    // A lone member removed from a JSONC object may leave a trailing comma; that is valid JSONC.
    finish(out, text, comments, parents, key).map(Some)
}

/// Re-parses the edited text and checks that nothing but our key changed.
fn finish(
    out: String,
    original: &str,
    comments: bool,
    parents: &[&str],
    key: &str,
) -> Result<String, ParseError> {
    let before = parse(original, comments)?;
    let after = parse(&out, comments)
        .map_err(|e| ParseError(format!("The edit did not produce valid JSON: {}", e.0)))?;
    if strip(before, parents, key) != strip(after, parents, key) {
        return Err(ParseError(
            "The edit changed more than the MuteScroll entry".into(),
        ));
    }
    Ok(out)
}

/// Removes our key (and parents left empty by it) so the rest can be compared.
fn strip(mut value: Value, parents: &[&str], key: &str) -> Value {
    fn walk(value: &mut Value, parents: &[&str], key: &str) {
        let Some(map) = value.as_object_mut() else {
            return;
        };
        match parents.split_first() {
            None => {
                map.remove(key);
            }
            Some((first, rest)) => {
                if let Some(child) = map.get_mut(*first) {
                    walk(child, rest, key);
                    if child.as_object().is_some_and(Map::is_empty) {
                        map.remove(*first);
                    }
                }
            }
        }
    }
    walk(&mut value, parents, key);
    value
}

/// Value at `parents / key`, if any.
pub fn get_member<'v>(root: &'v Value, parents: &[&str], key: &str) -> Option<&'v Value> {
    let mut node = root;
    for parent in parents {
        node = node.get(*parent)?;
    }
    node.get(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ORDER: &[&str] = &["type", "command", "args"];

    fn entry() -> Value {
        json!({"type": "stdio", "command": "C:\\bin\\m.exe", "args": ["stdio", "--managed-by=mutescroll-desktop"]})
    }

    #[test]
    fn inserts_into_an_existing_object_keeping_everything_else() {
        let text = "{\n    \"zeta\": 1,\n    \"mcpServers\": {\n        \"other\": {\"command\": \"x\"}\n    },\n    \"alpha\": [1, 2]\n}\n";
        let out = set_member(
            text,
            false,
            &["mcpServers"],
            "mutescroll-library",
            &entry(),
            ORDER,
        )
        .unwrap();
        assert!(out.starts_with("{\n    \"zeta\": 1,\n    \"mcpServers\": {\n        \"other\": {\"command\": \"x\"},\n        \"mutescroll-library\": {\n            \"type\": \"stdio\",\n            \"command\": \"C:\\\\bin\\\\m.exe\",\n            \"args\": [\"stdio\", \"--managed-by=mutescroll-desktop\"]\n        }\n    },\n    \"alpha\": [1, 2]\n}\n"), "{out}");
        let removed = remove_member(&out, false, &["mcpServers"], "mutescroll-library")
            .unwrap()
            .unwrap();
        assert_eq!(removed, text);
    }

    #[test]
    fn creates_missing_parents_and_handles_empty_files() {
        let out = set_member(
            "",
            false,
            &["mcpServers"],
            "mutescroll-library",
            &entry(),
            ORDER,
        )
        .unwrap();
        let value = parse(&out, false).unwrap();
        assert_eq!(value["mcpServers"]["mutescroll-library"]["type"], "stdio");
        let out = set_member("{}", false, &["servers"], "k", &json!(1), ORDER).unwrap();
        assert_eq!(out, "{\n  \"servers\": {\n    \"k\": 1\n  }\n}");
        let crlf = "{\r\n  \"a\": true\r\n}\r\n";
        let out = set_member(crlf, false, &["mcpServers"], "k", &json!({"x": 1}), ORDER).unwrap();
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
    }

    #[test]
    fn replaces_our_entry_in_place() {
        let text = "{\"mcpServers\": {\"mutescroll-library\": {\"command\": \"old\"}, \"b\": 2}}";
        let out = set_member(
            text,
            false,
            &["mcpServers"],
            "mutescroll-library",
            &json!({"command": "new"}),
            ORDER,
        )
        .unwrap();
        let value = parse(&out, false).unwrap();
        assert_eq!(value["mcpServers"]["mutescroll-library"]["command"], "new");
        assert_eq!(value["mcpServers"]["b"], 2);
        assert!(out.ends_with(", \"b\": 2}}"));
    }

    #[test]
    fn strict_mode_refuses_comments_and_jsonc_keeps_them() {
        let text = "{\n  // my servers\n  \"servers\": {\n    \"a\": {}, /* keep */\n  },\n}\n";
        assert!(parse(text, false).is_err());
        let out = set_member(
            text,
            true,
            &["servers"],
            "mutescroll-library",
            &json!({"type": "stdio"}),
            ORDER,
        )
        .unwrap();
        assert!(out.contains("// my servers"));
        assert!(out.contains("/* keep */"));
        assert_eq!(
            parse(&out, true).unwrap()["servers"]["mutescroll-library"]["type"],
            "stdio"
        );
        let back = remove_member(&out, true, &["servers"], "mutescroll-library")
            .unwrap()
            .unwrap();
        assert_eq!(parse(&back, true).unwrap(), parse(text, true).unwrap());
    }

    #[test]
    fn refuses_broken_or_odd_files() {
        assert!(set_member("{\"a\": ", false, &["x"], "k", &json!(1), ORDER).is_err());
        assert!(set_member("[1, 2]", false, &["x"], "k", &json!(1), ORDER).is_err());
        assert!(set_member(
            "{\"mcpServers\": []}",
            false,
            &["mcpServers"],
            "k",
            &json!(1),
            ORDER
        )
        .is_err());
        assert!(set_member("{\"a\": 1, \"a\": 2}", false, &["x"], "k", &json!(1), ORDER).is_err());
        assert!(set_member("{\"a\": 1,}", false, &["x"], "k", &json!(1), ORDER).is_err());
        assert_eq!(
            remove_member("{\"a\": 1}", false, &["mcpServers"], "k").unwrap(),
            None
        );
    }

    #[test]
    fn removing_the_only_or_first_member() {
        let only = "{\"mcpServers\": {\"mutescroll-library\": {}}}";
        assert_eq!(
            remove_member(only, false, &["mcpServers"], "mutescroll-library")
                .unwrap()
                .unwrap(),
            "{\"mcpServers\": {}}"
        );
        let first = "{\"mcpServers\": {\"mutescroll-library\": {}, \"b\": 1}}";
        assert_eq!(
            remove_member(first, false, &["mcpServers"], "mutescroll-library")
                .unwrap()
                .unwrap(),
            "{\"mcpServers\": {\"b\": 1}}"
        );
    }

    #[test]
    fn unicode_and_escapes_survive() {
        let text = "{\"name\": \"Ελληνικά \\u00e9 \\\"q\\\"\", \"mcpServers\": {}}";
        let out = set_member(text, false, &["mcpServers"], "k", &json!("v"), ORDER).unwrap();
        assert!(out.starts_with("{\"name\": \"Ελληνικά \\u00e9 \\\"q\\\"\", \"mcpServers\": {"));
    }
}
