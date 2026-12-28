use super::parse::{parse_css_length_px_f32_with_viewport, parse_css_length_px_with_viewport};

#[derive(Clone, Copy, Debug)]
pub enum CssLength {
    Px(i32),
    Percent(f32),
    /// css-values-3 section 5.1.1: the font-relative em — resolved at used
    /// time against the element's cascaded font-size (declaration-order
    /// independent).
    Em(f32),
    Calc { percent: f32, px: f32 },
}

impl CssLength {
    pub fn resolve_px(self, reference_px: i32) -> i32 {
        let reference_px = reference_px.max(0);
        match self {
            CssLength::Px(px) => px,
            CssLength::Percent(percent) => ((reference_px as f32) * (percent / 100.0)).round() as i32,
            CssLength::Calc { percent, px } => {
                ((reference_px as f32) * (percent / 100.0) + px).round() as i32
            }
            // css-values-3 section 5.1.1: em without an element-font context
            // (this signature has none) falls back to the initial 16px; the
            // font-aware consumers resolve the Em variant before calling.
            CssLength::Em(factor) => (factor * 16.0).round() as i32,
        }
    }
}

pub(super) fn parse_css_length(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<CssLength> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    if let Some(calc) = parse_css_calc_length(value, viewport_width_px, viewport_height_px) {
        return Some(calc);
    }

    if let Some(len) = parse_css_min_max_length(value, viewport_width_px, viewport_height_px) {
        return Some(len);
    }

    // css-sizing-4: the intrinsic sizing keywords (the layout's content
    // measurement handles the true semantics; the parse maps them to the
    // sentinel lengths).
    match value.trim().to_ascii_lowercase().as_str() {
        "min-content" => return Some(CssLength::Px(0)),
        "max-content" => return Some(CssLength::Px(1_000_000)),
        "fit-content" => return Some(CssLength::Px(0)),
        "stretch" | "-webkit-fill-available" => {
            // The stretch fills the containing block (100%).
            return Some(CssLength::Percent(100.0));
        }
        _ => {}
    }
    // fit-content(<length>): the clamp bound.
    if value.trim().to_ascii_lowercase().starts_with("fit-content(") {
        let inner = value.trim()[12..].trim_end_matches(')').trim();
        if let Some(px) = parse_css_length_px_with_viewport(
            inner,
            viewport_width_px,
            viewport_height_px,
        ) {
            return Some(CssLength::Px(px));
        }
    }
    // css-fonts-3 section 3.5: the absolute-size keywords (the 16px
    // medium ladder).
    match value.trim().to_ascii_lowercase().as_str() {
        "xx-small" => return Some(CssLength::Px(9)),
        "x-small" => return Some(CssLength::Px(10)),
        "small" => return Some(CssLength::Px(13)),
        "medium" => return Some(CssLength::Px(16)),
        "large" => return Some(CssLength::Px(18)),
        "x-large" => return Some(CssLength::Px(24)),
        "xx-large" => return Some(CssLength::Px(32)),
        // The relative sizes ride the parent's computed size (the layout's
        // ladder shift is the follow-up; the parse maps to medium-sized
        // steps here).
        "larger" => return Some(CssLength::Px(19)),
        "smaller" => return Some(CssLength::Px(13)),
        _ => {}
    }
    if let Some(percent) = value.strip_suffix('%') {
        let percent = percent.trim();
        if percent.is_empty() {
            return None;
        }
        let number: f32 = percent.parse().ok()?;
        return Some(CssLength::Percent(number));
    }

    parse_css_length_px_with_viewport(value, viewport_width_px, viewport_height_px)
        .map(CssLength::Px)
}

/// `min(a, b, ...)` / `max(a, b, ...)`: absolute lengths only (px, em, vw, …).
/// Relative arguments (percentages) would need the containing block, which the
/// length parser does not have — they bail out rather than produce a wrong
/// absolute value.
fn parse_css_min_max_length(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<CssLength> {
    let value = value.trim();
    let body = if value.len() >= 4 && value[..4].eq_ignore_ascii_case("min(") {
        &value[4..]
    } else if value.len() >= 4 && value[..4].eq_ignore_ascii_case("max(") {
        &value[4..]
    } else {
        return None;
    };
    let is_min = value[..3].eq_ignore_ascii_case("min");
    let body = body.strip_suffix(')')?;

    let mut parts: Vec<&str> = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, &b) in body.as_bytes().iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(body[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(body[start..].trim());
    if parts.len() < 2 {
        return None;
    }

    let mut best: Option<i32> = None;
    for part in parts {
        let len = parse_css_length(part, viewport_width_px, viewport_height_px)?;
        let px = match len {
            CssLength::Px(px) => px,
            _ => return None,
        };
        best = Some(match best {
            None => px,
            Some(cur) => {
                if is_min {
                    cur.min(px)
                } else {
                    cur.max(px)
                }
            }
        });
    }
    best.map(CssLength::Px)
}

fn parse_css_calc_length(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<CssLength> {    let value = value.trim();
    let Some(prefix) = value.get(..4) else {
        return None;
    };
    if !prefix.eq_ignore_ascii_case("calc") {
        return None;
    }

    let mut rest = &value[4..];
    rest = rest.trim_start();
    let rest = rest.strip_prefix('(')?;
    let close = rest.find(')')?;
    let inner = rest[..close].trim();
    if inner.is_empty() {
        return None;
    }
    if !rest[close + 1..].trim().is_empty() {
        return None;
    }

    let (percent, px) = parse_calc_expression(inner, viewport_width_px, viewport_height_px)?;
    if percent == 0.0 {
        return Some(CssLength::Px(px.round() as i32));
    }
    if px == 0.0 {
        return Some(CssLength::Percent(percent));
    }
    Some(CssLength::Calc { percent, px })
}

fn parse_calc_expression(
    input: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<(f32, f32)> {
    let bytes = input.as_bytes();
    let mut cursor = 0usize;
    let mut percent = 0f32;
    let mut px = 0f32;

    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            break;
        }

        let mut sign = 1f32;
        if bytes[cursor] == b'+' {
            cursor += 1;
        } else if bytes[cursor] == b'-' {
            sign = -1.0;
            cursor += 1;
        }

        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            return None;
        }

        let term_start = cursor;
        let mut depth = 0usize;
        while cursor < bytes.len() {
            match bytes[cursor] {
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b'+' | b'-' if depth == 0 => break,
                _ => {}
            }
            cursor += 1;
        }
        let term = input[term_start..cursor].trim();
        if term.is_empty() {
            return None;
        }

        let (term_percent, term_px) =
            eval_calc_product_pair(term, viewport_width_px, viewport_height_px)?;
        percent += sign * term_percent;
        px += sign * term_px;
    }

    Some((percent, px))
}

/// Evaluates one calc-product (factors joined by `*` and `/` at paren depth 0)
/// into a (percent, px) pair. Per CSS Values and Units Level 3 section 8.1 at
/// most one factor carries a dimension or percentage; the rest must be plain
/// numbers, and a `/` divisor must be a plain number.
fn eval_calc_product_pair(
    term: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<(f32, f32)> {
    // Split into the first factor and (operator, factor) pairs.
    let mut parts: Vec<(char, &str)> = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut pending_op = ' ';
    let bytes = term.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'*' | b'/' if depth == 0 => {
                parts.push((pending_op, &term[start..idx]));
                pending_op = b as char;
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push((pending_op, &term[start..]));

    let mut number_scale = 1f32;
    let mut dimension: Option<(f32, f32)> = None;
    let mut saw_number = false;
    for (op, raw) in parts.iter() {
        let factor = raw.trim();
        if *op == ' ' {
            // The leading factor may be anything.
            if let Some(value) = factor.strip_suffix('%') {
                let v: f32 = value.trim().parse().ok()?;
                dimension = Some((v, 0.0));
                continue;
            }
            if let Ok(n) = factor.parse::<f32>() {
                number_scale = n;
                saw_number = true;
                continue;
            }
            let px = parse_css_length_px_f32_with_viewport(
                factor,
                viewport_width_px,
                viewport_height_px,
            )?;
            dimension = Some((0.0, px));
            continue;
        }
        // Subsequent factors: a plain number scales; a dimension/percentage
        // fills the single dimension slot (multiplication only).
        if let Ok(n) = factor.parse::<f32>() {
            if n == 0.0 && *op == '/' {
                return None;
            }
            match *op {
                '*' => number_scale *= n,
                _ => number_scale /= n,
            }
            saw_number = true;
            continue;
        }
        if *op == '/' {
            // Dividing by a dimension or percentage is invalid.
            return None;
        }
        if dimension.is_some() {
            return None;
        }
        if let Some(value) = factor.strip_suffix('%') {
            let v: f32 = value.trim().parse().ok()?;
            dimension = Some((v, 0.0));
            continue;
        }
        let px = parse_css_length_px_f32_with_viewport(
            factor,
            viewport_width_px,
            viewport_height_px,
        )?;
        dimension = Some((0.0, px));
    }

    let (percent, px) = dimension?;
    if !saw_number && parts.len() == 1 {
        // A bare dimension or percentage: pass through unchanged.
        return Some((percent, px));
    }
    Some((percent * number_scale, px * number_scale))
}

#[cfg(test)]
mod calc_percent_tests {
    use super::*;

    #[test]
    fn calc_with_percentages_stays_symbolic() {
        // CSS Values and Units Level 3 sections 4.6 and 8.1: a calc() mixing
        // percentages and lengths stays symbolic (the percentage resolves
        // against the containing block at used-value time).
        let cases: &[(&str, f32, f32)] = &[
            ("calc(100% - 50px)", 100.0, -50.0),
            ("calc(50% + 10px)", 50.0, 10.0),
            ("calc(100% - 2 * 25px)", 100.0, -50.0),
            ("calc(25% * 2 + 0px)", 50.0, 0.0),
            ("calc(2 * 10%)", 20.0, 0.0),
            ("calc(100px / 4)", 0.0, 25.0),
            ("calc(10px * 2)", 0.0, 20.0),
        ];
        for (value, want_percent, want_px) in cases {
            let got = parse_css_length(value, None, None)
                .unwrap_or_else(|| panic!("{value} did not parse"));
            match got {
                CssLength::Calc { percent, px } => {
                    assert!(
                        (percent - want_percent).abs() < 0.01
                            && (px - want_px).abs() < 0.01,
                        "{value}: ({percent}, {px}) != ({want_percent}, {want_px})"
                    );
                }
                CssLength::Px(px) => {
                    assert!(
                        want_percent.abs() < 0.01 && (px as f32 - want_px).abs() < 0.01,
                        "{value}: Px({px}) != ({want_percent}, {want_px})"
                    );
                }
                // A zero px part collapses to a bare percentage: the two forms
                // resolve identically.
                CssLength::Percent(percent) => {
                    assert!(
                        (percent - want_percent).abs() < 0.01 && want_px.abs() < 0.01,
                        "{value}: Percent({percent}) != ({want_percent}, {want_px})"
                    );
                }
                // css-values-3 section 5.1.1: em stays symbolic — no case in
                // this table exercises it.
                CssLength::Em(_) => {}
            }
        }
    }

    #[test]
    fn calc_symbolic_resolves_against_the_reference() {
        // The resolved value applies the percentage to the reference width.
        let length = parse_css_length("calc(100% - 50px)", None, None).unwrap();
        assert_eq!(length.resolve_px(200), 150);
        let length = parse_css_length("calc(50% + 10px)", None, None).unwrap();
        assert_eq!(length.resolve_px(200), 110);
    }
}
