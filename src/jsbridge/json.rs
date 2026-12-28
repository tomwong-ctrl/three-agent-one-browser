// jsbridge/json.rs — DOM JSON (de)serialization for the bridge snapshots.
//
// Element: {"tag":"div","attrs":{"id":"x","class":"a b",...},"children":[...]}
// Text node: a plain JSON string.
//
// The serializer needs no external JSON writer and the parser is a small
// hand-rolled recursive-descent parser (object/array/string/number/true/
// false/null, \uXXXX escapes including surrogate pairs -> UTF-8). The pair is
// isomorphic with the project's `Document` model.

use crate::dom::{Attributes, Document, Element, Node};

pub fn serialize_document(doc: &Document) -> String {
    let mut out = String::new();
let mut hseq_counter: u32 = 1;
serialize_element(&doc.root, &mut out, &mut hseq_counter);
    out
}

fn serialize_element(element: &Element, out: &mut String, hseq: &mut u32) {
    out.push_str("{\"tag\":");
    serialize_json_string(&element.name, out);
    out.push_str(",\"attrs\":{");
out.push_str("\"__hseq\":");
out.push_str("\"");
out.push_str(&hseq.to_string());
out.push_str("\"");
let first_attr_sep = if element.attributes.to_serialized_pairs().is_empty() {
    ""
} else {
    ","
};
out.push_str(first_attr_sep);
*hseq += 1;
    for (index, (name, value)) in element.attributes.to_serialized_pairs().iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        serialize_json_string(name, out);
        out.push(':');
        serialize_json_string(value, out);
    }
    out.push_str("},\"children\":[");
    for (index, child) in element.children.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        match child {
Node::Element(child) => serialize_element(child, out, hseq),
            Node::Text(text) => serialize_json_string(text, out),
        }
    }
    out.push(']');
    out.push('}');
}

fn serialize_json_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

/// Parses a bridge DOM snapshot back into a `Document`. Returns None on
/// malformed JSON or when the root is not an element object.
pub fn document_from_json(text: &str) -> Option<Document> {
    let value = JsonParser::new(text).parse_document()?;
    let root = element_from_json(&value)?;
    Some(Document { root })
}

fn element_from_json(value: &JsonValue) -> Option<Element> {
    let JsonValue::Object(members) = value else {
        return None;
    };

    let mut tag = None;
    let mut attributes = Attributes::default();
    let mut children = Vec::new();
    for (key, member) in members {
        match key.as_str() {
            "tag" => {
                if let JsonValue::String(name) = member {
                    tag = Some(name.clone());
                }
            }
            "attrs" => {
                if let JsonValue::Object(attrs) = member {
                    for (name, attr) in attrs {
                // The __hseq is the host's sync metadata (injected by
                // the serializer) - not a semantic attribute; the host
                // side strips it so the round trips stay clean.
                if name == "__hseq" {
                    continue;
                }
                        // The bridge emits strings, but a numeric or boolean
                        // member is still a usable attribute value: render it
                        // as text instead of dropping the attribute.
                        match attr {
                            JsonValue::String(value) => {
                                attributes.insert(name.clone(), value.clone());
                            }
                            JsonValue::Number(value) => {
                                attributes.insert(name.clone(), value.to_string());
                            }
                            JsonValue::Bool(value) => {
                                attributes.insert(name.clone(), value.to_string());
                            }
                            JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => {}
                        }
                    }
                }
            }
            "children" => {
                if let JsonValue::Array(items) = member {
                    for item in items {
                        match item {
                            JsonValue::String(text) => children.push(Node::Text(text.clone())),
                            JsonValue::Object(_) => {
                                children.push(Node::Element(element_from_json(item)?));
                            }
                            // Numbers/bools/null are not DOM nodes; ignore them
                            // so an unexpected member cannot abort the page.
                            JsonValue::Number(_)
                            | JsonValue::Bool(_)
                            | JsonValue::Null
                            | JsonValue::Array(_) => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Some(Element {
        name: tag?,
        attributes,
        children,
    })
}

enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn parse_document(mut self) -> Option<JsonValue> {
        let value = self.parse_value()?;
        self.skip_whitespace();
        if self.pos != self.bytes.len() {
            return None; // trailing garbage
        }
        Some(value)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn eat(&mut self, expected: u8) -> Option<()> {
        if self.peek() == Some(expected) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_value(&mut self) -> Option<JsonValue> {
        self.skip_whitespace();
        match self.peek()? {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.parse_literal("true").map(|_| JsonValue::Bool(true)),
            b'f' => self.parse_literal("false").map(|_| JsonValue::Bool(false)),
            b'n' => self.parse_literal("null").map(|_| JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => None,
        }
    }

    fn parse_literal(&mut self, literal: &str) -> Option<()> {
        if self.bytes[self.pos..].starts_with(literal.as_bytes()) {
            self.pos += literal.len();
            Some(())
        } else {
            None
        }
    }

    fn parse_object(&mut self) -> Option<JsonValue> {
        self.eat(b'{')?;
        let mut members = Vec::new();
        self.skip_whitespace();
        if self.eat(b'}').is_some() {
            return Some(JsonValue::Object(members));
        }
        loop {
            self.skip_whitespace();
            let key = self.parse_string()?;
            self.skip_whitespace();
            self.eat(b':')?;
            let value = self.parse_value()?;
            members.push((key, value));
            self.skip_whitespace();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(JsonValue::Object(members));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<JsonValue> {
        self.eat(b'[')?;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.eat(b']').is_some() {
            return Some(JsonValue::Array(items));
        }
        loop {
            let value = self.parse_value()?;
            items.push(value);
            self.skip_whitespace();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(JsonValue::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_number(&mut self) -> Option<JsonValue> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        if !matches!(self.peek(), Some(b'0'..=b'9')) {
            return None;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        text.parse::<f64>().ok().map(JsonValue::Number)
    }

    fn parse_string(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out = String::new();
        loop {
            match self.peek()? {
                b'"' => {
                    self.pos += 1;
                    return Some(out);
                }
                b'\\' => {
                    self.pos += 1;
                    match self.peek()? {
                        b'"' => {
                            out.push('"');
                            self.pos += 1;
                        }
                        b'\\' => {
                            out.push('\\');
                            self.pos += 1;
                        }
                        b'/' => {
                            out.push('/');
                            self.pos += 1;
                        }
                        b'b' => {
                            out.push('\u{0008}');
                            self.pos += 1;
                        }
                        b'f' => {
                            out.push('\u{000c}');
                            self.pos += 1;
                        }
                        b'n' => {
                            out.push('\n');
                            self.pos += 1;
                        }
                        b'r' => {
                            out.push('\r');
                            self.pos += 1;
                        }
                        b't' => {
                            out.push('\t');
                            self.pos += 1;
                        }
                        b'u' => {
                            self.pos += 1;
                            let first = self.parse_hex4()?;
                            let code = if (0xd800..0xdc00).contains(&first)
                                && self.peek() == Some(b'\\')
                                && self.bytes.get(self.pos + 1) == Some(&b'u')
                            {
                                let saved_pos = self.pos;
                                self.pos += 2;
                                match self.parse_hex4() {
                                    Some(second) if (0xdc00..0xe000).contains(&second) => {
                                        0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
                                    }
                                    _ => {
                                        // Lone surrogate: keep the replacement
                                        // char and re-parse the escape as text.
                                        self.pos = saved_pos;
                                        0xfffd
                                    }
                                }
                            } else if (0xd800..0xe000).contains(&first) {
                                0xfffd
                            } else {
                                first
                            };
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return None,
                    }
                }
                byte if byte < 0x20 => return None, // raw control char: malformed
                _ => {
                    // The input is a &str, so decoding one char is always safe.
                    let text = std::str::from_utf8(&self.bytes[self.pos..]).ok()?;
                    let ch = text.chars().next()?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = match self.peek()? {
                b'0'..=b'9' => u32::from(self.bytes[self.pos] - b'0'),
                b'a'..=b'f' => u32::from(self.bytes[self.pos] - b'a' + 10),
                b'A'..=b'F' => u32::from(self.bytes[self.pos] - b'A' + 10),
                _ => return None,
            };
            value = value * 16 + digit;
            self.pos += 1;
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::Element;

    fn element(name: &str) -> Element {
        Element {
            name: name.to_owned(),
            attributes: Default::default(),
            children: Vec::new(),
        }
    }

    #[test]
    fn parser_accepts_scalar_json_values() {
        let parse = |text: &str| JsonParser::new(text).parse_document();
        assert!(matches!(parse("true"), Some(JsonValue::Bool(true))));
        assert!(matches!(parse(" false "), Some(JsonValue::Bool(false))));
        assert!(matches!(parse("null"), Some(JsonValue::Null)));
        assert!(matches!(parse("-2.5e2"), Some(JsonValue::Number(v)) if v == -250.0));
        assert!(matches!(parse("[]"), Some(JsonValue::Array(_))));
        assert!(parse("tru").is_none());
        assert!(parse("1,2").is_none());
    }

    #[test]
    fn parser_handles_nested_objects_and_escaped_strings() {
        let value = JsonParser::new(
            "{\"a\":{\"b\":[\"x\\n\\u0041\", 3, null]}, \"c\": \"\\/\\\\\"}",
        )
        .parse_document()
        .expect("valid json");
        let JsonValue::Object(members) = value else {
            panic!("expected object");
        };
        let JsonValue::Object(inner) = &members[0].1 else {
            panic!("expected nested object");
        };
        let JsonValue::Array(items) = &inner[0].1 else {
            panic!("expected array");
        };
        let JsonValue::String(text) = &items[0] else {
            panic!("expected string");
        };
        assert_eq!(text, "x\nA");
    }

    #[test]
    fn element_from_json_inserts_id_class_style_and_others() {
        let parsed = document_from_json(
            "{\"tag\":\"div\",\"attrs\":{\"class\":\"a b\",\"width\":\"320\",\"id\":\"x\"},\"children\":[]}",
        )
        .expect("parse element");
        assert_eq!(parsed.root.name, "div");
        assert_eq!(parsed.root.attributes.id.as_deref(), Some("x"));
        assert_eq!(parsed.root.attributes.classes, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(parsed.root.attributes.get("width"), Some("320"));
    }

    #[test]
    fn empty_document_serializes_to_minimal_object() {
        let doc = Document {
            root: element("#document"),
        };
        assert_eq!(serialize_document(&doc), "{\"tag\":\"#document\",\"attrs\":{\"__hseq\":\"1\"},\"children\":[]}");
    }

    /// A game-page-sized snapshot (a few hundred nodes with styled HUD text)
    /// must parse fast: document_from_json runs on the compositor thread every
    /// time a page mutates its DOM, and a pathological parse stalls a frame.
    /// The bound is generous on purpose — it only catches order-of-magnitude
    /// regressions, not tuning noise.
    #[test]
    fn game_page_snapshot_parses_quickly() {
        let mut children = String::new();
        for i in 0..300 {
            children.push_str(&format!(
                "{{\"tag\":\"div\",\"attrs\":{{\"id\":\"n{i}\",\"style\":\"left:{i}px;top:{i}px;color:#rrggbb\"}},\"children\":[\"节点 {i} 文本\"]}},"
            ));
        }
        children.pop(); // trailing comma
        let snapshot = format!(
            "{{\"tag\":\"#document\",\"attrs\":{{}},\"children\":[{{\"tag\":\"html\",\"attrs\":{{}},\"children\":[{{\"tag\":\"body\",\"attrs\":{{}},\"children\":[{children}]}}]}}]}}"
        );
        let start = std::time::Instant::now();
        let parsed = document_from_json(&snapshot).expect("snapshot parses");
        let elapsed = start.elapsed();
        let mut count = 0usize;
        let mut stack = vec![&parsed.root];
        while let Some(el) = stack.pop() {
            count += 1;
            for child in &el.children {
                if let Node::Element(child_el) = child {
                    stack.push(child_el);
                }
            }
        }
        assert_eq!(count, 303, "every element landed in the tree");
        // A 303-node parse costs single-digit ms on a healthy machine. The
        // budget is deliberately loose (shared CI runners can be 20× slower);
        // it only has to catch the pathological super-linear blowups.
        assert!(
            elapsed.as_millis() < 2000,
            "snapshot parse took {}ms — pathological regression",
            elapsed.as_millis()
        );
    }

    /// Round-trip: a document with attributes, text children and nested
    /// elements must survive serialize → parse with identical structure.
    /// This is the bridge's DOM update channel — drift here corrupts pages.
    #[test]
    fn serialize_parse_round_trip_preserves_tree() {
        let mut doc = Document {
            root: element("#document"),
        };
        // body > div#hud > [span.score("1600"), b.hp("93")], canvas#c
        let mut body = element("body");
        let mut hud = element("div");
        hud.attributes.insert("id".to_owned(), "hud".to_owned());
        hud.attributes
            .insert("style".to_owned(), "color:#e8eef7".to_owned());
        let mut score = element("span");
        score.attributes.insert("id".to_owned(), "score".to_owned());
        score.children.push(Node::Text("1600".to_owned()));
        let mut hp = element("b");
        hp.attributes.insert("id".to_owned(), "hp".to_owned());
        hp.children.push(Node::Text("93".to_owned()));
        hud.children.push(Node::Element(score));
        hud.children.push(Node::Element(hp));
        let mut canvas = element("canvas");
        canvas.attributes.insert("id".to_owned(), "c".to_owned());
        canvas
            .attributes
            .insert("width".to_owned(), "800".to_owned());
        body.children.push(Node::Element(hud));
        body.children.push(Node::Element(canvas));
        doc.root.children.push(Node::Element(body));

        let json = serialize_document(&doc);
        let parsed = document_from_json(&json).expect("round trip parses");

        fn same(a: &Element, b: &Element) -> bool {
    let strip = |el: &Element| -> Vec<(String, String)> {
        el.attributes
            .to_serialized_pairs()
            .iter()
            .filter(|(k, _)| k != "__hseq")
            .cloned()
            .collect()
    };
    if a.name != b.name || strip(a) != strip(b) {
        return false;
    }
            if a.children.len() != b.children.len() {
                return false;
            }
            for (ca, cb) in a.children.iter().zip(b.children.iter()) {
                match (ca, cb) {
                    (Node::Text(ta), Node::Text(tb)) if ta == tb => {}
                    (Node::Element(ea), Node::Element(eb)) if same(ea, eb) => {}
                    _ => return false,
                }
            }
            true
        }
        assert!(
            same(&doc.root, &parsed.root),
            "round trip preserves the tree"
        );
    }
}
