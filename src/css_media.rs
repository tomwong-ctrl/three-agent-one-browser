use crate::render::Viewport;

pub fn media_query_matches(media: &str, viewport: Viewport) -> bool {
    let media = media.trim();
    if media.is_empty() {
        return true;
    }

    split_commas(media)
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                None
            } else {
                Some(part)
            }
        })
        .any(|part| media_query_part_matches(part, viewport))
}

fn media_query_part_matches(part: &str, viewport: Viewport) -> bool {
    let mut scanner = Scanner::new(part);
    let mut has_any_condition = false;

    while scanner.skip_whitespace() {
        if scanner.consume_keyword("and") {
            continue;
        }

        if scanner.consume_keyword("not") {
            // MQ4 §2.2: `not` negates the whole query part — evaluate the
            // rest and invert.
            let rest = scanner.remaining();
            let rest_trimmed = rest.trim();
            if rest_trimmed.is_empty() {
                return false;
            }
            // Evaluate the remainder as a sub-part and invert.
            let matched = if rest_trimmed.starts_with('(') {
                // a single expression (possibly followed by `and ...` — the
                // common form `not (expr)`; the conjunctions after `not`
                // are rare and the first expression decides the fallback).
                let mut sub = Scanner::new(rest_trimmed);
                let mut ok = true;
                while sub.skip_whitespace() {
                    if sub.consume_keyword("and") {
                        continue;
                    }
                    if sub.peek_char() == Some('(') {
                        let Some(expr) = sub.consume_parenthesized() else {
                            ok = false;
                            break;
                        };
                        if !media_expression_matches(expr, viewport) {
                            ok = false;
                        }
                        continue;
                    }
                    let Some(word) = sub.consume_word() else { break };
                    if !media_type_matches(word) {
                        ok = false;
                    }
                }
                ok
            } else {
                media_query_part_matches(rest_trimmed, viewport)
            };
            return !matched;
        }

        if scanner.consume_keyword("only") {
            continue;
        }

        if scanner.peek_char() == Some('(') {
            has_any_condition = true;
            let Some(expr) = scanner.consume_parenthesized() else {
                return false;
            };
            if !media_expression_matches(expr, viewport) {
                return false;
            }
            continue;
        }

        let Some(word) = scanner.consume_word() else {
            break;
        };
        has_any_condition = true;
        if !media_type_matches(word) {
            return false;
        }
    }

    has_any_condition
}

fn media_type_matches(token: &str) -> bool {
    matches!(token.trim().to_ascii_lowercase().as_str(), "all" | "screen")
}

fn media_expression_matches(expr: &str, viewport: Viewport) -> bool {
    let mut parts = expr.splitn(2, ':');
    let feature = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let value = parts.next().unwrap_or("").trim();

    // css-mediaqueries-4 (css-conditional-4's range syntax): the feature
    // token itself carries the operator (e.g. 'width >= 400px' — the
    // scanner splits the expr's parts on ':' only, so the range arrives
    // here with the operator inside the feature).
    for (op, want_ge) in [(">=", true), ("<=", false)] {
        if let Some(pos) = feature.find(op) {
            let feature_name = feature[..pos].trim().to_ascii_lowercase();
            // The bound rides the feature's tail (the scanner's ':' split
            // leaves the range's value there).
            let bound = feature[pos + op.len()..]
                .trim()
                .strip_suffix("px")
                .and_then(|v| v.trim().parse::<f32>().ok());
            let Some(bound) = bound else {
                return false;
            };
            let width = viewport.width_px as f32;
            if feature_name != "width" {
                return false;
            }
            return if want_ge { width >= bound } else { width <= bound };
        }
    }
    match feature.as_str() {
        "min-width" => match parse_length_px(value) {
            Some(px) => viewport.width_px as f32 >= px,
            None => false,
        },
        "max-width" => match parse_length_px(value) {
            Some(px) => viewport.width_px as f32 <= px,
            None => false,
        },
        // css-mediaqueries-5: the user-preference features. The headless
        // engine's defaults: the light scheme, no reduced-motion, no
        // contrast preference, a hover-capable fine pointer.
        "prefers-color-scheme" => value.eq_ignore_ascii_case("light"),
        "prefers-reduced-motion" => value.eq_ignore_ascii_case("no-preference"),
        "prefers-contrast" => value.eq_ignore_ascii_case("no-preference"),
        "prefers-reduced-transparency" => value.eq_ignore_ascii_case("no-preference"),
        "hover" => value.eq_ignore_ascii_case("hover"),
        "pointer" => value.eq_ignore_ascii_case("fine"),
        "any-hover" => value.eq_ignore_ascii_case("hover"),
        "any-pointer" => value.eq_ignore_ascii_case("fine"),
        // css3-mediaqueries §4.3/4.4: the device dimensions (the engine's
        // device IS the viewport — device-width/height equal width/height).
        "device-width" => match parse_length_px(value) {
            Some(px) => (viewport.width_px as f32 - px).abs() < 0.5,
            None => false,
        },
        "device-height" => match parse_length_px(value) {
            Some(px) => (viewport.height_px as f32 - px).abs() < 0.5,
            None => false,
        },
        // css3-mediaqueries §4.7: device-aspect-ratio.
        "device-aspect-ratio" => {
            let mut sides = value.splitn(2, '/');
            let Some(w) = sides.next().and_then(|v| v.trim().parse::<f32>().ok()) else {
                return false;
            };
            let h = sides
                .next()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            if h <= 0.0 || w <= 0.0 {
                return false;
            }
            let ratio = viewport.width_px as f32 / viewport.height_px.max(1) as f32;
            ratio >= (w / h) - 0.0001 && ratio <= (w / h) + 0.0001
        }
        // MQ4 §4.4: orientation from the viewport aspect.
        "orientation" => {
            if value.eq_ignore_ascii_case("landscape") {
                viewport.width_px >= viewport.height_px
            } else if value.eq_ignore_ascii_case("portrait") {
                viewport.width_px < viewport.height_px
            } else {
                false
            }
        }
        // MQ4 §4.3: aspect-ratio (w/h as a fraction, `/`-separated).
        "aspect-ratio" => {
            let mut sides = value.splitn(2, '/');
            let Some(w) = sides.next().and_then(|v| v.trim().parse::<f32>().ok()) else {
                return false;
            };
            let h = sides
                .next()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            if h <= 0.0 || w <= 0.0 {
                return false;
            }
            (viewport.width_px as f32 / viewport.height_px.max(1) as f32)
                >= (w / h) - 0.0001
                && (viewport.width_px as f32 / viewport.height_px.max(1) as f32)
                    <= (w / h) + 0.0001
        }
        // MQ4 §5.1: resolution (dpi/dpcm/dppx; the engine renders at 96dpi).
        "resolution" => {
            let v = value.trim().to_ascii_lowercase();
            let dpi = if let Some(num) = v.strip_suffix("dpi") {
                num.trim().parse::<f32>().ok()
            } else if let Some(num) = v.strip_suffix("dpcm") {
                num.trim().parse::<f32>().ok().map(|v| v * 2.54)
            } else if let Some(num) = v.strip_suffix("dppx") {
                num.trim().parse::<f32>().ok().map(|v| v * 96.0)
            } else {
                None
            };
            match dpi {
                Some(d) => (d - 96.0).abs() < 0.5,
                None => false,
            }
        }
        // MQ4 §5.4/§5.3/§5.5/§5.6: the display-quality features (the
        // engine's output is a fast bitmapped continuous viewport).
        "update" => value.eq_ignore_ascii_case("fast"),
        "grid" => value.eq_ignore_ascii_case("0"),
        "scan" => value.eq_ignore_ascii_case("progressive"),
        "overflow-block" => value.eq_ignore_ascii_case("scroll"),
        "overflow-inline" => value.eq_ignore_ascii_case("scroll"),
        // MQ4 §6: the color features (the engine renders sRGB color).
        "color" => match value.trim() {
            "0" => false,
            "" => true,
            n => n.parse::<i32>().map(|bits| bits >= 8).unwrap_or(false),
        },
        "color-index" => value.eq_ignore_ascii_case("0") == false,
        "monochrome" => value.trim() == "0",
        "color-gamut" => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "srgb" | "p3" | "rec2020"
        ),
        // css-color-adjust-1 section 5: the engine applies no forced
        // palette, so only `none` matches.
        "forced-colors" => value.trim().eq_ignore_ascii_case("none"),
        _ => false,
    }
}

fn parse_length_px(input: &str) -> Option<f32> {
    let value = input.trim();
    let value = value.strip_suffix("px").unwrap_or(value).trim();
    value.parse::<f32>().ok()
}

fn split_commas(input: &str) -> impl Iterator<Item = &str> {
    CommaSplitter { input, cursor: 0 }
}

struct CommaSplitter<'a> {
    input: &'a str,
    cursor: usize,
}

impl<'a> Iterator for CommaSplitter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor >= self.input.len() {
            return None;
        }

        let start = self.cursor;
        let bytes = self.input.as_bytes();
        let mut depth = 0usize;

        while self.cursor < bytes.len() {
            match bytes[self.cursor] {
                b'(' => depth = depth.saturating_add(1),
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    let end = self.cursor;
                    self.cursor += 1;
                    return Some(self.input[start..end].trim());
                }
                _ => {}
            }
            self.cursor += 1;
        }

        Some(self.input[start..].trim())
    }
}

struct Scanner<'a> {
    input: &'a str,
    cursor: usize,
}

impl<'a> Scanner<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, cursor: 0 }
    }

    /// The unconsumed remainder (the `not` handler evaluates it).
    fn remaining(&self) -> &'a str {
        &self.input[self.cursor..]
    }

    fn skip_whitespace(&mut self) -> bool {
        while let Some(ch) = self.peek_char() {
            if !ch.is_whitespace() {
                break;
            }
            self.cursor += ch.len_utf8();
        }
        self.cursor < self.input.len()
    }

    fn consume_keyword(&mut self, keyword: &str) -> bool {
        let rest = &self.input[self.cursor..];
        if !rest
            .get(0..keyword.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(keyword))
        {
            return false;
        }

        let after = rest.get(keyword.len()..).unwrap_or("");
        if after
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        {
            return false;
        }

        self.cursor += keyword.len();
        true
    }

    fn consume_word(&mut self) -> Option<&'a str> {
        let start = self.cursor;
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() || ch == '(' || ch == ')' || ch == ',' {
                break;
            }
            self.cursor += ch.len_utf8();
        }
        let word = self.input[start..self.cursor].trim();
        if word.is_empty() { None } else { Some(word) }
    }

    fn consume_parenthesized(&mut self) -> Option<&'a str> {
        if self.peek_char() != Some('(') {
            return None;
        }
        self.cursor += 1;
        let start = self.cursor;
        let mut depth = 1usize;

        while let Some(ch) = self.peek_char() {
            self.cursor += ch.len_utf8();
            match ch {
                '(' => depth = depth.saturating_add(1),
                ')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let end = self.cursor.saturating_sub(1);
                        return Some(self.input[start..end].trim());
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn peek_char(&self) -> Option<char> {
        self.input[self.cursor..].chars().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_empty_media_as_true() {
        assert!(media_query_matches("", Viewport { width_px: 10, height_px: 10 }));
    }

    #[test]
    fn matches_simple_min_width() {
        assert!(media_query_matches(
            "all and (min-width: 728px)",
            Viewport {
                width_px: 1024,
                height_px: 10
            }
        ));
        assert!(!media_query_matches(
            "all and (min-width: 1080px)",
            Viewport {
                width_px: 1024,
                height_px: 10
            }
        ));
    }

    #[test]
    fn matches_simple_max_width() {
        assert!(media_query_matches(
            "all and (max-width: 1079.98px)",
            Viewport {
                width_px: 1024,
                height_px: 10
            }
        ));
        assert!(!media_query_matches(
            "all and (max-width: 903.98px)",
            Viewport {
                width_px: 1024,
                height_px: 10
            }
        ));
    }

    #[test]
    fn supports_comma_separated_or_queries() {
        assert!(media_query_matches(
            "all and (min-width: 2000px), all and (max-width: 100px), screen",
            Viewport {
                width_px: 1024,
                height_px: 10
            }
        ));
    }
}

