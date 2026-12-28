use crate::geom::Color;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientDirection {
    TopToBottom,
    BottomToTop,
    LeftToRight,
    RightToLeft,
    /// An arbitrary gradient angle in degrees (css-images-3 section 3.1):
    /// 0deg points up, positive clockwise. The gradient line's length is
    /// |W*sin A| + |H*cos A| for a W x H box.
    Angle(f32),
    /// `to <corner>`: the direction depends on the box's aspect ratio, so the
    /// paint resolves it from the dimensions (x: -1 left / 1 right, y: -1 top
    /// / 1 bottom).
    Corner { x: i8, y: i8 },
}

/// A stop position along the gradient axis. Percentages resolve against the
/// box's gradient-axis length at layout time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientStopPos {
    Px(f32),
    Percent(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    /// `None` = auto (evenly spaced between the explicit neighbours).
    pub position: Option<GradientStopPos>,
    pub color: Color,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinearGradient {
    pub direction: GradientDirection,
    pub start: Color,
    pub end: Color,
    /// Every stop in declaration order. Empty = plain two-colour falloff
    /// between `start` and `end` across the full axis.
    pub stops: Vec<GradientStop>,
    /// `repeating-linear-gradient`: the stop pattern tiles along the axis.
    pub repeating: bool,
}

/// The ending shape's size (css-images-3 section 3.2.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RadialSize {
    /// closest-side / farthest-side / closest-corner / farthest-corner, with
    /// whether the shape was explicitly `circle` (omitted shape = ellipse for
    /// extent keywords, per section 3.2.1).
    Extent { extent: RadialExtent, circle: bool },
    /// An explicit circle radius in px.
    Circle(f32),
    /// Explicit ellipse radii in px (horizontal, vertical).
    Ellipse(f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadialExtent {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
}

/// A CSS radial gradient. The centre is a percentage of the box, so a paint
/// pass scales it by the border box without re-parsing the CSS.
#[derive(Clone, Debug, PartialEq)]
pub struct RadialGradient {
    pub center_x_pct: f32,
    pub center_y_pct: f32,
    pub size: RadialSize,
    /// Every stop in declaration order. Empty = plain two-colour falloff
    /// between `inner` and `outer` across the ending shape.
    pub stops: Vec<GradientStop>,
    pub inner: Color,
    pub outer: Color,
    /// `repeating-radial-gradient`: the stop pattern tiles along the ray.
    pub repeating: bool,
}

pub(super) fn parse_css_radial_gradient(value: &str) -> Option<RadialGradient> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let (repeating, args) = match lower.strip_prefix("repeating-radial-gradient(") {
        Some(rest) => (true, rest),
        None => (false, lower.strip_prefix("radial-gradient(")?),
    };
    let args = args.strip_suffix(')')?.trim();
    if args.is_empty() {
        return None;
    }

    let parts = split_top_level_commas(args);
    if parts.len() < 2 {
        return None;
    }

    // The optional first argument describes shape, size and position ("ellipse
    // at center", "circle 40px at 30% 70%", "closest-side at left top"). It is
    // not a colour, so the same test that picks colours tells the two apart.
    let mut center_x_pct = 50.0f32;
    let mut center_y_pct = 50.0f32;
    let mut size = RadialSize::Extent { extent: RadialExtent::FarthestCorner, circle: false };
    let mut stop_start = 0usize;
    if parse_stop_color(parts[0]).is_none() {
        parse_radial_descriptor(parts[0], &mut center_x_pct, &mut center_y_pct, &mut size);
        stop_start = 1;
    }

    // Stops: "<color> [pos1 [pos2]]" like the linear parser.
    let mut stops: Vec<GradientStop> = Vec::new();
    for part in &parts[stop_start..] {
        let Some((color, positions)) = parse_gradient_stop(part) else {
            continue;
        };
        match positions.len() {
            0 => stops.push(GradientStop { position: None, color }),
            1 => stops.push(GradientStop { position: Some(positions[0]), color }),
            _ => {
                // Multi-position: the colour holds from pos1 to pos2.
                stops.push(GradientStop { position: Some(positions[0]), color });
                stops.push(GradientStop { position: Some(positions[1]), color });
            }
        }
    }
    if stops.len() < 2 {
        return None;
    }

    Some(RadialGradient {
        center_x_pct,
        center_y_pct,
        size,
        inner: stops[0].color,
        outer: stops.last().expect("stops len >= 2").color,
        stops,
        repeating,
    })
}

/// Parses the radial descriptor: `[circle|ellipse] [size] [at <position>]` in
/// any order for the first two (css-images-3 section 3.2.1's `||`).
fn parse_radial_descriptor(
    descriptor: &str,
    center_x_pct: &mut f32,
    center_y_pct: &mut f32,
    size: &mut RadialSize,
) {
    let lower = descriptor.trim().to_ascii_lowercase();
    // Split off the `at <position>` part first; the rest is shape/size.
    // A leading `at` (the position-only descriptor) has no space before it.
    let (shape_size, position) = if let Some(rest) = lower.strip_prefix("at ") {
        ("", Some(rest.trim().to_owned()))
    } else {
        match lower.find(" at ") {
            Some(idx) => {
                (lower[..idx].trim(), Some(lower[idx + 4..].trim().to_owned()))
            }
            None => (lower.as_str(), None),
        }
    };
    if let Some(position) = position {
        parse_radial_position(position.trim(), center_x_pct, center_y_pct);
    }
    *size = parse_radial_size(shape_size);
}

/// The size part: an extent keyword, a circle radius, or two ellipse radii.
fn parse_radial_size(shape_size: &str) -> RadialSize {
    let shape_size = shape_size.trim();
    if shape_size.is_empty() {
        return RadialSize::Extent { extent: RadialExtent::FarthestCorner, circle: false };
    }
    let mut length_tokens: Vec<&str> = Vec::new();
    let mut extent = None;
    let mut shape_circle = false;
    let mut shape_ellipse = false;
    for token in shape_size.split_whitespace() {
        match token {
            "circle" => shape_circle = true,
            "ellipse" => shape_ellipse = true,
            "closest-side" => extent = Some(RadialExtent::ClosestSide),
            "farthest-side" => extent = Some(RadialExtent::FarthestSide),
            "closest-corner" => extent = Some(RadialExtent::ClosestCorner),
            "farthest-corner" => extent = Some(RadialExtent::FarthestCorner),
            other => {
                if parse_radial_length(other).is_some() {
                    length_tokens.push(other);
                }
            }
        }
    }
    if length_tokens.len() == 1 && (shape_circle || !shape_ellipse) {
        if let Some(px) = parse_radial_length(length_tokens[0]) {
            return RadialSize::Circle(px);
        }
    }
    if length_tokens.len() == 2 {
        let rx = parse_radial_length(length_tokens[0]).unwrap_or(0.0);
        let ry = parse_radial_length(length_tokens[1]).unwrap_or(0.0);
        return RadialSize::Ellipse(rx, ry);
    }
    if let Some(extent) = extent {
        return RadialSize::Extent { extent, circle: shape_circle && !shape_ellipse };
    }
    RadialSize::Extent { extent: RadialExtent::FarthestCorner, circle: false }
}

/// A radial size length: px values (negative values are invalid, section
/// 3.2.1).
fn parse_radial_length(token: &str) -> Option<f32> {
    let token = token.trim();
    let px = token.strip_suffix("px")?;
    let value: f32 = px.trim().parse().ok()?;
    if value < 0.0 {
        return None;
    }
    Some(value)
}

/// Reads the position part of a radial gradient: everything after `at`, or
/// `center` when the descriptor carries no position.
fn parse_radial_position(descriptor: &str, x_pct: &mut f32, y_pct: &mut f32) {
    // The caller (parse_radial_descriptor) already stripped the `at`
    // keyword — the input is the bare position ("30% 30%", "left top").
    // A leading `at` (the position-only descriptor form) is tolerated.
    let lower = descriptor.trim().to_ascii_lowercase();
    let position = match lower.strip_prefix("at ") {
        Some(rest) => rest.trim().to_owned(),
        None => match lower.find(" at ") {
            Some(idx) => lower[idx + 4..].trim().to_owned(),
            None => lower.clone(),
        },
    };
    let lower = position.as_str();
    let mut tokens = lower.split_whitespace();
    let first = tokens.next();
    let second = tokens.next();

    let (x, y) = match (first, second) {
        (Some(x), Some(y)) => (x, y),
        (Some(only), None) => (only, only),
        _ => return,
    };
    *x_pct = radial_keyword_pct(x).unwrap_or(50.0);
    *y_pct = radial_keyword_pct(y).unwrap_or(50.0);
}

fn radial_keyword_pct(token: &str) -> Option<f32> {
    match token {
        "center" => Some(50.0),
        "left" | "top" => Some(0.0),
        "right" | "bottom" => Some(100.0),
        _ => {
            let percent = token.strip_suffix('%')?;
            percent.trim().parse::<f32>().ok().map(|p| p.clamp(0.0, 100.0))
        }
    }
}

pub(super) fn parse_css_linear_gradient(value: &str) -> Option<LinearGradient> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let (repeating, rest) = match lower.strip_prefix("repeating-linear-gradient(") {
        Some(rest) => (true, rest),
        None => (false, lower.strip_prefix("linear-gradient(")?),
    };
    let args = rest.strip_suffix(')')?.trim();
    if args.is_empty() {
        return None;
    }

    let parts = split_top_level_commas(args);
    if parts.len() < 2 {
        return None;
    }

    let mut direction = GradientDirection::TopToBottom;
    let mut stop_start = 0usize;
    let first = parts[0].trim();
    if let Some(rest) = first.strip_prefix("to ") {
        direction = match rest.trim() {
            "bottom" => GradientDirection::TopToBottom,
            "top" => GradientDirection::BottomToTop,
            "right" => GradientDirection::LeftToRight,
            "left" => GradientDirection::RightToLeft,
            // Corner keywords resolve against the box (css-images-3 section
            // 3.1: the gradient line is perpendicular to the diagonal through
            // the two neighbouring corners).
            "top left" | "left top" => GradientDirection::Corner { x: -1, y: -1 },
            "top right" | "right top" => GradientDirection::Corner { x: 1, y: -1 },
            "bottom left" | "left bottom" => GradientDirection::Corner { x: -1, y: 1 },
            "bottom right" | "right bottom" => GradientDirection::Corner { x: 1, y: 1 },
            _ => return None,
        };
        stop_start = 1;
    } else if let Some(deg) = parse_gradient_angle(first) {
        direction = deg;
        stop_start = 1;
    }

    // Each stop: "<color> [pos1 [pos2]]" — a colour followed by zero, one or
    // two positions (a two-position stop paints that colour across the range).
    let mut stops: Vec<GradientStop> = Vec::new();
    for part in &parts[stop_start..] {
        let Some((color, positions)) = parse_gradient_stop(part) else {
            continue;
        };
        match positions.len() {
            0 => stops.push(GradientStop { position: None, color }),
            1 => stops.push(GradientStop { position: Some(positions[0]), color }),
            _ => {
                // Multi-position: the colour holds from pos1 to pos2.
                stops.push(GradientStop { position: Some(positions[0]), color });
                stops.push(GradientStop { position: Some(positions[1]), color });
            }
        }
    }
    if stops.len() < 2 {
        return None;
    }

    let start = stops[0].color;
    let end = stops.last().map(|s| s.color).unwrap_or(start);
    Some(LinearGradient {
        direction,
        start,
        end,
        stops,
        repeating,
    })
}

/// Angled directions resolve to true angles (css-images-3 section 3.1: 0deg
/// points up, positive clockwise); the four axis multiples keep the strip
/// fast paths.
fn parse_gradient_angle(token: &str) -> Option<GradientDirection> {
    let token = token.trim();
    let (value, unit) = if let Some(v) = token.strip_suffix("deg") {
        (v.trim().parse::<f32>().ok()?, 1.0f32)
    } else if let Some(v) = token.strip_suffix("grad") {
        (v.trim().parse::<f32>().ok()?, 400.0 / 360.0)
    } else if let Some(v) = token.strip_suffix("turn") {
        (v.trim().parse::<f32>().ok()?, 360.0)
    } else if let Some(v) = token.strip_suffix("rad") {
        (v.trim().parse::<f32>().ok()? * 180.0 / std::f32::consts::PI, 1.0)
    } else {
        return None;
    };
    let clockwise = (value * unit).rem_euclid(360.0);
    match ((clockwise / 90.0).round() as i32) % 4 {
        0 if clockwise % 90.0 == 0.0 => Some(GradientDirection::BottomToTop), // 0deg
        1 if clockwise % 90.0 == 0.0 => Some(GradientDirection::LeftToRight), // 90deg
        2 if clockwise % 90.0 == 0.0 => Some(GradientDirection::TopToBottom), // 180deg
        3 if clockwise % 90.0 == 0.0 => Some(GradientDirection::RightToLeft), // 270deg
        _ => Some(GradientDirection::Angle(clockwise)),
    }
}

/// The gradient angle (degrees, 0 = up, clockwise) for a `to <corner>`
/// direction on a W x H box: the gradient line is perpendicular to the
/// segment through the two corners adjacent to the target corner.
pub(crate) fn corner_gradient_angle(x: i8, y: i8, width_px: i32, height_px: i32) -> f32 {
    let w = width_px.max(1) as f32;
    let h = height_px.max(1) as f32;
    // to top left: direction (-H, -W); to top right: (H, -W); and so on. The
    // CSS angle A satisfies (sin A, -cos A) = dir / |dir|.
    let (sin_a, cos_a) = match (x, y) {
        (-1, -1) => (-h, w),
        (1, -1) => (h, w),
        (-1, 1) => (-h, -w),
        _ => (h, -w),
    };
    let norm = (sin_a * sin_a + cos_a * cos_a).sqrt();
    let angle = sin_a.atan2(cos_a) * 180.0 / std::f32::consts::PI;
    let _ = norm;
    angle.rem_euclid(360.0)
}

/// Splits a stop into its colour and any trailing positions.
fn parse_gradient_stop(part: &str) -> Option<(Color, Vec<GradientStopPos>)> {
    let tokens = split_stop_tokens(part);
    let mut color = None;
    let mut positions = Vec::new();
    for token in tokens {
        if color.is_none() {
            if let Some(c) = super::parse::parse_css_color(&token) {
                color = Some(c);
                continue;
            }
            // Not a colour and we have no colour yet: the stop is malformed.
            return None;
        }
        if let Some(pct) = token.strip_suffix('%') {
            if let Ok(v) = pct.trim().parse::<f32>() {
                positions.push(GradientStopPos::Percent(v));
                continue;
            }
        }
        if let Some(px) = super::parse::parse_css_length_px(&token) {
            positions.push(GradientStopPos::Px(px as f32));
        }
    }
    let color = color?;
    Some((color, positions))
}

/// Whitespace-split that respects parentheses (rgb(...) stays one token).
pub(super) fn split_stop_tokens(part: &str) -> Vec<String> {
    let bytes = part.as_bytes();
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b' ' | b'\t' if depth == 0 => {
                if idx > start {
                    tokens.push(part[start..idx].to_owned());
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < part.len() {
        tokens.push(part[start..].trim().to_owned());
    }
    tokens.into_iter().filter(|t| !t.is_empty()).collect()
}

fn parse_stop_color(stop: &str) -> Option<Color> {
    let stop = stop.trim();
    if stop.is_empty() {
        return None;
    }

    if let Some(color) = super::parse::parse_css_color(stop) {
        return Some(color);
    }

    let token = first_component_outside_parens(stop);
    super::parse::parse_css_color(token)
}

fn first_component_outside_parens(input: &str) -> &str {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'(' => depth = depth.saturating_add(1),
            b')' => depth = depth.saturating_sub(1),
            b' ' | b'\t' | b'\n' | b'\r' if depth == 0 => break,
            _ => {}
        }
        idx += 1;
    }
    input[..idx].trim()
}

pub(super) fn split_top_level_commas(input: &str) -> Vec<&str> {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut parts = Vec::new();

    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth = depth.saturating_add(1),
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(input[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }

    parts.push(input[start..].trim());
    parts
}



/// css-backgrounds-3 section 2.1: splits a leading/trailing url() token off a
/// background shorthand value, returning the remaining tokens (the colour,
/// the repeat, the position...) and the extracted URL. Returns None when the
/// value carries no url() token.
pub(super) fn split_background_url_token(value: &str) -> Option<(String, String)> {
    let lower = value.to_ascii_lowercase();
    // The url( token: find it outside quoted strings (the acid2 values are
    // unquoted; a quoted url("...") is handled by the same scan).
    let mut search_from = 0usize;
    while let Some(pos) = lower[search_from..].find("url(") {
        let start = search_from + pos;
        // The token must not be mid-identifier (e.g. '-webkit-image-set(').
        let ok_before = start == 0
            || !lower
                .as_bytes()
                .get(start - 1)
                .map(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
                .unwrap_or(false);
        if !ok_before {
            search_from = start + 4;
            continue;
        }
        // Scan to the balancing close paren (the data: URLs contain no ')';
        // quoted strings may, so track the quote state).
        let mut depth = 0usize;
        let mut quote: Option<char> = None;
        let bytes = value.as_bytes();
        let mut end = None;
        let mut i = start;
        while i < bytes.len() {
            let ch = value[i..].chars().next().unwrap();
            let adv = ch.len_utf8();
            match quote {
                Some(q) => {
                    if ch == q {
                        quote = None;
                    }
                }
                None => match ch {
                    '"' | '\'' => quote = Some(ch),
                    '(' => depth += 1,
                    ')' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end = Some(i + adv);
                            break;
                        }
                    }
                    _ => {}
                },
            }
            i += adv;
        }
        let end = end?;
        let inner = value[start + 4..end - 1].trim();
        let url = inner.trim_matches(|c| c == '"' || c == '\'').to_owned();
        if url.is_empty() {
            return None;
        }
        let rest = format!(
            "{}{}",
            value[..start].trim(),
            if value[end..].trim().is_empty() {
                String::new()
            } else {
                format!(" {}", value[end..].trim())
            }
        );
        return Some((rest.trim().to_owned(), url));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    #[test]
    fn parses_linear_gradient_stops() {
        let g = parse_css_linear_gradient("linear-gradient(to bottom, #0000ff, #ffffff)")
            .expect("linear gradient parses");
        assert_eq!(g.direction, GradientDirection::TopToBottom);
        assert_eq!(g.start, color(0, 0, 255, 255));
        assert_eq!(g.end, color(255, 255, 255, 255));
    }

    #[test]
    fn parses_radial_gradient_with_position() {
        let g = parse_css_radial_gradient(
            "radial-gradient(ellipse at center, rgba(220,20,20,0.9), rgba(10,20,210,0.9))",
        )
        .expect("radial gradient parses");
        assert_eq!(g.center_x_pct, 50.0);
        assert_eq!(g.center_y_pct, 50.0);
        assert_eq!(g.inner, color(220, 20, 20, 230));
        assert_eq!(g.outer, color(10, 20, 210, 230));
    }

    #[test]
    fn parses_radial_gradient_without_position() {
        let g = parse_css_radial_gradient("radial-gradient(#dc1414, #0a14d2)")
            .expect("radial gradient without a position parses");
        assert_eq!(g.center_x_pct, 50.0);
        assert_eq!(g.center_y_pct, 50.0);
        assert_eq!(g.inner, color(220, 20, 20, 255));
        assert_eq!(g.outer, color(10, 20, 210, 255));
    }

    #[test]
    fn rejects_values_that_are_not_gradients() {
        assert!(parse_css_radial_gradient("#ff0000").is_none());
        assert!(parse_css_radial_gradient("radial-gradient(#ff0000)").is_none());
    }

    /// The pelican demo's road stripes: a repeating gradient with a
    /// multi-position stop and the `transparent` keyword.
    #[test]
    fn parses_repeating_gradient_with_multi_position_stops() {
        let g = parse_css_linear_gradient(
            "repeating-linear-gradient(90deg, #f5e27a 0 60px, transparent 60px 120px)",
        )
        .expect("road-lines gradient must parse");
        assert!(g.repeating);
        assert_eq!(g.direction, GradientDirection::LeftToRight);
        assert_eq!(g.stops.len(), 4, "multi-position stop expands to two");
        assert!(
            matches!(g.stops[0].position, Some(crate::style::GradientStopPos::Px(v)) if v == 0.0),
            "first stop at 0"
        );
        assert_eq!(g.stops[0].color, color(245, 226, 122, 255));
        assert!(matches!(g.stops[1].position, Some(crate::style::GradientStopPos::Px(v)) if v == 60.0));
        assert_eq!(g.stops[2].color.a, 0, "transparent keyword parsed");
        assert!(matches!(g.stops[3].position, Some(crate::style::GradientStopPos::Px(v)) if v == 120.0));
    }

    /// The exact multiline form as it reaches the parser after var() resolution.
    #[test]
    fn parses_multiline_repeating_gradient() {
        let g = parse_css_linear_gradient(
            "repeating-linear-gradient(\n        90deg,\n        #f5e27a 0 60px,\n        transparent 60px 120px\n      )",
        );
        assert!(g.is_some(), "multiline repeating gradient parses");
    }
}

#[cfg(test)]
mod angle_direction_tests {
    use super::*;

    #[test]
    fn true_angles_keep_their_value() {
        // css-images-3 section 3.1: 0deg points up, positive clockwise; the
        // axis multiples keep the strip fast paths, everything else stays a
        // true angle.
        let cases: &[(&str, GradientDirection)] = &[
            ("0deg", GradientDirection::BottomToTop),
            ("90deg", GradientDirection::LeftToRight),
            ("180deg", GradientDirection::TopToBottom),
            ("270deg", GradientDirection::RightToLeft),
            ("45deg", GradientDirection::Angle(45.0)),
            ("135deg", GradientDirection::Angle(135.0)),
            // 1.5turn = 540deg = 180deg after normalization: an axis angle.
            ("1.5turn", GradientDirection::TopToBottom),
        ];
        for (token, want) in cases {
            assert_eq!(&parse_gradient_angle(token).unwrap(), want, "{token}");
        }
    }

    #[test]
    fn corner_keywords_map_to_their_quadrant() {
        let cases: &[(&str, i8, i8)] = &[
            ("to top left", -1, -1),
            ("to left top", -1, -1),
            ("to top right", 1, -1),
            ("to bottom right", 1, 1),
            ("to bottom left", -1, 1),
        ];
        for (token, x, y) in cases {
            let gradient = parse_css_linear_gradient(&format!(
                "linear-gradient({token}, rgb(255, 0, 0), rgb(0, 0, 255))"
            ))
            .unwrap_or_else(|| panic!("{token} did not parse"));
            match gradient.direction {
                GradientDirection::Corner { x: cx, y: cy } => {
                    assert_eq!((cx, cy), (*x, *y), "{token}");
                }
                other => panic!("{token}: unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn corner_angles_match_the_css_geometry() {
        // For a square box the corner keywords are the 45-degree diagonals
        // (to top right = 45deg, to top left = 315deg, ...).
        let cases: &[(i8, i8, f32)] = &[
            (1, -1, 45.0),
            (-1, -1, 315.0),
            (1, 1, 135.0),
            (-1, 1, 225.0),
        ];
        for (x, y, want) in cases {
            let got = corner_gradient_angle(*x, *y, 100, 100);
            assert!(
                (got - want).abs() < 0.5,
                "corner ({x},{y}): {got} != {want}"
            );
        }
    }
}
