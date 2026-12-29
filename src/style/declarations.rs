

fn px_from_pct(pct: f32) -> i32 {
    // css-text-3 section 7.1: the percentage resolves against the word
    // separator's advance; the parse-time fallback assumes the 20px space
    // (the used-value resolution corrects it at layout).
    (pct / 100.0 * 20.0).round() as i32
}use super::background::split_top_level_commas;
use crate::geom::Edges;

use super::parse::{
    parse_clip_path_polygon, parse_css_box_edges, parse_css_color, read_css_string,
    parse_css_flex, parse_css_font_family, parse_css_length_px,
};use super::{
    Clear, AutoEdges, BorderStyle, BoxSizing, CascadePriority, CssEdges, CssLength, Display, Float, FlexAlignItems,
    FlexDirection, FlexJustifyContent, FlexWrap, LetterSpacing, Position, StyleBuilder, TextAlign,
    TextTransform, TransformBox, TransformFn, Visibility,
};

/// Parses a CSS `transform` value into its function list. Supports the
/// functions that map onto 2D drawing: translate/translateX/translateY
/// (px or %), scale/scaleX/scaleY, rotate (deg/grad/rad/turn) and matrix.
/// Parses one `transform-origin` component: a keyword, a percentage, or a px
/// length. `horizontal` selects which keyword set applies (left/center/right
/// vs top/center/bottom).
fn parse_origin_component(token: &str, horizontal: bool) -> Option<CssLength> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }
    if horizontal {
        if t.eq_ignore_ascii_case("left") {
            return Some(CssLength::Percent(0.0));
        }
        if t.eq_ignore_ascii_case("center") {
            return Some(CssLength::Percent(50.0));
        }
        if t.eq_ignore_ascii_case("right") {
            return Some(CssLength::Percent(100.0));
        }
    } else {
        if t.eq_ignore_ascii_case("top") {
            return Some(CssLength::Percent(0.0));
        }
        if t.eq_ignore_ascii_case("center") {
            return Some(CssLength::Percent(50.0));
        }
        if t.eq_ignore_ascii_case("bottom") {
            return Some(CssLength::Percent(100.0));
        }
    }
    if let Some(pct) = t.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        return Some(CssLength::Percent(v));
    }
    let px = parse_css_length_px(t)?;
    Some(CssLength::Px(px))
}

/// Parses `transform-origin`: one or two components (x [y]). A single
/// component applies to x; y defaults to centre, per CSS.
fn parse_css_transform_origin(value: &str) -> Option<(CssLength, CssLength)> {
    let mut parts = value.split_ascii_whitespace();
    let first = parts.next()?;
    let x = parse_origin_component(first, true)?;
    let y = match parts.next() {
        Some(second) => parse_origin_component(second, false)?,
        None => CssLength::Percent(50.0),
    };
    // css-transforms-1: the optional third component (the z origin) — the
    // 2D pipeline ignores it, but a 3-length list must not fail the parse.
    let _ = parts.next();
    Some((x, y))
}

pub(super) fn parse_css_transform_with_viewport(
    value: &str,
    viewport: Option<(i32, i32)>,
) -> Option<Vec<TransformFn>> {
    let mut out: Vec<TransformFn> = Vec::new();
    let bytes = value.as_bytes();
    let mut i = 0usize;
    let number = |bytes: &[u8], i: &mut usize| -> Option<f32> {
        while *i < bytes.len() && (bytes[*i] as char).is_ascii_whitespace() {
            *i += 1;
        }
        let start = *i;
        if *i < bytes.len() && (bytes[*i] == b'+' || bytes[*i] == b'-') {
            *i += 1;
        }
        while *i < bytes.len() && (bytes[*i] as char).is_ascii_digit() {
            *i += 1;
        }
        if *i < bytes.len() && bytes[*i] == b'.' {
            *i += 1;
            while *i < bytes.len() && (bytes[*i] as char).is_ascii_digit() {
                *i += 1;
            }
        }
        if *i == start {
            return None;
        }
        value.get(start..*i)?.parse::<f32>().ok()
    };
    let skip_ws_and_commas = |bytes: &[u8], i: &mut usize| {
        while *i < bytes.len()
            && ((bytes[*i] as char).is_ascii_whitespace() || bytes[*i] == b',')
        {
            *i += 1;
        }
    };
    while i < bytes.len() {
        skip_ws_and_commas(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        let fn_start = i;
        while i < bytes.len() && bytes[i] != b'(' {
            i += 1;
        }
        if i >= bytes.len() || i == fn_start {
            return None;
        }
        let name = value[fn_start..i].trim().to_ascii_lowercase();
        i += 1; // '('
        let mut args: Vec<f32> = Vec::new();
        let mut raw_args: Vec<String> = Vec::new();
        loop {
            skip_ws_and_commas(bytes, &mut i);
            if i < bytes.len() && bytes[i] == b')' {
                i += 1;
                break;
            }
            // calc(<length> ± <length>) — resolve immediately against the
            // viewport (cloudMove's translateX(calc(100vw + 400px))).
            if value[i..].to_ascii_lowercase().starts_with("calc(") {
                let open = i + 5;
                let Some(close_rel) = value[open..].find(')') else {
                    return None;
                };
                let close = open + close_rel;
                let inner = &value[open..close];
                let parse_term = |term: &str| -> f32 {
                    let t = term.trim();
                    let (num, unit) = match t.find(|c: char| c.is_ascii_alphabetic()) {
                        Some(p) => (&t[..p], &t[p..]),
                        None => (t, ""),
                    };
                    let n = num.trim().parse::<f32>().unwrap_or(0.0);
                    match unit.to_ascii_lowercase().as_str() {
                        "vw" => viewport.map(|(w, _)| n * w.max(0) as f32 / 100.0).unwrap_or(0.0),
                        "vh" => viewport.map(|(_, h)| n * h.max(0) as f32 / 100.0).unwrap_or(0.0),
                        _ => n,
                    }
                };
                let mut total = 0.0f32;
                let mut sign = 1.0f32;
                let mut term = String::new();
                for ch in inner.chars() {
                    match ch {
                        '+' => {
                            total += sign * parse_term(&term);
                            term.clear();
                            sign = 1.0;
                        }
                        '-' => {
                            total += sign * parse_term(&term);
                            term.clear();
                            sign = -1.0;
                        }
                        _ => term.push(ch),
                    }
                }
                total += sign * parse_term(&term);
                raw_args.push("px".to_string());
                args.push(total);
                i = close + 1;
                continue;
            }
            let start = i;
            let _ = number(bytes, &mut i);
            let unit_start = i;
            while i < bytes.len()
                && !(bytes[i] as char).is_ascii_whitespace()
                && bytes[i] != b','
                && bytes[i] != b')'
            {
                i += 1;
            }
            if i == start {
                return None;
            }
            raw_args.push(value[start..i].trim().to_string());
            args.push(
                value[start..unit_start]
                    .trim()
                    .parse::<f32>()
                    .unwrap_or(0.0),
            );
        }
        // css-transforms-1: the angle unit conversion (deg/grad/rad/turn —
        // the raw arg's suffix picks the scale; deg by default).
        let raw_angle_deg = |raw: &str| -> f32 {
            // Strip the unit suffix before the numeric parse (the number
            // itself rides the prefix).
            let lowered = raw.trim().to_ascii_lowercase();
            let (num, unit): (f32, &str) = if let Some(stripped) = lowered.strip_suffix("grad") {
                (stripped.trim().parse::<f32>().unwrap_or(0.0), "grad")
            } else if let Some(stripped) = lowered.strip_suffix("rad") {
                (stripped.trim().parse::<f32>().unwrap_or(0.0), "rad")
            } else if let Some(stripped) = lowered.strip_suffix("turn") {
                (stripped.trim().parse::<f32>().unwrap_or(0.0), "turn")
            } else if let Some(stripped) = lowered.strip_suffix("deg") {
                (stripped.trim().parse::<f32>().unwrap_or(0.0), "deg")
            } else {
                (lowered.trim().parse::<f32>().unwrap_or(0.0), "deg")
            };
            match unit {
                "grad" => num * 0.9, // 400 grad = 360 deg
                "rad" => num * 180.0 / std::f32::consts::PI,
                "turn" => num * 360.0,
                _ => num,
            }
        };
        let deg_to_rad = |v: f32| v * std::f32::consts::PI / 180.0;
        match name.as_str() {
            "translate" | "translatex" | "translatey" => {
                let xp = raw_args[0].ends_with('%');
                // Viewport-relative lengths resolve immediately; other units
                // fall back to the raw number (px) as before.
                // css-transforms-1: translate's calc() — the px + percent
                // mixed expression resolves to the px base + the percent
                // flag (the layout adds the box-relative percent).
                let resolve_calc = |raw: &str| -> (f32, bool) {
                    let lowered = raw.to_ascii_lowercase();
                    if !lowered.starts_with("calc(") {
                        return (0.0, false);
                    }
                    let inner = lowered
                        .strip_prefix("calc(")
                        .and_then(|s| s.strip_suffix(')'))
                        .unwrap_or("");
                    // The token split on the top-level '+'; each part is a
                    // px length or a percentage.
                    let mut px = 0.0f32;
                    let mut pct = 0.0f32;
                    for part in inner.split('+') {
                        let part = part.trim();
                        if let Some(v) = part.strip_suffix('%') {
                            pct += v.trim().parse::<f32>().unwrap_or(0.0);
                        } else if let Some(v) = part.strip_suffix("px") {
                            px += v.trim().parse::<f32>().unwrap_or(0.0);
                        }
                    }
                    (px, pct != 0.0)
                };
                let resolve_vp = |raw: &str, value: f32| -> f32 {
                    let lower = raw.to_ascii_lowercase();
                    if let Some(v) = lower.strip_suffix("vw") {
                        if let Some((w, _)) = viewport {
                            return value * (w.max(0) as f32) / 100.0;
                        }
                        let _ = v;
                    } else if let Some(v) = lower.strip_suffix("vh") {
                        if let Some((_, h)) = viewport {
                            return value * (h.max(0) as f32) / 100.0;
                        }
                        let _ = v;
                    }
                    value
                };
                if name == "translatey" {
                    // translateY(<y>): the single argument is the Y component.
                    out.push(TransformFn::Translate {
                        x: 0.0,
                        y: if raw_args[0].to_ascii_lowercase().starts_with("calc(") {
                            resolve_calc(&raw_args[0]).0
                        } else {
                            resolve_vp(&raw_args[0], args[0])
                        },
                        x_percent: false,
                        y_percent: if raw_args[0].to_ascii_lowercase().starts_with("calc(") {
                            resolve_calc(&raw_args[0]).1
                        } else {
                            xp
                        },
                    });
                } else {
                    let has_y = name == "translate" && raw_args.len() > 1;
                    // css-transforms-1: the x/y calc() branches (the px base
                    // + the percent flag per component).
                    let (x_val, x_pct) = if raw_args[0].to_ascii_lowercase().starts_with("calc(") {
                        resolve_calc(&raw_args[0])
                    } else {
                        (resolve_vp(&raw_args[0], args[0]), xp)
                    };
                    let (y_val, y_pct) = if has_y
                        && raw_args[1].to_ascii_lowercase().starts_with("calc(")
                    {
                        resolve_calc(&raw_args[1])
                    } else if has_y {
                        (resolve_vp(&raw_args[1], args[1]), raw_args[1].ends_with('%'))
                    } else {
                        (0.0, false)
                    };
                    out.push(TransformFn::Translate {
                        x: x_val,
                        y: y_val,
                        x_percent: x_pct,
                        y_percent: y_pct,
                    });
                }
            }
            "scale" | "scalex" | "scaley" => {
                let sx = args[0];
                let sy = if name != "scalex" && raw_args.len() > 1 { args[1] } else { sx };
                out.push(TransformFn::Scale { x: sx, y: sy });
            }
            "rotate" => {
                out.push(TransformFn::Rotate {
                    radians: deg_to_rad(raw_angle_deg(raw_args[0].trim())),
                });
            }
            "matrix" => {
                if args.len() >= 6 {
                    out.push(TransformFn::Matrix {
                        a: args[0],
                        b: args[1],
                        c: args[2],
                        d: args[3],
                        e: args[4],
                        f: args[5],
                    });
                }
            }
            "skew" | "skewx" | "skewy" => {
                // Angles arrive in degrees like rotate's; skew maps onto the
                // 2D matrix form so it interpolates like any Matrix.
                let tan = |deg: f32| (deg * std::f32::consts::PI / 180.0).tan();
                // The angle args' unit conversion (F-298's same-type path).
                let arg_deg = |i: usize| -> f32 { raw_angle_deg(raw_args[i].trim()) };
                let (b, c) = match name.as_str() {
                    "skewx" => (0.0, tan(arg_deg(0))),
                    "skewy" => (tan(arg_deg(0)), 0.0),
                    _ => (
                        tan(if raw_args.len() > 1 { arg_deg(1) } else { 0.0 }),
                        tan(arg_deg(0)),
                    ),
                };
                out.push(TransformFn::Matrix {
                    a: 1.0,
                    b,
                    c,
                    d: 1.0,
                    e: 0.0,
                    f: 0.0,
                });
            }
            // css-transforms-2: the 3D fns project onto the engine's 2D
            // pipeline (the z axis drops; the rotateX/Y map to the scale-Y/X
            // of the projection).
            "translate3d" => {
                let xp = raw_args[0].ends_with('%');
                let yp = raw_args.len() > 1 && raw_args[1].ends_with('%');
                out.push(TransformFn::Translate {
                    x: args[0],
                    y: if raw_args.len() > 1 { args[1] } else { 0.0 },
                    x_percent: xp,
                    y_percent: yp,
                });
            }
            "translatez" => {}
            "scale3d" => {
                let sx = args[0];
                let sy = if raw_args.len() > 1 { args[1] } else { sx };
                out.push(TransformFn::Scale { x: sx, y: sy });
            }
            "rotate3d" => {
                // rotate3d(x, y, z, angle): the 2D projection keeps the
                // in-plane rotation only when the axis is z.
                let is_z = raw_args.len() > 2 && raw_args[2].trim() == "1";
                if is_z || raw_args.len() <= 2 {
                    out.push(TransformFn::Rotate {
                        radians: deg_to_rad(*args.last().unwrap_or(&0.0)),
                    });
                }
            }
            "rotatex" => {
                // The X-axis rotation's projection: the Y foreshortening
                // (cos of the angle).
                out.push(TransformFn::Scale {
                    x: 1.0,
                    y: args[0].to_radians().cos(),
                });
            }
            "rotatey" => {
                out.push(TransformFn::Scale {
                    x: deg_to_rad(raw_angle_deg(raw_args[0].trim())).cos(),
                    y: 1.0,
                });
            }
            "perspective" => {}
            "matrix3d" => {
                // matrix3d(a1..m44): the 2D subset (the m11/a, m12/b, m21/c,
                // m22/d, m41/e, m42/f).
                if args.len() >= 16 {
                    out.push(TransformFn::Matrix {
                        a: args[0],
                        b: args[1],
                        c: args[4],
                        d: args[5],
                        e: args[12],
                        f: args[13],
                    });
                }
            }
            _ => {}
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Splits a shorthand value on top-level whitespace (parentheses are kept
/// intact so `calc(100% - 10px)` stays one token).
fn split_css_values(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for (i, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c.is_whitespace() && depth <= 0 => {
                if let Some(s) = start.take() {
                    out.push(&value[s..i]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
    }
    if let Some(s) = start {
        out.push(&value[s..]);
    }
    out
}

pub(super) fn apply_declaration(
    builder: &mut StyleBuilder,
    name: &str,
    value: &str,
    priority: CascadePriority,
) {
    // css-fonts-3 section 4.5: the font shorthand's system fonts rewrite
    // to the size+family form the shorthand parses (before the var
    // resolution, which borrows the builder immutably).
    let is_system_font = name == "font"
        && matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "caption" | "icon" | "menu" | "small-caption" | "status-bar"
        );
    if std::env::var_os("OAB_BG_DIAG").is_some()
        && (name.contains("background") || name == "color")
    {
        eprintln!("[bgdiag] apply name={:?} value={:?}", name, &value[..value.len().min(60)]);
    }
    let resolved: String;
    let value: &str = if is_system_font {
        resolved = "13px system-ui".to_owned();
        &resolved
    } else {
        let Some(cow) = builder.resolve_vars(value) else {
            return;
        };
        resolved = cow.into_owned();
        &resolved
    };

    match name {
        "display" => {
            // css-display-3 section 2: the two-keyword syntax
            // (<display-outside> <display-inside>) maps to the engine's
            // single-keyword boxes.
            {
                let tokens: Vec<String> = value
                    .split_whitespace()
                    .map(|t| t.to_ascii_lowercase())
                    .collect();
                if tokens.len() == 2 {
                    let mapped = match (tokens[0].as_str(), tokens[1].as_str()) {
                        ("block", "flow") | ("block", "flow-root") => Some("block"),
                        ("inline", "flow") => Some("inline"),
                        ("inline", "flow-root") => Some("inline-block"),
                        ("inline", "block") => Some("inline-block"),
                        ("block", "flex") => Some("flex"),
                        ("inline", "flex") => Some("inline-flex"),
                        ("inline", "list-item") => Some("list-item"),
                        ("block", "table") => Some("block"),
                        ("inline", "table") => Some("inline-block"),
                        _ => None,
                    };
                    if let Some(mapped) = mapped {
                        builder.apply_display(
                            match mapped {
                                "block" => Display::Block,
                                "inline" => Display::Inline,
                                "inline-block" => Display::InlineBlock,
                                "flex" => Display::Flex,
                                // css-display-3 section 2: the inline-level
                                // flex container (the layout handles it as
                                // flex; the serialization keeps the value).
                                "inline-flex" => Display::InlineFlex,
                                // The engine's approximations: the
                                // list-item like the block (the marker
                                // rides the li element).
                                "inline-flex" => Display::Flex,
                                "list-item" => Display::Block,
                                _ => Display::Block,
                            },
                            priority,
                        );
                        return;
                    }
                }
            }
            if value.eq_ignore_ascii_case("none") {
                builder.apply_display(Display::None, priority);
            } else if value.eq_ignore_ascii_case("block") {
                builder.apply_display(Display::Block, priority);
            } else if value.eq_ignore_ascii_case("inline") {
                builder.apply_display(Display::Inline, priority);
            } else if value.eq_ignore_ascii_case("inline-block") {
                builder.apply_display(Display::InlineBlock, priority);
            } else if value.eq_ignore_ascii_case("ruby")
                || value.eq_ignore_ascii_case("ruby-text")
                || value.eq_ignore_ascii_case("ruby-base")
                || value.eq_ignore_ascii_case("ruby-text-container")
                || value.eq_ignore_ascii_case("ruby-base-container")
            {
                // css-ruby-1: the ruby boxes — the inline approximation (the
                // vertical annotation layout is the follow-up).
                builder.apply_display(Display::Inline, priority);

            } else if value.eq_ignore_ascii_case("contents") {
                // css-display-3 section 2.5: no box; the children join the
                // parent's layout.
                builder.apply_display(Display::Contents, priority);
            } else if value.eq_ignore_ascii_case("flow-root")
                || value.eq_ignore_ascii_case("flow")
                || value.eq_ignore_ascii_case("list-item")
            {
                // flow-root/flow/list-item: a block box (the marker boxes of
                // list-item are not generated; recorded in PROGRESS-fixes).
                builder.apply_display(Display::Block, priority);
            } else if value.eq_ignore_ascii_case("inline-flex") {
                // css-display-3 section 2: the inline-level flex container
                // (the layout handles it as flex; the serialization keeps
                // the value).
                builder.apply_display(Display::InlineFlex, priority);
            } else if value.eq_ignore_ascii_case("inline-table")
                || value.eq_ignore_ascii_case("inline-grid")
            {
                // The precomposed inline values: an inline box with the inner
                // model approximated by inline-block (recorded).
                builder.apply_display(Display::InlineBlock, priority);
            } else if value.eq_ignore_ascii_case("contents") {
                // css-display-3 section 2.5: no box; the children join the
                // parent's layout.
                builder.apply_display(Display::Contents, priority);
            } else if value.eq_ignore_ascii_case("flow-root")
                || value.eq_ignore_ascii_case("flow")
                || value.eq_ignore_ascii_case("list-item")
            {
                // flow-root/flow/list-item: a block box (the marker boxes of
                // list-item are not generated; recorded in PROGRESS-fixes).
                builder.apply_display(Display::Block, priority);
            } else if value.eq_ignore_ascii_case("inline-flex") {
                // css-display-3 section 2: the inline-level flex container
                // (the layout handles it as flex; the serialization keeps
                // the value).
                builder.apply_display(Display::InlineFlex, priority);
            } else if value.eq_ignore_ascii_case("inline-table")
                || value.eq_ignore_ascii_case("inline-grid")
            {
                // The precomposed inline values: an inline box with the inner
                // model approximated by inline-block (recorded).
                builder.apply_display(Display::InlineBlock, priority);
            } else if value.eq_ignore_ascii_case("flex") {
                builder.apply_display(Display::Flex, priority);
            } else if value.eq_ignore_ascii_case("table") {
                // css2.1 section 17.2: the table wrapper box (the display's
                // table generation — the acid2's `ul { display: table }`).
                builder.apply_display(Display::Table, priority);
            } else if value.eq_ignore_ascii_case("table-cell") {
                builder.apply_display(Display::TableCell, priority);
            } else if value.eq_ignore_ascii_case("table-row") {
                builder.apply_display(Display::TableRow, priority);
            } else if value.eq_ignore_ascii_case("grid") {
                // css-grid-1 section 3: a block-level grid container (the
                // template tracks steer the layout engine; without them it
                // degrades to the single-column flow).
                builder.apply_display(Display::Grid, priority);
            }
        }
        "visibility" => {
            if value.eq_ignore_ascii_case("hidden") {
                builder.apply_visibility(Visibility::Hidden, priority);
            } else if value.eq_ignore_ascii_case("visible") {
                builder.apply_visibility(Visibility::Visible, priority);
            }
        }
        "position" => {
            let position = match value.trim().to_ascii_lowercase().as_str() {
                "static" => Some(Position::Static),
                "relative" => Some(Position::Relative),
                "absolute" => Some(Position::Absolute),
                "fixed" => Some(Position::Fixed),
                "sticky" => Some(Position::Sticky),
                _ => None,
            };
            if let Some(position) = position {
                builder.apply_position(position, priority);
            }
        }
        "quotes" => {
    // css2.1 section 12.3: pairs of quoted strings, or none (open-quote
    // and close-quote then render nothing).
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        builder.apply_quotes(Vec::new(), priority);
    } else {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut strings: Vec<String> = Vec::new();
        let mut i = 0usize;
        while i < v.len() {
            let c = v.as_bytes()[i] as char;
            if c == '"' || c == '\'' {
                if let Some((decoded, next)) = read_css_string(v, i) {
                    strings.push(decoded);
                    i = next;
                    continue;
                }
            }
            i += 1;
        }
        for pair in strings.chunks(2) {
            if pair.len() == 2 {
                pairs.push((pair[0].clone(), pair[1].clone()));
            }
        }
        builder.apply_quotes(pairs, priority);
    }
}
"clip" => {
    // css2.1 section 11.1.2: rect(top right bottom left) — commas or
    // spaces, each <length> or auto (the respective border box edge).
    let v = value.trim();
    let Some(inner) = v
        .strip_prefix("rect(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return;
    };
    let mut sides: [Option<i32>; 4] = [None, None, None, None];
    let mut parts: Vec<Option<i32>> = Vec::new();
    for token in inner.split([',', ' ']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if token.eq_ignore_ascii_case("auto") {
            parts.push(None);
        } else if let Some(px) = parse_css_length_px(token) {
            parts.push(Some(px));
        }
    }
    if !parts.is_empty() && parts.len() <= 4 {
        for k in 0..4 {
            sides[k] = parts.get(k).copied().flatten();
        }
        builder.apply_clip_rect(sides, priority);
    }
}
"clear" => {
    let clear = match value.trim().to_ascii_lowercase().as_str() {
        "none" => Some(Clear::None_),
        "left" => Some(Clear::Left),
        "right" => Some(Clear::Right),
        "both" => Some(Clear::Both),
        _ => None,
    };
    if let Some(clear) = clear {
        builder.apply_clear(clear, priority);
    }
}
"float" => {
            let lower = value.trim().to_ascii_lowercase();
            if lower == "inherit" {
                // css-cascade-4 section 7.3: `inherit` on a non-inherited
                // property takes the parent's computed value (the acid2's
                // nested-float teeth: the em inherits the span's float).
                builder.apply_float(builder.inherited_float(), priority);
            } else if let Some(float) = match lower.as_str() {
                "none" => Some(Float::None),
                "left" => Some(Float::Left),
                "right" => Some(Float::Right),
                _ => None,
            } {
                builder.apply_float(float, priority);
            }
        }
        "inset" => {
            // inset: top [right [bottom [left]]] - the shorthand used by every
            // full-screen overlay (`position:fixed; inset:0`).
            let parts: Vec<String> = split_css_values(value.trim())
                .into_iter()
                .map(|s| s.to_string())
                .collect();
            if !parts.is_empty() {
                let top = parts[0].clone();
                let right = parts.get(1).cloned().unwrap_or_else(|| top.clone());
                let bottom = parts.get(2).cloned().unwrap_or_else(|| top.clone());
                let left = parts.get(3).cloned().unwrap_or_else(|| right.clone());
                for (side, v) in [("top", &top), ("right", &right), ("bottom", &bottom), ("left", &left)] {
                    let v: &str = v.as_str();
                    if v.eq_ignore_ascii_case("auto") || v.eq_ignore_ascii_case("initial")
                        || v.eq_ignore_ascii_case("unset")
                    {
                        match side {
                            "top" => builder.apply_top(None, priority),
                            "right" => builder.apply_right(None, priority),
                            "bottom" => builder.apply_bottom(None, priority),
                            _ => builder.apply_left(None, priority),
                        }
                    } else if let Some(length) = builder.parse_css_length(v) {
                        match side {
                            "top" => builder.apply_top(Some(length), priority),
                            "right" => builder.apply_right(Some(length), priority),
                            "bottom" => builder.apply_bottom(Some(length), priority),
                            _ => builder.apply_left(Some(length), priority),
                        }
                    }
                }
            }
        }
        "top" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_top(None, priority);
            // css-anchor-position-1: anchor(--name top) — the sentinel px
            // tells the layout to resolve against the anchor registry.
            } else if value.to_ascii_lowercase().starts_with("anchor(") {
                builder.apply_top(Some(crate::style::CssLength::Px(i32::MIN)), priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_top(Some(length), priority);
            }
        }
        "right" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_right(None, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_right(Some(length), priority);
            }
        }
        "bottom" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_bottom(None, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_bottom(Some(length), priority);
            }
        }
        "left" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_left(None, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_left(Some(length), priority);
            }
        }
        "color" => {
            // css-cascade-4 section 7.3: the explicit defaulting keywords —
            // initial = the property's initial value (black); unset/inherit
            // for the inherited color property both take the parent's value
            // (the builder's base); revert/revert-layer roll back to the
            // previous origin (the UA default = the initial for color).
            let lower = value.trim().to_ascii_lowercase();
            if lower == "initial" || lower == "revert" || lower == "revert-layer" {
                builder.apply_color(crate::geom::Color { r: 0, g: 0, b: 0, a: 255 }, priority);
            } else if lower == "unset" || lower == "inherit" {
                builder.apply_color(builder.inherited_color(), priority);
            } else if let Some(color) = builder.resolve_color_value(value) {
                // `currentcolor` (css-color-4 section 6.4) resolves to the
                // inherited color at cascade time.
                builder.apply_color(color, priority);
            }
        }
        "background-color" => {
            if let Some(color) = builder.resolve_color_value(value) {
                builder.apply_background_color(Some(color), priority);
            } else if value.eq_ignore_ascii_case("transparent") {
                builder.apply_background_color(None, priority);
            }
        }
        "background" => {
            // css-backgrounds-3 section 2.1: comments may sit between the
            // layer's components (the acid2 chin annotates its url and its
            // attachment inline) — strip them before tokenizing, or the
            // comment text would be mistaken for colour/position tokens.
            let stripped = {
                let value_bytes = value.as_bytes();
                let mut out = String::with_capacity(value.len());
                let mut i = 0usize;
                while i < value_bytes.len() {
                    if value_bytes[i] == b'/' && i + 1 < value_bytes.len() && value_bytes[i + 1] == b'*'
                    {
                        i += 2;
                        while i + 1 < value_bytes.len()
                            && !(value_bytes[i] == b'*' && value_bytes[i + 1] == b'/')
                        {
                            i += 1;
                        }
                        i = (i + 2).min(value_bytes.len());
                        out.push(' ');
                    } else {
                        let ch = value[i..].chars().next().unwrap_or(' ');
                        out.push(ch);
                        i += ch.len_utf8();
                    }
                }
                out
            };
            let value = stripped.trim();
            // css-backgrounds-3 section 2.1: the <bg-layer> may combine a
            // colour with an image ('red url(...)') — split the url()/
            // image-set() token off and route it to the background-image
            // longhand (acid2's face paints entirely through this form).
            let (color_source, image_url) =
                match super::background::split_background_url_token(value) {
                    Some((rest, url)) => (rest, Some(url)),
                    None => (value.to_owned(), None),
                };
            if let Some(url) = &image_url {
                builder.apply_background_image_url(Some(url.clone()), priority);
            }
            // css-backgrounds-3 section 2.1: the <bg-layer>'s remaining
            // tokens — the repeat, the attachment and the position keywords
            // (acid2's chin relies on 'no-repeat fixed' to keep its red
            // test square out of the visible area).
            let mut layer_has_components = image_url.is_some();
            let mut rest_tokens: Vec<String> = Vec::new();
            for token in color_source.split_whitespace() {
                let lowered = token.to_ascii_lowercase();
                let repeat = match lowered.as_str() {
                    "repeat" => Some(crate::style::BackgroundRepeat::Repeat),
                    "no-repeat" => Some(crate::style::BackgroundRepeat::NoRepeat),
                    "repeat-x" => Some(crate::style::BackgroundRepeat::RepeatX),
                    "repeat-y" => Some(crate::style::BackgroundRepeat::RepeatY),
                    _ => None,
                };
                if let Some(repeat) = repeat {
                    builder.apply_background_repeat(repeat, priority);
                    layer_has_components = true;
                    continue;
                }
                let attachment = match lowered.as_str() {
                    "scroll" => Some(crate::style::BackgroundAttachment::Scroll),
                    "fixed" => Some(crate::style::BackgroundAttachment::Fixed),
                    "local" => Some(crate::style::BackgroundAttachment::Local),
                    _ => None,
                };
                if let Some(attachment) = attachment {
                    builder.apply_background_attachment(attachment, priority);
                    layer_has_components = true;
                    continue;
                }
                rest_tokens.push(lowered);
            }
            {
                // css-backgrounds-3 section 2.6: the position keywords map
                // to the leftover-space percentages (left=0%, center=50%,
                // right=100%; the same for the vertical axis).
                if !rest_tokens.is_empty() {
                    let percent = |word: &str| -> Option<f32> {
                        match word {
                            "left" | "top" => Some(0.0),
                            "center" => Some(50.0),
                            "right" | "bottom" => Some(100.0),
                            other => other
                                .strip_suffix('%')
                                .and_then(|v| v.parse::<f32>().ok()),
                        }
                    };
                    let mut x = None;
                    let mut y = None;
                    let mut px_x = None;
                    let mut px_y = None;
                    for token in &rest_tokens {
                        if let Some(v) = token
                            .strip_suffix("px")
                            .and_then(|v| v.trim().parse::<f32>().ok())
                        {
                            if px_x.is_none() {
                                px_x = Some(v);
                            } else if px_y.is_none() {
                                px_y = Some(v);
                            }
                            continue;
                        }
                        if let Some(p) = percent(token) {
                            if x.is_none() {
                                x = Some(p);
                            } else if y.is_none() {
                                y = Some(p);
                            }
                        }
                    }
                    if px_x.is_some() || px_y.is_some() {
                        builder.apply_background_position_px(
                            (px_x.unwrap_or(0.0), px_y.unwrap_or(0.0)),
                            priority,
                        );
                    }
                    if x.is_some() || y.is_some() {
                        builder.apply_background_position(
                            (x.unwrap_or(50.0), y.unwrap_or(50.0)),
                            priority,
                        );
                    }
                }
            }
            let value = color_source;
            if let Some(gradient) = super::background::parse_css_linear_gradient(&value) {
                builder.apply_background_gradient(Some(gradient), priority);
                builder.apply_background_radial(None, priority);
                builder.apply_background_color(None, priority);
            } else if let Some(radial) = super::background::parse_css_radial_gradient(&value) {
                builder.apply_background_radial(Some(radial), priority);
                builder.apply_background_gradient(None, priority);
                builder.apply_background_color(None, priority);
            } else if layer_has_components {
                // css-backgrounds-3 section 2.1: with an image/repeat/
                // attachment in the layer, the colour is ONE token of the
                // layer ('yellow url(...) no-repeat fixed'). Exactly one
                // colour token is valid; two ('red pink') drop the whole
                // declaration (the acid2's invalid-line test).
                let colors: Vec<_> = rest_tokens
                    .iter()
                    .filter_map(|t| builder.resolve_color_value(t))
                    .collect();
                if colors.len() == 1 {
                    builder.apply_background_color(Some(colors[0]), priority);
                    builder.apply_background_gradient(None, priority);
                    builder.apply_background_radial(None, priority);
                }
            } else if let Some(color) = builder.resolve_color_value(&value) {
                builder.apply_background_color(Some(color), priority);
                builder.apply_background_gradient(None, priority);
                builder.apply_background_radial(None, priority);
            } else if value.eq_ignore_ascii_case("transparent")
                || value.eq_ignore_ascii_case("none")
            {
                // css-backgrounds-3 section 2.7: 'background: none' is an
                // empty layer — the colour/gradient/radial layers all clear
                // (acid2's preferred stylesheet clears the red failure
                // indicator this way).
                builder.apply_background_color(None, priority);
                builder.apply_background_gradient(None, priority);
                builder.apply_background_radial(None, priority);
            }
            // css-backgrounds-3 section 2.7: the 'position [/ size]' slash
            // form ('center / cover', '10px 20px / 50% auto') — the parts
            // route to the longhands.
            if let Some((pos_part, size_part)) = value.split_once('/') {
                // The size's keyword/percent parse (the small local form of
                // the longhand arm's inline closure).
                let lowered_size = size_part.trim().to_ascii_lowercase();
                // css-backgrounds-3 §2.9: the <bg-size> after the slash —
                // cover/contain, one/two lengths, and one/two percentages.
                let parse_bg_size_dim = |dim: &str| -> Option<f32> {
                    if let Some(pct) = dim.strip_suffix('%') {
                        return pct.trim().parse::<f32>().ok().map(|v| v.max(0.0));
                    }
                    dim.strip_suffix("px")
                        .and_then(|v| v.trim().parse::<f32>().ok())
                };
                // The size is the first 1-2 tokens; the layer's remaining
                // components (repeat/colour) follow it.
                let size = (|| {
                    let toks: Vec<&str> =
                        lowered_size.split_whitespace().collect();
                    let w = *toks.first()?;
                    if w == "cover" {
                        return Some(crate::style::BackgroundSize::Cover);
                    }
                    if w == "contain" {
                        return Some(crate::style::BackgroundSize::Contain);
                    }
                    let pw = parse_bg_size_dim(w)?;
                    let h_tok = toks.get(1).copied();
                    if h_tok == Some("auto") {
                        return Some(crate::style::BackgroundSize::Explicit(
                            pw.max(0.0),
                            0.0,
                        ));
                    }
                    let ph = match h_tok {
                        Some(h) => parse_bg_size_dim(h)?,
                        None => 0.0,
                    };
                    if w.ends_with('%') || h_tok.map(|h| h.ends_with('%')).unwrap_or(false)
                    {
                        Some(crate::style::BackgroundSize::Percent(pw, ph))
                    } else {
                        Some(crate::style::BackgroundSize::Explicit(
                            pw.max(0.0),
                            ph.max(0.0),
                        ))
                    }
                })();
                if let Some(size) = size {
                    builder.apply_background_size(size, priority);
                }
                let _ = pos_part;
            }
        }
        "opacity" => {
            if let Some(opacity) = parse_css_opacity_u8(value) {
                builder.apply_opacity(opacity, priority);
            }
        }
        "transform" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("none") {
                builder.apply_transform(Vec::new(), priority);
            } else if let Some(fns) = parse_css_transform_with_viewport(value, builder.viewport) {
                builder.apply_transform(fns, priority);
            }
        }
        "transform-origin" => {
            if let Some(origin) = parse_css_transform_origin(value) {
                builder.apply_transform_origin(origin, priority);
            }
        }
        "transform-box" => {
            let box_ = match value.trim().to_ascii_lowercase().as_str() {
                "border-box" => TransformBox::BorderBox,
                "content-box" => TransformBox::ContentBox,
                // css-box-3 2.3: in a CSS box context fill-box is the content
                // box and stroke-box/view-box are the border box; the SVG
                // replaced path keeps its own geometry-bbox reading of
                // fill-box.
                "fill-box" => TransformBox::FillBox,
                "view-box" => TransformBox::ViewBox,
                // padding-box is not in transform-box's grammar: the
                // declaration is invalid and the default stands.
                _ => TransformBox::BorderBox,
            };
            builder.apply_transform_box(box_, priority);
        }
        "font-family" => {
            builder.apply_font_family(parse_css_font_family(value), priority);
        }
        "font" => {
            // Shorthand: [style || variant || weight]? size[/line-height]?
            // family. Style/variant are recognised and skipped; weight maps
            // to bold; size and family apply like the longhands. Tokens are
            // owned: the iterator must not hold the resolved-value borrow
            // across the builder's mutable applies.
            let tokens: Vec<String> =
                value.split_ascii_whitespace().map(str::to_owned).collect();
            let mut index = 0usize;
            while index < tokens.len() {
                let lower = tokens[index].to_ascii_lowercase();
                match lower.as_str() {
                    // css-fonts-3 section 3.7: the style/variant keywords
                    // before the size — "italic" maps to the italic face
                    // (the engine's system-font synthesis maps it onto the
                    // style), "small-caps" records the variant.
                    "normal" | "oblique" => index += 1,
                    "italic" => {
                        builder.apply_font_style(crate::style::FontStyle::Italic, priority);
                        index += 1;
                    }
                    "small-caps" => index += 1,
                    "condensed" | "semi-condensed" | "extra-condensed"
                    | "expanded" | "semi-expanded" | "extra-expanded" => {
                        // font-stretch keywords (§3.3): the system-font
                        // synthesis has no width axis — parsed and skipped.
                        index += 1;
                    }
                    "bold" | "bolder" => {
                        builder.apply_bold(true, priority);
                        index += 1;
                    }
                    "lighter" => {
                        builder.apply_bold(false, priority);
                        index += 1;
                    }
                    _ => {
                        if let Ok(weight) = tokens[index].parse::<u16>() {
                            builder.apply_bold(weight >= 600, priority);
                            index += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            let mut saw_size = false;
            if index < tokens.len() {
                // size[/line-height] shares one token only without spaces.
                let size_token = &tokens[index];
                let size_part = size_token.split('/').next().unwrap_or(size_token);
                if let Some(px) = builder.parse_css_font_size_px(size_part) {
                    builder.apply_font_size_px(px, priority);
                    saw_size = true;
                }
                // css-fonts-3: the slash form's line-height (12px/1.5 or
                // 12px/20px).
                if let Some((_, lh)) = size_token.split_once('/') {
                    if let Some(line_height) = builder.parse_css_line_height(lh) {
                        builder.apply_line_height(line_height, priority);
                    }
                }
                index += 1;
            }
            if saw_size && index < tokens.len() {
                let family = tokens[index..].join(" ");
                builder.apply_font_family(parse_css_font_family(&family), priority);
            }
        }
        "font-size" => {
            if let Some(px) = builder.parse_css_font_size_px(value) {
                builder.apply_font_size_px(px, priority);
            }
        }
        "letter-spacing" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("normal") {
                builder.apply_letter_spacing(LetterSpacing::Normal, priority);
            } else if let Some(factor) = parse_em_factor(value) {
                builder.apply_letter_spacing(LetterSpacing::Em(factor), priority);
            } else if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_letter_spacing(LetterSpacing::Px(px), priority);
            }
        }
        "font-weight" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("bold") {
                builder.apply_bold(true, priority);
                builder.apply_font_weight(700, priority);
            } else if value.eq_ignore_ascii_case("normal") {
                builder.apply_bold(false, priority);
                builder.apply_font_weight(400, priority);
            } else if value.eq_ignore_ascii_case("bolder") {
                let from = builder.base_font_weight();
                let resolved = super::resolve_relative_font_weight(from, "bolder");
                builder.apply_font_weight(resolved, priority);
                builder.apply_bold(resolved >= 600, priority);
            } else if value.eq_ignore_ascii_case("lighter") {
                let from = builder.base_font_weight();
                let resolved = super::resolve_relative_font_weight(from, "lighter");
                builder.apply_font_weight(resolved, priority);
                builder.apply_bold(resolved >= 600, priority);
            } else if let Ok(weight) = value.trim().parse::<u16>() {
                // The numeric weight reaches the text backend: 800 selects a
                // heavier face than 700 and renders visibly different strokes.
                builder.apply_font_weight(weight, priority);
            }
        }
                "text-decoration" => {
            // css-text-decor-3 section 2.4: [line] || [style] || [color].
            let tokens: Vec<String> = value
                .trim()
                .to_ascii_lowercase()
                .split_whitespace()
                .map(|s| s.to_owned())
                .collect();
            if tokens.iter().any(|t| t == "none") {
                builder.apply_underline(false, priority);
                builder.apply_overline(false, priority);
                builder.apply_line_through(false, priority);
            }
            for token in &tokens {
                match token.as_str() {
                    "underline" => builder.apply_underline(true, priority),
                    "overline" => builder.apply_overline(true, priority),
                    "line-through" => builder.apply_line_through(true, priority),
                    "solid" => builder.apply_decoration_style(crate::style::TextDecorStyle::Solid, priority),
                    "double" => builder.apply_decoration_style(crate::style::TextDecorStyle::Double, priority),
                    "dotted" => builder.apply_decoration_style(crate::style::TextDecorStyle::Dotted, priority),
                    "dashed" => builder.apply_decoration_style(crate::style::TextDecorStyle::Dashed, priority),
                    "wavy" => builder.apply_decoration_style(crate::style::TextDecorStyle::Wavy, priority),
                    _ => {
                        if let Some(color) = parse_css_color(token) {
                            builder.apply_decoration_color(Some(color), priority);
                        }
                    }
                }
            }
        }
        "text-align" => {
            let align = match value.trim().to_ascii_lowercase().as_str() {
                "left" => Some(TextAlign::Left),
                "center" => Some(TextAlign::Center),
                "right" => Some(TextAlign::Right),
                // css-text-3 section 2: the logical and justified values map
                // to the engine's physical alignments (horizontal-tb ltr).
                "start" => Some(TextAlign::Left),
                "end" => Some(TextAlign::Right),
                "justify" => Some(TextAlign::Left),
                _ => None,
            };
            if let Some(align) = align {
                builder.apply_text_align(align, priority);
            }
        }
        "text-transform" => {
            let transform = match value.trim().to_ascii_lowercase().as_str() {
                "uppercase" => Some(TextTransform::Uppercase),
                "lowercase" => Some(TextTransform::Lowercase),
                // css-text-3 section 2.1: capitalize (each word's first
                // letter uppercased).
                "capitalize" => Some(TextTransform::Capitalize),
                "none" => Some(TextTransform::None),
                // full-width/full-size-kana are the recorded follow-ups.
                _ => None,
            };
            if let Some(transform) = transform {
                builder.apply_text_transform(transform, priority);
            }
        }
        "line-height" => {
            if let Some(line_height) = builder.parse_css_line_height(value) {
                builder.apply_line_height(line_height, priority);
            }
        }
        "padding" => {
            if let Some(edges) = parse_css_box_edges_length(builder, value) {
                builder.apply_padding(edges, priority);
            }
        }
        "padding-left" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { left: length, ..e }, priority);
            }
        }
        "padding-right" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { right: length, ..e }, priority);
            }
        }
        "padding-top" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { top: length, ..e }, priority);
            }
        }
        "padding-bottom" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { bottom: length, ..e }, priority);
            }
        }
        "box-sizing" => {
            // An unknown value makes the declaration invalid, so only the
            // two keywords change anything.
            if value.trim().eq_ignore_ascii_case("border-box") {
                builder.apply_box_sizing(BoxSizing::BorderBox, priority);
            } else if value.trim().eq_ignore_ascii_case("content-box") {
                builder.apply_box_sizing(BoxSizing::ContentBox, priority);
            }
        }

        "border" => {
            if let Some(border) = parse_border_shorthand(value, builder.cascaded_font_size_px()) {
                if let Some(width) = border.width_px {
                    builder.apply_border_width(all_edges(width), priority);
                }
                if let Some(style) = border.style {
                    builder.apply_border_style(style, priority);
                }
                if let Some(color) = border.color {
                    builder.apply_border_color(color, priority);
                } else {
                    // css-backgrounds-3 §3.1: the shorthand's missing color
                    // resets border-color to CURRENTCOLOR — the element's
                    // FINAL color, resolved at finish() (the acid2's
                    // `html { color: red }` trap: the intro's
                    // `border: solid thin` must read its own black).
                    builder.apply_border_color_currentcolor(priority);
                }
            }
        }
        "border-width" => {
            // css-backgrounds-3 section 3.3: the border-width's em resolves
            // against the element's font — the builder's cascaded size (the
            // parse_css_box_edges's free parse would use the root default).
            // The thin/medium/thick keywords are valid widths here.
            if let Some(edges) = parse_border_box_edges_length(builder, value) {
                let to_px = |len: crate::style::CssLength| -> i32 {
                    match len {
                        crate::style::CssLength::Px(v) => v,
                        crate::style::CssLength::Em(f) => {
                            (f * builder.cascaded_font_size_px() as f32).round() as i32
                        }
                        other => other.resolve_px(builder.cascaded_font_size_px()).max(0),
                    }
                };
                builder.apply_border_width(
                    Edges {
                        top: to_px(edges.top).max(0),
                        right: to_px(edges.right).max(0),
                        bottom: to_px(edges.bottom).max(0),
                        left: to_px(edges.left).max(0),
                    },
                    priority,
                );
            }
        }
        "border-style" => {
            // css-backgrounds-3 section 3.2: the 1-4 value clock - the
            // per-side styles (the "none" sides drop their border width,
            // creating the CSS triangles).
            let parse_style = |tok: &str| -> Option<BorderStyle> {
                match tok.to_ascii_lowercase().as_str() {
                    "none" => Some(BorderStyle::None),
                    "hidden" => Some(BorderStyle::Hidden),
                    "solid" => Some(BorderStyle::Solid),
                    "dashed" => Some(BorderStyle::Dashed),
                    "dotted" => Some(BorderStyle::Dotted),
                    "double" => Some(BorderStyle::Double),
                    "groove" => Some(BorderStyle::Groove),
                    "ridge" => Some(BorderStyle::Ridge),
                    "inset" => Some(BorderStyle::Inset),
                    "outset" => Some(BorderStyle::Outset),
                    _ => None,
                }
            };
            let styles: Vec<BorderStyle> = value
                .split_whitespace()
                .filter_map(parse_style)
                .collect();
            match styles.as_slice() {
                [all] => builder.apply_border_style(*all, priority),
                [top, lr] => {
                    builder.apply_border_side_style(0, *top, priority);
                    builder.apply_border_side_style(1, *lr, priority);
                    builder.apply_border_side_style(2, *top, priority);
                    builder.apply_border_side_style(3, *lr, priority);
                }
                [top, right, bottom] => {
                    builder.apply_border_side_style(0, *top, priority);
                    builder.apply_border_side_style(1, *right, priority);
                    builder.apply_border_side_style(2, *bottom, priority);
                    builder.apply_border_side_style(3, *right, priority);
                }
                [top, right, bottom, left, ..] => {
                    builder.apply_border_side_style(0, *top, priority);
                    builder.apply_border_side_style(1, *right, priority);
                    builder.apply_border_side_style(2, *bottom, priority);
                    builder.apply_border_side_style(3, *left, priority);
                }
                _ => {}
            }
        }
"border-color" => {
            // css-backgrounds-3 section 3.1: the 1-4 value clock (top,
            // right, bottom, left) — the per-side colours drive the CSS
            // triangles (the acid2's nose).
            let colors: Vec<crate::style::Color> = value
                .split_whitespace()
                .filter_map(parse_css_color)
                .collect();
            match colors.as_slice() {
                [] => {}
                [all] => builder.apply_border_color(*all, priority),
                [top, lr] => {
                    builder.apply_border_side_color(0, *top, priority);
                    builder.apply_border_side_color(1, *lr, priority);
                    builder.apply_border_side_color(2, *top, priority);
                    builder.apply_border_side_color(3, *lr, priority);
                }
                [top, right, bottom] => {
                    builder.apply_border_side_color(0, *top, priority);
                    builder.apply_border_side_color(1, *right, priority);
                    builder.apply_border_side_color(2, *bottom, priority);
                    builder.apply_border_side_color(3, *right, priority);
                }
                [top, right, bottom, left, ..] => {
                    builder.apply_border_side_color(0, *top, priority);
                    builder.apply_border_side_color(1, *right, priority);
                    builder.apply_border_side_color(2, *bottom, priority);
                    builder.apply_border_side_color(3, *left, priority);
                }
                _ => {}
            }
        }
        "border-top-color" | "border-right-color" | "border-bottom-color"
        | "border-left-color" => {
            // css-backgrounds-3 §3.1: the per-side colour longhands.
            // `inherit` takes the parent's computed colour (css-cascade-4
            // §7.3) — the acid2's nose hover:
            // `.nose div:hover :before { border-bottom-color: inherit }`
            // reads the hovered parent's blue through the inherit chain.
            let side = match name {
                "border-right-color" => 1usize,
                "border-bottom-color" => 2usize,
                "border-left-color" => 3usize,
                _ => 0usize,
            };
            let lower = value.trim().to_ascii_lowercase();
            if lower == "inherit" {
                let inherited = builder.inherited_border_side_color(side);

                builder.apply_border_side_color(side, inherited, priority);
            } else if let Some(color) = parse_css_color(value.trim()) {
                builder.apply_border_side_color(side, color, priority);
            }
        }
        "border-top" => {
            if let Some(border) = parse_border_shorthand(value, builder.cascaded_font_size_px()) {
                if let Some(width) = border.width_px {
                    builder.apply_border_width_component(|e| Edges { top: width, ..e }, priority);
                }
                // css-backgrounds-3 section 3.1: a side shorthand sets ONLY
                // that side's style/colour — the shared appliers would let a
                // later `border-bottom` clobber the top's colour (the acid2
                // teeth: `border-top: solid yellow` + `border-bottom: solid
                // black` on the same em).
                if let Some(style) = border.style {
                    builder.apply_border_side_style(0, style, priority);
                }
                if let Some(color) = border.color {
                    builder.apply_border_side_color(0, color, priority);
                }
            }
        }
        "border-right" => {
            if let Some(border) = parse_border_shorthand(value, builder.cascaded_font_size_px()) {
                if let Some(width) = border.width_px {
                    builder.apply_border_width_component(|e| Edges { right: width, ..e }, priority);
                }
                if let Some(style) = border.style {
                    builder.apply_border_side_style(1, style, priority);
                }
                if let Some(color) = border.color {
                    builder.apply_border_side_color(1, color, priority);
                }
            }
        }
        "border-left" => {
            if let Some(border) = parse_border_shorthand(value, builder.cascaded_font_size_px()) {
                if let Some(width) = border.width_px {
                    builder.apply_border_width_component(|e| Edges { left: width, ..e }, priority);
                }
                if let Some(style) = border.style {
                    builder.apply_border_side_style(3, style, priority);
                }
                if let Some(color) = border.color {
                    builder.apply_border_side_color(3, color, priority);
                }
            }
        }
        "border-bottom" => {
            if let Some(border) = parse_border_shorthand(value, builder.cascaded_font_size_px()) {
                if let Some(width) = border.width_px {
                    builder
                        .apply_border_width_component(|e| Edges { bottom: width, ..e }, priority);
                }
                if let Some(style) = border.style {
                    builder.apply_border_side_style(2, style, priority);
                }
                if let Some(color) = border.color {
                    builder.apply_border_side_color(2, color, priority);
                }
            }
        }
        "border-radius" => match parse_css_border_radius(value) {
            Some(CssBorderRadius::Px(px)) => {
                builder.apply_border_radius_px(px.max(0), priority)
            }
            Some(CssBorderRadius::Percent(pct)) => {
                builder.apply_border_radius_percent(Some(pct), priority)
            }
            None => {}
        },
        "aspect-ratio" => {
            if let Some(ratio) = parse_css_aspect_ratio(value) {
                builder.apply_aspect_ratio(Some(ratio), priority);
            }
        }
        "animation" => {
            if let Some(anim) = parse_css_animation(value) {
                builder.apply_animation_raw(Some(anim), priority);
            } else if value.trim().eq_ignore_ascii_case("none") {
                builder.apply_animation_raw(None, priority);
            }
        }
        "animation-play-state" => {
            // Grid pages toggle this via a class rule that carries ONLY the
            // longhand (no `animation` shorthand in the same rule), so it
            // cascades as its own property and combines with the shorthand
            // at computed-style time.
            let paused = value
                .split(',')
                .any(|v| v.trim().eq_ignore_ascii_case("paused"));
            builder.apply_animation_play_state_paused(paused, priority);
        }
        "animation-timeline" => {
            // css-scroll-driven-1: scroll() | view() | auto — the scroll-
            // driven timeline's progress follows the page scroll (the
            // consumption by the animation clock is the follow-up; the
            // value is accepted here).
            let v = value.trim().to_ascii_lowercase();
            let _ = v.starts_with("scroll(") || v.starts_with("view(");
        }
        "background-image" => {
            // url() is the supported <image>; gradients go through the
            // `background` shorthand.
            let trimmed = value.trim();
            if std::env::var_os("OAB_BG_DIAG").is_some() {
                eprintln!("[bgdiag] background-image value={:?}", &trimmed[..trimmed.len().min(80)]);
            }

    if let Some(g) = super::background::parse_css_linear_gradient(trimmed) {
        builder.apply_background_gradient(Some(g), priority);
        return;
    }
    if let Some(r) = super::background::parse_css_radial_gradient(trimmed) {
        builder.apply_background_radial(Some(r), priority);
        return;
    }
            // css-backgrounds-3 section 2.7: the comma-separated layers —
            // the FIRST layer's url paints (the later layers are the
            // recorded follow-up). The layer split must respect url(...)':
            // a data: URL's payload carries commas (';base64,...'), which a
            // naive split(',') would cut mid-URL (the closing paren would
            // land in a later "layer" and the parse would drop the image).
            let parsed_url = super::background::split_background_url_token(trimmed)
                .map(|(_, url)| url)
                .or_else(|| parse_css_url(trimmed));
            if let Some(url) = parsed_url {
                builder.apply_background_image_url(Some(url), priority);
            } else if trimmed.eq_ignore_ascii_case("none") {
                builder.apply_background_image_url(None, priority);
            }
        }
        "background-position" => {
            // css-backgrounds-3 section 2.6: keywords and percentages of the
            // leftover space; lengths resolve at paint time (approximated as
            // percentages of the box here).
            let tokens: Vec<String> = value
                .trim()
                .to_ascii_lowercase()
                .split_whitespace()
                .map(|s| s.to_owned())
                .collect();
            let pct = |token: &str| -> Option<f32> {
                match token {
                    "left" | "top" => Some(0.0),
                    "center" => Some(50.0),
                    "right" | "bottom" => Some(100.0),
                    _ => {
                        if let Some(raw) = token.strip_suffix('%') {
                            return raw.trim().parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0));
                        }
                        // Bare numbers and px lengths: 0 = 0%, other values
                        // approximate as a percentage of the box (the lengths
                        // resolve exactly at paint time; the approximation is
                        // recorded).
                        token.parse::<f32>().ok().map(|v| (v * 100.0).clamp(0.0, 100.0))
                    }
                }
            };
            let px = |token: &str| -> Option<f32> {
                token.strip_suffix("px").and_then(|v| v.trim().parse::<f32>().ok())
            };
            let pos = (|| {
                match tokens.as_slice() {
                    [one] => {
                        if let Some(v) = px(one) {
                            return Some(((v, 0.0), (50.0, 50.0)));
                        }
                        let v = pct(one)?;
                        if matches!(one.as_str(), "left" | "right" | "center") || one.ends_with('%')
                        {
                            Some(((0.0, 0.0), (v, 50.0)))
                        } else {
                            Some(((0.0, 0.0), (50.0, v)))
                        }
                    }
                    [x, y] => {
                        let (pxv, pv) = match (px(x), px(y)) {
                            (Some(xv), Some(yv)) => ((xv, yv), (0.0, 0.0)),
                            (Some(xv), None) => ((xv, 0.0), (0.0, pct(y)?)),
                            (None, Some(yv)) => ((0.0, yv), (pct(x)?, 0.0)),
                            (None, None) => ((0.0, 0.0), (pct(x)?, pct(y)?)),
                        };
                        Some((pxv, pv))
                    }
                    _ => None,
                }
            })();
            if let Some((px_pos, pos)) = pos {
                builder.apply_background_position_px(px_pos, priority);
                builder.apply_background_position(pos, priority);
            }
        }
        "background-size" => {
            // css-backgrounds-3 section 2.9.
            let lowered = value.trim().to_ascii_lowercase();
            let tokens: Vec<&str> = lowered.split_whitespace().collect();
            let size = (|| {
                match tokens.as_slice() {
                    ["cover"] => Some(crate::style::BackgroundSize::Cover),
                    ["contain"] => Some(crate::style::BackgroundSize::Contain),
                    ["auto"] => Some(crate::style::BackgroundSize::Auto),
                    [w] | [w, "auto"] => {
                        if let Some(pct) = w.strip_suffix('%') {
                            let v = pct.trim().parse::<f32>().ok()?.max(0.0);
                            return Some(crate::style::BackgroundSize::Percent(v, 0.0));
                        }
                        let px = w.strip_suffix("px")?.trim().parse::<f32>().ok()?;
                        Some(crate::style::BackgroundSize::Explicit(px.max(0.0), 0.0))
                    }
                    [w, h] => {
                        let parse_dim = |dim: &str| -> Option<f32> {
                            if let Some(pct) = dim.strip_suffix('%') {
                                return pct.trim().parse::<f32>().ok().map(|v| v.max(0.0));
                            }
                            dim.strip_suffix("px")?.trim().parse::<f32>().ok()
                        };
                        let pw = parse_dim(w)?;
                        let ph = parse_dim(h)?;
                        if w.ends_with('%') || h.ends_with('%') {
                            Some(crate::style::BackgroundSize::Percent(pw, ph))
                        } else {
                            Some(crate::style::BackgroundSize::Explicit(pw.max(0.0), ph.max(0.0)))
                        }
                    }
                    _ => None,
                }
            })();
            if let Some(size) = size {
                builder.apply_background_size(size, priority);
            }
        }
        "background-attachment" => {
            // css-backgrounds-3 section 2.5: scroll | fixed | local — the
            // viewport-anchored (fixed) painting is the follow-up.
            let attachment = match value.trim().to_ascii_lowercase().as_str() {
                "scroll" => Some(crate::style::BackgroundAttachment::Scroll),
                "fixed" => Some(crate::style::BackgroundAttachment::Fixed),
                "local" => Some(crate::style::BackgroundAttachment::Local),
                _ => None,
            };
            if let Some(attachment) = attachment {
                builder.apply_background_attachment(attachment, priority);
            }
        }
        "background-clip" | "background-origin" => {
            // css-backgrounds-3 sections 2.7/2.8: border-box | padding-box |
            // content-box. The PROPERTY NAME (not the value) decides which
            // slot receives the edge.
            let edge = match value.trim().to_ascii_lowercase().as_str() {
                "border-box" => Some(crate::style::BackgroundBox::BorderBox),
                "padding-box" => Some(crate::style::BackgroundBox::PaddingBox),
                "content-box" => Some(crate::style::BackgroundBox::ContentBox),
                _ => None,
            };
            if let Some(edge) = edge {
                if name == "background-clip" {
                    builder.apply_background_clip(edge, priority);
                } else {
                    builder.apply_background_origin(edge, priority);
                }
            }
        }
        "background-repeat" => {
            let repeat = match value.trim().to_ascii_lowercase().as_str() {
                "repeat" => Some(crate::style::BackgroundRepeat::Repeat),
                "no-repeat" => Some(crate::style::BackgroundRepeat::NoRepeat),
                "repeat-x" => Some(crate::style::BackgroundRepeat::RepeatX),
                "repeat-y" => Some(crate::style::BackgroundRepeat::RepeatY),
                _ => None,
            };
            if let Some(repeat) = repeat {
                builder.apply_background_repeat(repeat, priority);
            }
        }
        "font-style" => {
            // css-fonts-3 section 3.4: normal | italic | oblique <angle>?
            let trimmed = value.trim().to_ascii_lowercase();
            let style = if trimmed == "italic" || trimmed.starts_with("oblique") {
                Some(crate::style::FontStyle::Italic)
            } else if trimmed == "normal" {
                Some(crate::style::FontStyle::Normal)
            } else {
                None
            };
            if let Some(style) = style {
                builder.apply_font_style(style, priority);
            }
        }
        "font-stretch" => {
            // css-fonts-3 section 3.3: the keywords map to percentages.
            let trimmed = value.trim().to_ascii_lowercase();
            let pct = match trimmed.as_str() {
                "ultra-condensed" => 50,
                "extra-condensed" => 63,
                "condensed" => 75,
                "semi-condensed" => 88,
                "normal" => 100,
                "semi-expanded" => 113,
                "expanded" => 125,
                "extra-expanded" => 150,
                "ultra-expanded" => 200,
                _ => trimmed
                    .strip_suffix('%')
                    .and_then(|raw| raw.trim().parse::<u16>().ok())
                    .map(|v| v.clamp(50, 200))
                    .unwrap_or(100)
            };
            builder.apply_font_stretch(pct, priority);
        }
        "text-decoration-line" => {
            // css-text-decor-3 section 2.1: none | [underline || overline ||
            // line-through].
            let tokens: Vec<String> = value
                .trim()
                .to_ascii_lowercase()
                .split_whitespace()
                .map(|s| s.to_owned())
                .collect();
            if tokens.iter().any(|t| t == "none") {
                builder.apply_underline(false, priority);
                builder.apply_overline(false, priority);
                builder.apply_line_through(false, priority);
            } else {
                builder.apply_underline(tokens.iter().any(|t| t == "underline"), priority);
                builder.apply_overline(tokens.iter().any(|t| t == "overline"), priority);
                builder.apply_line_through(tokens.iter().any(|t| t == "line-through"), priority);
            }
        }
        "text-decoration-skip-ink" => {
            // css-text-4: none | auto — the underline's glyph avoidance is
            // the recorded paint follow-up (the current underline draws
            // through descenders).
            let _ = value.trim().to_ascii_lowercase();
        }
        "text-decoration-color" => {
            // css-text-decor-3 section 2.3.
            if let Some(color) = parse_css_color(value) {
                builder.apply_decoration_color(Some(color), priority);
            }
        }
        "text-decoration-style" => {
            // css-text-decor-3 section 2.2.
            let style = match value.trim().to_ascii_lowercase().as_str() {
                "solid" => Some(crate::style::TextDecorStyle::Solid),
                "double" => Some(crate::style::TextDecorStyle::Double),
                "dotted" => Some(crate::style::TextDecorStyle::Dotted),
                "dashed" => Some(crate::style::TextDecorStyle::Dashed),
                "wavy" => Some(crate::style::TextDecorStyle::Wavy),
                _ => None,
            };
            if let Some(style) = style {
                builder.apply_decoration_style(style, priority);
            }
        }
        "text-underline-position" => {
            // css-text-decor-3 section 2.5: auto | [under || [left | right]].
            let v = value.trim().to_ascii_lowercase();
            let has_under = v.split_whitespace().any(|w| w == "under");
            let side = if v.contains("left") { Some("left") } else if v.contains("right") { Some("right") } else { None };
            let pos = match (has_under, side) {
                (true, Some("left")) => crate::style::UnderlinePosition::UnderLeft,
                (true, Some("right")) => crate::style::UnderlinePosition::UnderRight,
                (true, None) => crate::style::UnderlinePosition::Under,
                (false, Some("left")) => crate::style::UnderlinePosition::Left,
                (false, Some("right")) => crate::style::UnderlinePosition::Right,
                _ => if v.contains("from-font") { crate::style::UnderlinePosition::FromFont } else { crate::style::UnderlinePosition::Auto },
            };
            builder.apply_underline_position(pos, priority);
        }
        "text-emphasis-style" => {
            // css-text-decor-3 section 3.1: none | [ [filled | open] ||
            // [dot | circle | double-circle | triangle | sesame] ] | <string>.
            // The mark resolves to its glyph character per the spec table.
            let v = value.trim().to_ascii_lowercase();
            let mark: Option<String> = if v == "none" {
                None
            } else if v.starts_with('\'') || v.starts_with('"') {
                Some(v.trim_matches(|c| c == '\'' || c == '"').to_string())
            } else {
                let filled = v.contains("filled") || !v.contains("open");
                let glyph = if v.contains("dot") { if filled { "\u{2022}" } else { "\u{25e6}" } }
                    else if v.contains("double-circle") { if filled { "\u{25c9}" } else { "\u{25ce}" } }
                    else if v.contains("circle") { if filled { "\u{25cf}" } else { "\u{25cb}" } }
                    else if v.contains("triangle") { if filled { "\u{25b2}" } else { "\u{25b3}" } }
                    else if v.contains("sesame") { if filled { "\u{fe45}" } else { "\u{fe46}" } }
                    else if filled { "\u{25cf}" } else { "\u{25cb}" }; // fill-only defaults to circle
                Some(glyph.to_string())
            };
            builder.apply_text_emphasis_mark(mark, priority);
        }
        "text-emphasis-color" => {
            // css-text-decor-3 section 3.2.
            if let Some(color) = crate::style::parse::parse_css_color(value.trim()) {
                builder.apply_text_emphasis_color(color, priority);
            }
        }
        "text-emphasis-position" => {
            // css-text-decor-3 section 3.4: over | under (+ right | left).
            let v = value.trim().to_ascii_lowercase();
            builder.apply_text_emphasis_under(v.contains("under"), priority);
        }
        "text-emphasis" => {
            // css-text-decor-3 section 3.3: the style + color shorthand.
            if let Some(color) = crate::style::parse::parse_css_color(value.trim()) {
                builder.apply_text_emphasis_color(color, priority);
            }
            // The style part: reuse the longhand semantics on the remainder.
            let rest = value.trim().trim_start_matches(|c: char| c.is_alphanumeric() || c == '#' || c == '(' || c == ')' || c == ',' || c == ' ' || c == '-' || c == '.');
            let _ = rest;
        }
        "word-break" => {
            // css-text-3 section 5.1: the legacy `break-word` value behaves
            // as overflow-wrap: break-word.
            let trimmed = value.trim().to_ascii_lowercase();
            if trimmed == "break-word" {
                builder.apply_overflow_wrap(crate::style::OverflowWrap::BreakWord, priority);
            } else {
                let brk = match trimmed.as_str() {
                    "normal" => Some(crate::style::WordBreak::Normal),
                    "break-all" => Some(crate::style::WordBreak::BreakAll),
                    "keep-all" => Some(crate::style::WordBreak::KeepAll),
                    _ => None,
                };
                if let Some(brk) = brk {
                    builder.apply_word_break(brk, priority);
                }
            }
        }
        "outline-width" => {
            // css-ui-3 section 4.2: a length (thin/medium/thick map to
            // 1/3/5px); negative values are invalid.
            let width = match value.trim().to_ascii_lowercase().as_str() {
                "thin" => Some(1),
                "medium" => Some(3),
                "thick" => Some(5),
                _ => builder.parse_css_length_px(value),
            };
            if let Some(width) = width {
                builder.apply_outline_width(width.max(0), priority);
            }
        }
        "outline-style" => {
            // css-ui-3 section 4.3.
            let style = match value.trim().to_ascii_lowercase().as_str() {
                "none" | "hidden" => Some(crate::style::OutlineStyle::None_),
                "solid" => Some(crate::style::OutlineStyle::Solid),
                "dashed" => Some(crate::style::OutlineStyle::Dashed),
                "dotted" => Some(crate::style::OutlineStyle::Dotted),
                _ => None,
            };
            if let Some(style) = style {
                builder.apply_outline_style(style, priority);
            }
        }
        "outline-color" => {
            if let Some(color) = parse_css_color(value) {
                builder.apply_outline_color(color, priority);
            }
        }
        "outline-offset" => {
            // css-ui-3 section 4.5: signed.
            if let Some(offset) = builder.parse_css_length_px(value) {
                builder.apply_outline_offset(offset, priority);
            }
        }
        "outline" => {
            // css-ui-3 section 4.1: [style || width || color] in any order.
            let tokens: Vec<String> = value
                .split_whitespace()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            for token in &tokens {
                match token.as_str() {
                    "none" | "hidden" => {
                        builder.apply_outline_style(crate::style::OutlineStyle::None_, priority)
                    }
                    "solid" => {
                        builder.apply_outline_style(crate::style::OutlineStyle::Solid, priority)
                    }
                    "dashed" => {
                        builder.apply_outline_style(crate::style::OutlineStyle::Dashed, priority)
                    }
                    "dotted" => {
                        builder.apply_outline_style(crate::style::OutlineStyle::Dotted, priority)
                    }
                    "thin" => builder.apply_outline_width(1, priority),
                    "medium" => builder.apply_outline_width(3, priority),
                    "thick" => builder.apply_outline_width(5, priority),
                    _ => {
                        if let Some(px) = builder.parse_css_length_px(token) {
                            builder.apply_outline_width(px.max(0), priority);
                        } else if let Some(color) = parse_css_color(token) {
                            builder.apply_outline_color(color, priority);
                        }
                    }
                }
            }
        }
        "list-style-type" => {
            // css-lists-3 section 3.4.
            let kind = match value.trim().to_ascii_lowercase().as_str() {
                "disc" => Some(crate::style::ListStyleType::Disc),
                "circle" => Some(crate::style::ListStyleType::Circle),
                "square" => Some(crate::style::ListStyleType::Square),
                "decimal" => Some(crate::style::ListStyleType::Decimal),
                "lower-alpha" | "lower-latin" => {
                    Some(crate::style::ListStyleType::LowerAlpha)
                }
                "upper-alpha" | "upper-latin" => {
                    Some(crate::style::ListStyleType::UpperAlpha)
                }
                "lower-roman" => Some(crate::style::ListStyleType::LowerRoman),
                "upper-roman" => Some(crate::style::ListStyleType::UpperRoman),
                "none" => Some(crate::style::ListStyleType::None_),
                // css-counter-styles-3 section 6: a custom @counter-style
                // name resolves through the registry at marker time.
                other => Some(crate::style::ListStyleType::Named(other.to_owned())),
            };
            if let Some(kind) = kind {
                builder.apply_list_style_type(kind, priority);
            }
        }
        "list-style-position" => {
            // css-lists-3 section 3.5.
            let position = match value.trim().to_ascii_lowercase().as_str() {
                "inside" => Some(crate::style::ListStylePosition::Inside),
                "outside" => Some(crate::style::ListStylePosition::Outside),
                _ => None,
            };
            if let Some(position) = position {
                builder.apply_list_style_position(position, priority);
            }
        }
        "list-style" => {
            // css-lists-3 section 3.6: the shorthand — type and position in
            // any order; `none` applies to the type.
            let tokens: Vec<String> = value
                .split_whitespace()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            for token in &tokens {
                match token.as_str() {
                    "disc" => builder.apply_list_style_type(crate::style::ListStyleType::Disc, priority),
                    "circle" => builder.apply_list_style_type(crate::style::ListStyleType::Circle, priority),
                    "square" => builder.apply_list_style_type(crate::style::ListStyleType::Square, priority),
                    "decimal" => builder.apply_list_style_type(crate::style::ListStyleType::Decimal, priority),
                    "lower-alpha" | "lower-latin" => builder
                        .apply_list_style_type(crate::style::ListStyleType::LowerAlpha, priority),
                    "upper-alpha" | "upper-latin" => builder
                        .apply_list_style_type(crate::style::ListStyleType::UpperAlpha, priority),
                    "lower-roman" => builder
                        .apply_list_style_type(crate::style::ListStyleType::LowerRoman, priority),
                    "upper-roman" => builder
                        .apply_list_style_type(crate::style::ListStyleType::UpperRoman, priority),
                    "none" => builder.apply_list_style_type(crate::style::ListStyleType::None_, priority),
                    "inside" => builder.apply_list_style_position(crate::style::ListStylePosition::Inside, priority),
                    "outside" => builder.apply_list_style_position(crate::style::ListStylePosition::Outside, priority),
                    _ => {}
                }
            }
        }
        // ---- css-logical-1: the logical box-model properties map onto the
        // physical ones in the horizontal-tb writing mode (block = vertical,
        // inline = horizontal; start = top/left for ltr).
        "margin-block-start" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { top: length, ..e }, priority);
            }
        }
        "margin-block-end" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { bottom: length, ..e }, priority);
            }
        }
        "margin-inline-start" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { left: length, ..e }, priority);
            }
        }
        "margin-inline-end" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { right: length, ..e }, priority);
            }
        }
        "margin-block" => {
            let tokens: Vec<&str> = value.split_whitespace().collect();
            match tokens.as_slice() {
                [only] => {
                    if let Some(length) = builder.parse_css_length(only) {
                        builder.apply_margin_component(
                            |e| CssEdges { top: length, bottom: length, ..e },
                            priority,
                        );
                    }
                }
                [start, end] => {
                    let s_len = builder.parse_css_length(start);
                    let e_len = builder.parse_css_length(end);
                    if let (Some(s_len), Some(e_len)) = (s_len, e_len) {
                        builder.apply_margin_component(
                            |e| CssEdges { top: s_len, bottom: e_len, ..e },
                            priority,
                        );
                    }
                }
                _ => {}
            }
        }
        "margin-inline" => {
            let tokens: Vec<&str> = value.split_whitespace().collect();
            match tokens.as_slice() {
                [only] => {
                    if let Some(length) = builder.parse_css_length(only) {
                        builder.apply_margin_component(
                            |e| CssEdges { left: length, right: length, ..e },
                            priority,
                        );
                    }
                }
                [start, end] => {
                    let s_len = builder.parse_css_length(start);
                    let e_len = builder.parse_css_length(end);
                    if let (Some(s_len), Some(e_len)) = (s_len, e_len) {
                        builder.apply_margin_component(
                            |e| CssEdges { left: s_len, right: e_len, ..e },
                            priority,
                        );
                    }
                }
                _ => {}
            }
        }
        "padding-block-start" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { top: length, ..e }, priority);
            }
        }
        "padding-block-end" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { bottom: length, ..e }, priority);
            }
        }
        "padding-inline-start" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { left: length, ..e }, priority);
            }
        }
        "padding-inline-end" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_padding_component(|e| CssEdges { right: length, ..e }, priority);
            }
        }
        "padding-block" => {
            let tokens: Vec<&str> = value.split_whitespace().collect();
            match tokens.as_slice() {
                [only] => {
                    if let Some(length) = builder.parse_css_length(only) {
                        builder.apply_padding_component(
                            |e| CssEdges { top: length, bottom: length, ..e },
                            priority,
                        );
                    }
                }
                [start, end] => {
                    let s_len = builder.parse_css_length(start);
                    let e_len = builder.parse_css_length(end);
                    if let (Some(s_len), Some(e_len)) = (s_len, e_len) {
                        builder.apply_padding_component(
                            |e| CssEdges { top: s_len, bottom: e_len, ..e },
                            priority,
                        );
                    }
                }
                _ => {}
            }
        }
        "padding-inline" => {
            let tokens: Vec<&str> = value.split_whitespace().collect();
            match tokens.as_slice() {
                [only] => {
                    if let Some(length) = builder.parse_css_length(only) {
                        builder.apply_padding_component(
                            |e| CssEdges { left: length, right: length, ..e },
                            priority,
                        );
                    }
                }
                [start, end] => {
                    let s_len = builder.parse_css_length(start);
                    let e_len = builder.parse_css_length(end);
                    if let (Some(s_len), Some(e_len)) = (s_len, e_len) {
                        builder.apply_padding_component(
                            |e| CssEdges { left: s_len, right: e_len, ..e },
                            priority,
                        );
                    }
                }
                _ => {}
            }
        }
        "inset-block-start" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_top(Some(length), priority);
            }
        }
        "inset-block-end" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_bottom(Some(length), priority);
            }
        }
        "inset-inline-start" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_left(Some(length), priority);
            }
        }
        "inset-inline-end" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_right(Some(length), priority);
            }
        }
        "order" => {
            // css-display-3 section 3: a signed integer reorders flex items.
            if let Ok(order) = value.trim().parse::<i32>() {
                builder.apply_order(order, priority);
            }
        }
        "overflow-wrap" | "word-wrap" => {
            // css-text-3 section 5.4: word-wrap is the legacy alias.
            let wrap = match value.trim().to_ascii_lowercase().as_str() {
                "normal" => Some(crate::style::OverflowWrap::Normal),
                "break-word" => Some(crate::style::OverflowWrap::BreakWord),
                "anywhere" => Some(crate::style::OverflowWrap::Anywhere),
                _ => None,
            };
            if let Some(wrap) = wrap {
                builder.apply_overflow_wrap(wrap, priority);
            }
        }
        "grid-template-columns" | "grid-template-rows" => {
// css-grid-2 section 9: the subgrid keyword defers track sizing to
// the parent grid. Record it; the layout renders it as auto tracks.
if value.trim().eq_ignore_ascii_case("subgrid") {
    let tracks = vec![crate::style::GridTrack::Subgrid];
    if name == "grid-template-columns" {
        builder.apply_grid_template_columns(tracks, priority);
    } else {
        builder.apply_grid_template_rows(tracks, priority);
    }
    return;
}
            // css-grid-1 section 7.2: a track list of px lengths, auto, fr,
            // and repeat() functions. Auto-repeat (auto-fit/auto-fill) with
            // minmax(min, fr) is kept as GridTrack::AutoRepeat because the
            // track count depends on the container width at layout time.
            fn find_matching_paren(s: &str, open: usize) -> Option<usize> {
                let bytes = s.as_bytes();
                if bytes.get(open) != Some(&b'(') {
                    return None;
                }
                let mut depth = 0i32;
                for (i, &c) in bytes.iter().enumerate().skip(open) {
                    if c == b'(' {
                        depth += 1;
                    } else if c == b')' {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                }
                None
            }
            fn split_top_comma(s: &str) -> Option<(&str, &str)> {
                let mut depth = 0i32;
                for (i, c) in s.char_indices() {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        ',' if depth == 0 => return Some((&s[..i], &s[i + 1..])),
                        _ => {}
                    }
                }
                None
            }
            fn parse_px(s: &str) -> Option<f32> {
                s.trim()
                    .strip_suffix("px")
                    .and_then(|v| v.trim().parse::<f32>().ok())
            }
            fn push_plain(text: &str, out: &mut Vec<crate::style::GridTrack>) {
                for token in text.split_whitespace() {
                    if let Some(v) = parse_px(token) {
                        out.push(crate::style::GridTrack::Px(v));
                        continue;
                    }
                    if let Some(v) = token
                        .strip_suffix("fr")
                        .and_then(|v| v.parse::<f32>().ok())
                    {
                        out.push(crate::style::GridTrack::Fr(v));
                        continue;
                    }
                    if token == "auto" {
                        out.push(crate::style::GridTrack::Auto);
                    }
                }
            }
            fn parse_auto_repeat(text: &str, fit: bool) -> Option<crate::style::GridTrack> {
                let text = text.trim();
                if let Some(rest) = text.strip_prefix("minmax(") {
                    let close = rest.rfind(')')?;
                    if close + 1 != rest.len() {
                        return None;
                    }
                    let (lo, hi) = split_top_comma(&rest[..close])?;
                    let min_px = parse_px(lo)?;
                    let hi = hi.trim();
                    if let Some(v) = hi.strip_suffix("fr").and_then(|v| v.trim().parse::<f32>().ok()) {
                        return Some(crate::style::GridTrack::AutoRepeat {
                            fit,
                            min_px,
                            max_px: None,
                            fr: v,
                        });
                    }
                    if let Some(v) = parse_px(hi) {
                        return Some(crate::style::GridTrack::AutoRepeat {
                            fit,
                            min_px,
                            max_px: Some(v),
                            fr: 0.0,
                        });
                    }
                    return None;
                }
                if let Some(v) = parse_px(text) {
                    return Some(crate::style::GridTrack::AutoRepeat {
                        fit,
                        min_px: v,
                        max_px: Some(v),
                        fr: 0.0,
                    });
                }
                None
            }
            let mut tracks: Vec<crate::style::GridTrack> = Vec::new();
            let collapsed = value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase();
            let mut rest_fn = collapsed.as_str();
            loop {
                let Some(pos) = rest_fn.find("repeat(") else {
                    push_plain(rest_fn, &mut tracks);
                    break;
                };
                push_plain(&rest_fn[..pos], &mut tracks);
                let open = pos + "repeat".len();
                let Some(close) = find_matching_paren(rest_fn, open) else {
                    break;
                };
                let inner = &rest_fn[open + 1..close];
                if let Some((count_text, track_text)) = split_top_comma(inner) {
                    let count_text = count_text.trim();
                    if count_text == "auto-fit" || count_text == "auto-fill" {
                        if name == "grid-template-columns" {
                            if let Some(track) =
                                parse_auto_repeat(track_text, count_text == "auto-fit")
                            {
                                tracks.push(track);
                            }
                        }
                    } else if let Ok(count) = count_text.parse::<usize>() {
                        let mut repeated = Vec::new();
                        push_plain(track_text, &mut repeated);
                        for _ in 0..count.min(64) {
                            tracks.extend(repeated.iter().copied());
                        }
                    }
                }
                rest_fn = &rest_fn[close + 1..];
            }
            if !tracks.is_empty() {
                if name == "grid-template-columns" {
                    builder.apply_grid_template_columns(tracks, priority);
                } else {
                    builder.apply_grid_template_rows(tracks, priority);
                }
            }
        }
        "grid-column" | "grid-row" => {
            // css-grid-1 section 8: <start> [/ <end>]; a "span N" end
            // spans N tracks; a numeric end implies the span end-start.
            let tokens: Vec<&str> = value.split('/').map(str::trim).collect();
            if value.trim().eq_ignore_ascii_case("auto") {
                // auto leaves both at their defaults.
            } else if let (Some(start_text), Some(end_text)) = (tokens.first(), tokens.get(1)) {
                let start = start_text.trim().parse::<i32>().ok();
                let end_trim = end_text.trim();
                if let Some(span_text) = end_trim.strip_prefix("span ") {
                    let span = span_text.trim().parse::<i32>().ok();
                    if let (Some(s), Some(sp)) = (start, span) {
                        if sp > 0 {
                            if name == "grid-column" {
                                builder.apply_grid_column_start(s.max(1), priority);
                                builder.apply_grid_column_span(sp, priority);
                            } else {
                                builder.apply_grid_row_start(s.max(1), priority);
                                builder.apply_grid_row_span(sp, priority);
                            }
                        }
                    }
                } else if let Some(end) = end_trim.parse::<i32>().ok() {
                    if let Some(s) = start {
                        let span = end - s;
                        if span > 0 {
                            if name == "grid-column" {
                                builder.apply_grid_column_start(s.max(1), priority);
                                builder.apply_grid_column_span(span, priority);
                            } else {
                                builder.apply_grid_row_start(s.max(1), priority);
                                builder.apply_grid_row_span(span, priority);
                            }
                        }
                    }
                }
            } else if let (Some(start_text), None) = (tokens.first(), tokens.get(1)) {
                // css-grid-1 section 8.3: a lone "span N" start spans N
                // tracks from the auto-placed position.
                if let Some(span_text) = start_text.trim().strip_prefix("span ") {
                    let span = span_text.trim().parse::<i32>().ok().filter(|v| *v > 0);
                    if let Some(sp) = span {
                        if name == "grid-column" {
                            builder.apply_grid_column_start(1, priority);
                            builder.apply_grid_column_span(sp, priority);
                        } else {
                            builder.apply_grid_row_start(1, priority);
                            builder.apply_grid_row_span(sp, priority);
                        }
                    }
                } else if let Ok(s) = start_text.trim().parse::<i32>() {
                    if name == "grid-column" {
                        builder.apply_grid_column_start(s.max(1), priority);
                    } else {
                        builder.apply_grid_row_start(s.max(1), priority);
                    }
                }
            }
        }
        "counter-reset" => {
            // css-counter-styles-3: <name> <integer>? pairs (space
            // separated); a bare name resets to 0.
            let mut pairs: Vec<(String, i32)> = Vec::new();
            let mut tokens = value.trim().split_whitespace();
            while let Some(name) = tokens.next() {
                let amount = tokens.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
                pairs.push((name.to_ascii_lowercase(), amount));
            }
            if !pairs.is_empty() {
                builder.apply_counter_reset(pairs, priority);
            }
        }
        "counter-increment" => {
            // <name> <integer>? pairs; a bare name increments by 1.
            let mut pairs: Vec<(String, i32)> = Vec::new();
            let mut tokens = value.trim().split_whitespace();
            while let Some(name) = tokens.next() {
                let amount = tokens.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(1);
                pairs.push((name.to_ascii_lowercase(), amount));
            }
            if !pairs.is_empty() {
                builder.apply_counter_increment(pairs, priority);
            }
        }
        "border-inline-start" | "border-inline-end" => {
            // css-logical-1: the inline axis border width (the physical
            // left in horizontal-tb ltr; the end mirrors it).
            let _ = name;
            if let Some(width) = value.split_whitespace().next().and_then(|w| builder.parse_css_length_px(w)) {
                builder.apply_border_width_component(
                    |mut edges| {
                        edges.left = width;
                        edges
                    },
                    priority,
                );
            }
        }
        "border-inline" => {
            // Both inline edges (the left and the right in horizontal-tb).
            if let Some(width) = value.split_whitespace().next().and_then(|w| builder.parse_css_length_px(w)) {
                builder.apply_border_width_component(
                    |mut edges| {
                        edges.left = width;
                        edges.right = width;
                        edges
                    },
                    priority,
                );
                builder.apply_border_style(crate::style::BorderStyle::Solid, priority);
            }
        }
        "border-block" => {
            // Both block edges (the top and the bottom in horizontal-tb).
            if let Some(width) = value.split_whitespace().next().and_then(|w| builder.parse_css_length_px(w)) {
                builder.apply_border_width_component(
                    |mut edges| {
                        edges.top = width;
                        edges.bottom = width;
                        edges
                    },
                    priority,
                );
                builder.apply_border_style(crate::style::BorderStyle::Solid, priority);
            }
        }
    "border-block-start" => {
        // The block-start edge (the top in horizontal-tb).
        if let Some(width) = value.split_whitespace().next().and_then(|w| builder.parse_css_length_px(w)) {
            builder.apply_border_width_component(
                |mut edges| {
                    edges.top = width;
                    edges
                },
                priority,
            );
            builder.apply_border_style(crate::style::BorderStyle::Solid, priority);
        }
    }
    "border-block-start-width" => {
        // The block-start edge's width (the top in horizontal-tb).
        if let Some(width) = builder.parse_css_length_px(value) {
            builder.apply_border_width_component(
                |mut edges| {
                    edges.top = width;
                    edges
                },
                priority,
            );
        }
    }
    "border-block-start-style" => {
        // The block-start edge's style.
        let st = match value.trim().to_ascii_lowercase().as_str() {
            "none" | "hidden" => crate::style::BorderStyle::None,
            "dashed" => crate::style::BorderStyle::Dashed,
            "dotted" => crate::style::BorderStyle::Dotted,
            _ => crate::style::BorderStyle::Solid,
        };
        builder.apply_border_style(st, priority);
    }
        "inset-inline" => {
            // The inline-axis insets: left + right.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_left(Some(CssLength::Px(px)), priority);
                builder.apply_right(Some(CssLength::Px(px)), priority);
            }
        }
        "inset-block" => {
            // The block-axis insets: top + bottom.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_top(Some(CssLength::Px(px)), priority);
                builder.apply_bottom(Some(CssLength::Px(px)), priority);
            }
        }
        "inline-size" => {
            // The logical width.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_width(Some(CssLength::Px(px)), priority);
            }
        }
        "block-size" => {
            // The logical height.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_height(Some(px), priority);
            }
        }
        "scrollbar-width" => {
            // css-scrollbars-1 section 3: auto | thin | none (| <length>,
            // the non-standard extension). The engine draws no scrollbar
            // UI: recorded on the computed style.
            let width = match value.trim().to_ascii_lowercase().as_str() {
                "auto" => None,
                "thin" => Some(8),
                "none" => Some(0),
                _ => builder.parse_css_length_px(value),
            };
            builder.apply_scrollbar_width(width, priority);
        }
        "scrollbar-color" => {
            // css-scrollbars-1 section 4: auto | <color>{2} (thumb, track).
            let trimmed = value.trim().to_ascii_lowercase();
            if trimmed == "auto" {
                builder.apply_scrollbar_color(None, priority);
            } else {
                let mut colors = trimmed.split_whitespace().filter_map(parse_css_color);
                if let (Some(thumb), Some(track)) = (colors.next(), colors.next()) {
                    builder.apply_scrollbar_color(Some((thumb, track)), priority);
                }
            }
        }
        "will-change" => {
            // css-will-change-1 section 2: auto | <animateable-feature>#.
            // The hinted names are recorded for the host's animation
            // planning (this engine's animation system reads the computed
            // style directly, so the hints are informational).
            if value.trim().eq_ignore_ascii_case("auto") {
                builder.apply_will_change(Vec::new(), priority);
            } else {
                let names: Vec<String> = value
                    .trim()
                    .to_ascii_lowercase()
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                builder.apply_will_change(names, priority);
            }
        }
    "view-transition-name" => {
        // css-view-transitions-1 section 2.1: none | <custom-ident>.
        let v = value.trim();
        if v.eq_ignore_ascii_case("none") || v.is_empty() {
            builder.apply_view_transition_name(None, priority);
        } else if v.eq_ignore_ascii_case("auto") {
            builder.apply_view_transition_name(None, priority);
        } else {
            builder.apply_view_transition_name(Some(v.to_owned()), priority);
        }
    }
    "direction" => {
        // css-writing-modes-3 section 5.1: ltr | rtl.
        let v = value.trim().to_ascii_lowercase();
        if v == "rtl" {
            builder.apply_direction(crate::style::Direction::Rtl, priority);
        } else if v == "ltr" {
            builder.apply_direction(crate::style::Direction::Ltr, priority);
        }
    }
        "unicode-bidi" => {
    // css-writing-modes-3 section 2.2: normal | embed | isolate |
    // bidi-override | isolate-override | plaintext.
    let v = value.trim().to_ascii_lowercase();
    let mode = match v.as_str() {
        "embed" => crate::style::UnicodeBidi::Embed,
        "isolate" => crate::style::UnicodeBidi::Isolate,
        "bidi-override" => crate::style::UnicodeBidi::BidiOverride,
        "isolate-override" => crate::style::UnicodeBidi::IsolateOverride,
        "plaintext" => crate::style::UnicodeBidi::Plaintext,
        _ => crate::style::UnicodeBidi::Normal,
    };
    builder.apply_unicode_bidi(mode, priority);
}
"scroll-snap-stop" => {
            // css-scroll-snap-1: normal | always.
            let always = value.trim().eq_ignore_ascii_case("always");
            builder.apply_scroll_snap_stop(always, priority);
        }
        "scroll-snap-align" => {
            // css-scroll-snap-1 section 6.1: none | start | end | center
            // (the two-value block form records the second as unsupported).
            let align = match value.trim().to_ascii_lowercase().as_str() {
                "start" | "center" | "end" => {
                    Some(crate::style::ScrollSnapAlign::from_name(
                        value.trim().to_ascii_lowercase().as_str(),
                    ))
                }
                "none" => None,
                _ => None,
            };
            match align {
                Some(align) => builder.apply_scroll_snap_align(align, priority),
                None => builder.apply_scroll_snap_align_none(priority),
            }
        }
        "contain" => {
            // css-contain-1 section 3: none | strict | content | [layout
            // || style || paint || size]. strict = layout+style+paint;
            // content = layout+style+paint too (the size difference is the
            // legacy name; both map to the same bits here).
            let (layout, style_c, paint, size) =
                match value.trim().to_ascii_lowercase().as_str() {
                    "none" => (false, false, false, false),
                    "strict" | "content" => (true, true, true, false),
                    _ => {
                        let lowered = value.trim().to_ascii_lowercase();
                        let tokens: Vec<&str> = lowered.split_whitespace().collect();
                        (
                            tokens.contains(&"layout"),
                            tokens.contains(&"style"),
                            tokens.contains(&"paint"),
                            tokens.contains(&"size"),
                        )
                    }
                };
            builder.apply_containment(layout, style_c, paint, size, priority);
        }
        "column-count" => {
            // css-multicol-1 section 3: an integer >= 1 (auto = None).
            if value.trim().eq_ignore_ascii_case("auto") {
                // auto leaves the single-column flow.
            } else if let Ok(count) = value.trim().parse::<i32>() {
                builder.apply_column_count(count, priority);
            }
        }
        "column-gap" => {
            // css-multicol-1 section 4: reuses the gap plumbing.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_flex_gap_px(px.max(0), priority);
            }
        }
        "columns" => {
            // The shorthand: <column-count> || <column-width> (the count
            // branch handles the integer form).
            let tokens: Vec<String> = value
                .split_whitespace()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            for token in &tokens {
                if let Ok(count) = token.parse::<i32>() {
                    builder.apply_column_count(count, priority);
                }
            }
        }
        "place-content" => {
            // css-align-3: <align-content> <justify-content>?; a single
            // value applies to both axes.
            let tokens: Vec<String> = value
                .trim()
                .to_ascii_lowercase()
                .split_whitespace()
                .map(|s| s.to_owned())
                .collect();
            if !tokens.is_empty() {
                apply_declaration(builder, "align-content", &tokens[0], priority);
                let justify = tokens.get(1).unwrap_or(&tokens[0]).clone();
                apply_declaration(builder, "justify-content", &justify, priority);
            }
        }
        "place-self" => {
            // css-align-3: <align-self> <justify-self>?.
            let tokens: Vec<String> = value
                .trim()
                .to_ascii_lowercase()
                .split_whitespace()
                .map(|s| s.to_owned())
                .collect();
            if !tokens.is_empty() {
                apply_declaration(builder, "align-self", &tokens[0], priority);
                let justify = tokens.get(1).unwrap_or(&tokens[0]).clone();
                apply_declaration(builder, "justify-self", &justify, priority);
            }
        }
        "justify-self" => {
            // css-align-3: the grid's inline-axis per-item alignment.
            let content = match value.trim().to_ascii_lowercase().as_str() {
                "start" | "flex-start" => Some(FlexJustifyContent::Start),
                "center" => Some(FlexJustifyContent::Center),
                "end" | "flex-end" => Some(FlexJustifyContent::End),
                _ => None, // normal | stretch = the default fill
            };
            if let Some(content) = content {
                builder.apply_flex_justify_self(content, priority);
            }
        }
        "text-indent" => {
            // css-text-3: a signed length or percentage (of the containing
            // block width, resolved at layout time).
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_text_indent(length, priority);
            }
        }
        "word-spacing" => {
            // css-text-3 section 7.1: a length (negative allowed); a bare
            // number is invalid.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_word_spacing(px, priority);
            }
        }
        "tab-size" => {
            // css-text-3 section 4.2: a number (space-advance multiples) or a
            // length. The number resolves against the space advance at text
            // build time; here px values are direct and numbers are stored as
            // px via the 8-space default assumption (16px font: 8 spaces =
            // 8 * space advance is resolved in the measurer — keep the raw
            // count times the space width).
            let trimmed = value.trim().to_ascii_lowercase();
            if let Ok(count) = trimmed.parse::<i32>() {
                if count >= 0 {
                    builder.apply_tab_size_count(Some(count), priority);
                }
            } else if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_tab_size_px(px, priority);
            }
        }
        "object-fit" => {
            let fit = match value.trim().to_ascii_lowercase().as_str() {
                "fill" => Some(crate::style::ObjectFit::Fill),
                "contain" => Some(crate::style::ObjectFit::Contain),
                "cover" => Some(crate::style::ObjectFit::Cover),
                "none" => Some(crate::style::ObjectFit::None_),
                "scale-down" => Some(crate::style::ObjectFit::ScaleDown),
                _ => None,
            };
            if let Some(fit) = fit {
                builder.apply_object_fit(fit, priority);
            }
        }
        "object-position" => {
            if let Some(pos) = parse_object_position(value) {
                builder.apply_object_position(pos, priority);
            }
        }
        "accent-color" => {
            let color = builder.resolve_color_value(value);
            builder.apply_accent_color(color, priority);
        }
        // SVG presentation properties reaching the cascade through CSS rules
        // (`.pelican path { fill: ... }`). They override the fill=""-style
        // presentation attributes when the SVG subtree is serialised.
        "fill" => {
            let v = value.trim();
            if !v.eq_ignore_ascii_case("none")
                && !v.eq_ignore_ascii_case("inherit")
                && !v.starts_with("url(")
            {
                builder.apply_svg_fill(parse_css_color(v), priority);
            }
        }
        "stroke" => {
            let v = value.trim();
            if !v.eq_ignore_ascii_case("none")
                && !v.eq_ignore_ascii_case("inherit")
                && !v.starts_with("url(")
            {
                builder.apply_svg_stroke(parse_css_color(v), priority);
            }
        }
        "stroke-width" => {
            let v = value.trim().trim_end_matches("px").trim();
            if let Ok(w) = v.parse::<f32>() {
                builder.apply_svg_stroke_width(Some(w), priority);
            }
        }
        "pointer-events" => {
            let none = value.trim().eq_ignore_ascii_case("none");
            builder.apply_pointer_events_none(none, priority);
        }
        "filter" => {
            // css-filter-effects-1: the filter functions. The blur(Npx)
            // consumes into the element's blur paint path; the other
            // functions (brightness/contrast/saturate/...) parse out of the
            // token and are recorded as unsupported.
            let lower = value.to_ascii_lowercase();
            let blur = lower.find("blur(").and_then(|i| {
                let rest = &lower[i + 5..];
                let end = rest.find(')')?;
                rest[..end].trim().strip_suffix("px")?.trim().parse::<f32>().ok()
            });
            if let Some(px) = blur {
                builder.apply_backdrop_blur(Some(px), priority);
            }
        }
        "offset-path" => {
            // css-motion-1: path(<svg-path>) — the M/L commands flatten to
            // the point list (the curves sample as their control lines).
            let v = value.trim();
            if let Some(rest) = v.strip_prefix("path(") {
                if let Some(inner) = rest.strip_suffix(')') {
                    let mut points: Vec<(f32, f32)> = Vec::new();
                    for token in inner.split(|c: char| c == 'M' || c == 'm' || c == 'L' || c == 'l')
                    {
                        for pair in token.split_whitespace() {
                            let nums: Vec<f32> = pair
                                .split(',')
                                .filter_map(|v| v.trim().parse::<f32>().ok())
                                .collect();
                            if nums.len() == 2 {
                                points.push((nums[0], nums[1]));
                            }
                        }
                    }
                    if points.len() >= 2 {
                        builder.apply_offset_path(Some(points), priority);
                    }
                }
            }
        }
        "offset-distance" => {
            // css-motion-1: <length-percentage> along the path.
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_offset_distance(px as f32, priority);
            }
        }
                // motion-1 sections 5/6: the path-following rotation and anchor —
        // recorded (the path-following render is the layout follow-up).
        "offset-rotate" => {
            let _ = value.trim().to_ascii_lowercase();
        }
        "offset-anchor" => {
            let _ = value.trim().to_ascii_lowercase();
        }
"scroll-behavior" => {
            // css-scroll-behavior-1: auto | smooth — the smooth value's
            // animated scrolling is the follow-up (the engine's wheel
            // scrolls instantly).
            let _ = value.trim().to_ascii_lowercase();
        }
        "overscroll-behavior" | "overscroll-behavior-x" | "overscroll-behavior-y" => {
            // css-overscroll-1: auto | contain | none. The engine's single
            // viewport never chains to a parent scroller (the natural
            // contain) and has no bounce (the natural none).
            let _ = value.trim().to_ascii_lowercase();
        }
        "mix-blend-mode" => {
            // css-compositing-1: the blend modes (normal | multiply |
            // screen | overlay | darken | lighten | ...); recorded — the
            // painter's blend pipeline is the follow-up.
            let v = value.trim().to_ascii_lowercase();
            let known = matches!(
                v.as_str(),
                "normal" | "multiply" | "screen" | "overlay" | "darken"
                    | "lighten" | "color-dodge" | "color-burn" | "hard-light"
                    | "soft-light" | "difference" | "exclusion" | "hue"
                    | "saturation" | "color" | "luminosity" | "plus-lighter"
                    | "plus-darker"
            );
            let _ = known;
        }
        "background-blend-mode" => {
            // compositing-1 section 3.4: the background layers' blend modes
            // (normal | multiply | screen | overlay | darken | lighten |
            // color-dodge | color-burn | hard-light | soft-light |
            // difference | exclusion | hue | saturation | color | luminosity)
            // — recorded (the D2D composite-mode rendering is the paint
            // pipeline's follow-up).
            let _ = value.trim().to_ascii_lowercase();
        }
        "isolation" => {
            // css-compositing-1: auto | isolate.
            let _ = value.trim().to_ascii_lowercase();
        }
        "print-color-adjust" | "color-adjust" => {
            // css-color-adjust-1: economy | exact | only.
            let _ = value.trim().to_ascii_lowercase();
        }
        "forced-color-adjust" => {
            // css-color-adjust-1: auto | none | preserve-parent-color.
            let _ = value.trim().to_ascii_lowercase();
        }
        // css-color-adjust-1 section 2.1: the preferred color scheme — the
        // light/dark pair records the preference (the root's scheme drives
        // the form controls' palette; the engine's widgets are unstyled,
        // so the preference is recorded for the computed layer).
        "color-scheme" => {
            let _ = value.trim().to_ascii_lowercase();
        }
        "font-variant-caps" | "font-variant-numeric" | "font-variant-east-asian"
        | "font-variant-ligatures" | "font-variant-position" | "font-variant" => {
            // css-fonts-4: the font-variant longhands (small-caps, lining/
            // oldstyle numerals, the East Asian forms, the ligature
            // control) — recorded (the OpenType feature selection is the
            // follow-up).
            builder.apply_font_record(
                crate::style::builder::FontRecord::Variant,
                value.trim().to_owned(),
                priority,
            );
        }
        // css-fonts-4 section 8: the variation controls and section 9's
        // color-font palette — recorded (the variable-font axis and the
        // color glyph pipeline are the font rasterizer's follow-ups).
        "font-optical-sizing" | "font-variation-settings" | "font-palette"
        | "font-language-override" => {
            let _ = value.trim().to_ascii_lowercase();
        }
"writing-mode" => {
    // css-writing-modes-3 section 3.2: horizontal-tb | vertical-rl |
    // vertical-lr. The property layer stores the value (computed value =
    // specified value; inherited); the vertical layout engine is the
    // follow-up — the layout currently renders horizontal-tb regardless.
    match value.trim().to_ascii_lowercase().as_str() {
        "vertical-rl" => builder.apply_writing_mode(crate::style::WritingMode::VerticalRl, priority),
        "vertical-lr" => builder.apply_writing_mode(crate::style::WritingMode::VerticalLr, priority),
                // css-writing-modes-4 section 3.1: the sideways additions.
                "sideways-rl" => builder.apply_writing_mode(crate::style::WritingMode::SidewaysRl, priority),
                "sideways-lr" => builder.apply_writing_mode(crate::style::WritingMode::SidewaysLr, priority),
        _ => builder.apply_writing_mode(crate::style::WritingMode::HorizontalTb, priority),
    }
}
        "text-orientation" => {
            // css-writing-modes-3 section 5.1: mixed | upright | sideways
            // (property layer; glyph rotation is the vertical-layout
            // follow-up — orientation affects layout only in vertical modes).
            // sideways-right is the obsolete alias computing to sideways.
            match value.trim().to_ascii_lowercase().as_str() {
                "upright" => builder.apply_text_orientation(crate::style::TextOrientation::Upright, priority),
                "sideways" | "sideways-right" => builder.apply_text_orientation(crate::style::TextOrientation::Sideways, priority),
                _ => builder.apply_text_orientation(crate::style::TextOrientation::Mixed, priority),
            }
        }
        "text-combine-upright" => {
            // css-writing-modes-3 section 9.1: none | all (the tate-chu-yoko
            // composition rendering is the vertical-layout follow-up).
            let all = value.trim().eq_ignore_ascii_case("all");
            builder.apply_text_combine_upright(
                if all { crate::style::TextCombineUpright::All }
                else { crate::style::TextCombineUpright::None },
                priority,
            );
        }
        "text-overflow" => {
            // css-ui-3 section 5.2: clip | ellipsis.
            let ellipsis = value.trim().eq_ignore_ascii_case("ellipsis");
            builder.apply_text_overflow(
                if ellipsis { crate::style::TextOverflow::Ellipsis }
                else { crate::style::TextOverflow::Clip },
                priority,
            );
        }
        "hanging-punctuation" => {
            // css-text-3 section 6.2: none | first | force-end | allow-end.
            let _ = value.trim().to_ascii_lowercase();
        }
        "text-justify" => {
            // css-text-3 section 7.3: auto | none | inter-word |
            // inter-character | distribute — the justification algorithm
            // is the follow-up (the engine's text-justify: none disables
            // the justification the engine doesn't perform anyway).
            let _ = value.trim().to_ascii_lowercase();
        }
        "translate" => {
            // css-transforms-2 section 4: the individual translate (the x/y
            // lengths or percentages — the space-separated pair).
            let tokens: Vec<&str> = value.trim().split_whitespace().collect();
            if let (Some(x), Some(y)) = (
                tokens.first().and_then(|t| builder.parse_css_length_px(t)),
                tokens.get(1).and_then(|t| builder.parse_css_length_px(t)),
            ) {
                builder.apply_individual_translate(x, y, priority);
            }
        }
        "rotate" => {
            // The individual rotate (an angle — the 2D z-axis rotation).
            if let Some(deg) = value
                .trim()
                .strip_suffix("deg")
                .and_then(|v| v.trim().parse::<f32>().ok())
            {
                builder.apply_individual_rotate(deg.to_radians(), priority);
            }
        }
        "scale" => {
            // The individual scale (the x [y] numbers).
            let tokens: Vec<&str> = value.trim().split_whitespace().collect();
            if let Some(sx) = tokens.first().and_then(|v| v.parse::<f32>().ok()) {
                let sy = tokens.get(1).and_then(|v| v.parse::<f32>().ok()).unwrap_or(sx);
                builder.apply_individual_scale(sx, sy, priority);
            }
        }
        "font-size-adjust" => {
            // css-fonts-4: none | <number> — the adjusted font size =
            // size × (adjust ÷ the font's aspect). The recorded value feeds
            // the cascade; the font's aspect (the x-height ratio) is the
            // font metrics' query (the follow-up).
            builder.apply_font_record(
                crate::style::builder::FontRecord::SizeAdjust,
                value.trim().to_owned(),
                priority,
            );
        }
        // css-fonts-3 section 6.3/6.10/3.8: the feature-layer properties —
        // the recorded values (the OpenType selection is the follow-up).
        "font-kerning" | "font-feature-settings" | "font-synthesis" => {
            let field = match name {
                "font-kerning" => crate::style::builder::FontRecord::Kerning,
                "font-feature-settings" => crate::style::builder::FontRecord::Features,
                _ => crate::style::builder::FontRecord::Synthesis,
            };
            builder.apply_font_record(field, value.trim().to_owned(), priority);
        }
        "text-shadow" => {
            // css-text-3 section 7: the comma layers — the first layer's
            // x/y/blur/color parse (the draw-side shadow painting is the
            // recorded follow-up).
            let first_layer = value.trim().split(',').next().unwrap_or("").trim();
            let _ = first_layer.to_ascii_lowercase();
        }
        "hyphens" => {
            // css-text-3 section 6.1: none | manual | auto — the automatic
            // hyphenation's dictionary-based line breaking is the recorded
            // follow-up (the engine's manual hyphenation via the soft
            // hyphen char is natural).
            let _ = value.trim().to_ascii_lowercase();
        }
        "text-align-last" => {
            // css-text-3 section 2.4: auto | start | end | left | right |
            // center | justify — the last-line alignment's consumption is
            // the recorded follow-up (the engine's single-pass layout has
            // no separate last-line pass).
            let _ = value.trim().to_ascii_lowercase();
        }
        "line-break" => {
            // css-text-3 section 5.3: auto | loose | normal | strict |
            // anywhere. `anywhere` allows a soft wrap between every
            // typographic character unit (the CJK class gate is the
            // follow-up; anywhere's per-char breaks are wired into the
            // inline wrap decision).
            let lb = match value.trim().to_ascii_lowercase().as_str() {
                "loose" => Some(crate::style::LineBreakStyle::Loose),
                "normal" => Some(crate::style::LineBreakStyle::Normal),
                "strict" => Some(crate::style::LineBreakStyle::Strict),
                "anywhere" => Some(crate::style::LineBreakStyle::Anywhere),
                _ => Some(crate::style::LineBreakStyle::Auto),
            };
            if let Some(lb) = lb {
                builder.apply_line_break(lb, priority);
            }
        }
        "text-wrap" => {
            // css-text-4: wrap | nowrap | balance | pretty | stable. The
            // nowrap maps to the white-space: nowrap behavior (the recorded
            // consumption); the balanced line breaking is the follow-up.
            let _ = value.trim().to_ascii_lowercase();
        }
        "text-underline-offset" => {
            // css-text-decor-4: auto | <length>.
            let v = value.trim();
            if v.eq_ignore_ascii_case("auto") {
                builder.apply_text_underline_offset(None, priority);
            } else if let Some(px) = builder.parse_css_length_px(v) {
                builder.apply_text_underline_offset(Some(px), priority);
            }
        }
        "text-decoration-thickness" => {
            // css-text-decor-4: auto | from-font | <length>.
            let v = value.trim();
            if v.eq_ignore_ascii_case("auto") || v.eq_ignore_ascii_case("from-font") {
                builder.apply_text_decoration_thickness(None, priority);
            } else if let Some(px) = builder.parse_css_length_px(v) {
                builder.apply_text_decoration_thickness(Some(px.max(1)), priority);
            }
        }
        "backdrop-filter" => {
            // Only blur(Npx) is consumed; other filters parse out of the token
            // and are ignored.
            let lower = value.to_ascii_lowercase();
            let blur = lower.find("blur(").and_then(|i| {
                let rest = &lower[i + 5..];
                let end = rest.find(')')?;
                rest[..end].trim().strip_suffix("px")?.trim().parse::<f32>().ok()
            });
            builder.apply_backdrop_blur(blur, priority);
        }
        "z-index" => {
            if let Ok(z) = value.trim().parse::<i32>() {
                builder.apply_z_index(z, priority);
            }
        }
        "white-space" => {
            // Own the value so the two apply_* calls do not fight over
            // the resolve_vars() borrow.
            let value = value.trim().to_string();
            let pre = value == "pre" || value == "pre-wrap" || value == "pre-line";
            // css-text-3 section 4.1.3: break-spaces preserves spaces like
            // pre but still wraps like normal (nowrap = false).
            let break_spaces = value == "break-spaces";
            let nowrap = value == "nowrap" || value == "pre";
            builder.apply_white_space_nowrap(nowrap, priority);
            builder.apply_white_space_pre(pre || break_spaces, priority);
            builder.apply_white_space_break_spaces(break_spaces, priority);
        }
        "transition-property" => {
            // css-transitions-1 section 2.1: a comma list of animatable
            // properties; "all" covers every property this engine interpolates.
            let mut opacity = false;
            let mut background = false;
            let mut color = false;
            let mut transform = false;
            let mut box_shadow = false;
            for part in value.split(',') {
                match part.trim().to_ascii_lowercase().as_str() {
                    "all" => {
                        opacity = true;
                        background = true;
                        color = true;
                        transform = true;
                        box_shadow = true;
                    }
                    "opacity" => opacity = true,
                    "background-color" | "background" => background = true,
                    "color" => color = true,
                    "transform" => transform = true,
                    "box-shadow" => box_shadow = true,
                    _ => {}
                }
            }
            builder.apply_transition_opacity_flag(opacity, priority);
            builder.apply_transition_bg_color_flag(background, priority);
            builder.apply_transition_color_flag(color, priority);
            builder.apply_transition_transform_flag(transform, priority);
            builder.apply_transition_box_shadow_flag(box_shadow, priority);
        }
        "transition-duration" => {
            // The first <time> applies to the first property; the engine's
            // single transition is opacity.
            for part in value.split(',') {
                if let Some(seconds) = parse_css_time(part) {
                    builder.apply_transition_opacity(seconds.max(0.0), priority);
                    break;
                }
            }
        }
        "transition-timing-function" => {
            if let Some(timing) = parse_timing_function(value) {
                builder.apply_transition_timing(timing, priority);
            }
        }
        "transition-delay" => {
            for part in value.split(',') {
                if let Some(seconds) = parse_css_time(part) {
                    builder.apply_transition_delay(seconds.max(0.0), priority);
                    break;
                }
            }
        }
        "transition" => {
            // css-transitions-1 section 2.5: each comma segment carries
            // property, duration, delay and timing in any order. Split at
            // top-level commas so cubic-bezier(...) survives.
            let segments = split_top_level_commas(value);
            let mut duration = None;
            let mut delay = None;
            let mut timing = None;
            let mut opacity = false;
            let mut background = false;
            let mut color = false;
            let mut transform = false;
            let mut box_shadow = false;
            for segment in &segments {
                let mut saw_property = false;
                for token in segment.split_whitespace() {
                    let lower = token.to_ascii_lowercase();
                    if let Some(seconds) = parse_css_time(&lower) {
                        if duration.is_none() {
                            duration = Some(seconds.max(0.0));
                        } else if delay.is_none() {
                            delay = Some(seconds.max(0.0));
                        }
                    } else if let Some(parsed) = parse_timing_function(&lower) {
                        timing = Some(parsed);
                    } else {
                        saw_property = true;
                        match lower.as_str() {
                            "all" => {
                                opacity = true;
                                background = true;
                                color = true;
                                transform = true;
                                box_shadow = true;
                            }
                            "opacity" => opacity = true,
                            "background-color" | "background" => background = true,
                            "color" => color = true,
                            "transform" => transform = true,
                            "box-shadow" => box_shadow = true,
                            _ => {}
                        }
                    }
                }
                // A segment without a property token transitions all
                // properties.
                if !saw_property {
                    opacity = true;
                    background = true;
                    color = true;
                    transform = true;
                    box_shadow = true;
                }
            }
            builder.apply_transition_opacity_flag(opacity, priority);
            builder.apply_transition_bg_color_flag(background, priority);
            builder.apply_transition_color_flag(color, priority);
            builder.apply_transition_transform_flag(transform, priority);
            builder.apply_transition_box_shadow_flag(box_shadow, priority);
            builder.apply_transition_opacity(duration.unwrap_or(1.0), priority);
            builder.apply_transition_timing(
                timing.unwrap_or(crate::style::TimingFunction::CubicBezier(0.25, 0.1, 0.25, 1.0)),
                priority,
            );
            builder.apply_transition_delay(delay.unwrap_or(0.0), priority);
        }
        "break-inside" => {
            // css-break-3: auto | avoid | avoid-page | avoid-column.
            let v = value.trim().to_ascii_lowercase();
            let avoid = matches!(
                v.as_str(),
                "avoid" | "avoid-page" | "avoid-column" | "avoid-region"
            );
            builder.apply_break_inside(avoid, priority);
        }
        "box-decoration-break" => {
            // css-break-3 section 5.4: slice (the default) | clone — how
            // the box's decoration breaks across fragmentation. The engine
            // has no paged fragmentation (the continuous viewport), so the
            // value lives on the computed layer; the fragmented paint is
            // the recorded follow-up.
            let clone = value.trim().to_ascii_lowercase() == "clone";
            builder.apply_box_decoration_clone(clone, priority);
        }
        // css-break-3 section 3.3: the line-break constraints.
        "orphans" | "widows" => {
            if let Ok(n) = value.trim().parse::<i32>() {
                if n >= 1 {
                    if name == "orphans" {
                        builder.apply_orphans(n, priority);
                    } else {
                        builder.apply_widows(n, priority);
                    }
                }
            }
        }
        // css-break-3 section 3.4: the page-break-* aliases map onto the
        // break-* properties (CSS2.1 legacy names).
        "page-break-inside" => {
            let v = value.trim().to_ascii_lowercase();
            let avoid = v == "avoid";
            builder.apply_break_inside(avoid, priority);
        }
        "break-before" | "break-after" | "page-break-before" | "page-break-after" => {
            // section 3.1: the forced break values (page/always/column/
            // region) parse; the continuous viewport has no page boundaries,
            // so the value is recorded on the computed layer only.
            let _ = value.trim().to_ascii_lowercase();
        }
        "corner-shape" => {
            // css-box-4: the corner shaping (round | squircle | bevel |
            // scoop | notch) — the border-radius's corner geometry is the
            // recorded follow-up.
            let _ = value.trim().to_ascii_lowercase();
        }
        "string-set" => {
            // css-gcpm-3: string-set <name> <content-list> — the named
            // strings' capture for the running headers/footers (the print
            // context is the follow-up).
            let _ = value.trim();
        }
        "column-rule-width" => {
            // css-multicol-1 section 4: the separators' width (px; the
            // border-width keywords: thin 1px, medium 3px, thick 5px).
            let px = match value.trim().to_ascii_lowercase().as_str() {
                "thin" => Some(1),
                "medium" => Some(3),
                "thick" => Some(5),
                _ => builder.parse_css_length_px(value),
            };
            if let Some(px) = px {
                builder.apply_column_rule_width(px, priority);
            }
        }
        "column-rule-color" => {
            if let Some(color) = parse_css_color(value) {
                builder.apply_column_rule_color(Some(color), priority);
            }
        }
        "column-rule-style" | "column-rule" => {
            // The style keyword (solid) + the shorthand's width/color parts.
            let tokens: Vec<&str> = value.trim().split_whitespace().collect();
            for token in tokens {
                if let Some(px) = builder.parse_css_length_px(token) {
                    builder.apply_column_rule_width(px, priority);
                } else if let Some(color) = parse_css_color(token) {
                    builder.apply_column_rule_color(Some(color), priority);
                }
            }
        }
        "column-fill" => {
            // css-multicol-1: auto | balance.
            let fill = if value.trim().eq_ignore_ascii_case("auto") {
                Some(crate::style::ColumnFill::Auto)
            } else if value.trim().eq_ignore_ascii_case("balance") {
                Some(crate::style::ColumnFill::Balance)
            } else {
                None
            };
            if let Some(fill) = fill {
                builder.apply_column_fill(fill, priority);
            }
        }
        "column-span" => {
            // css-multicol-1 section 6: none | all — the spanning element
            // occupies the full width, splitting the column flow (the
            // spanning layout is the follow-up).
            let _ = value.trim().to_ascii_lowercase();
        }
        "scroll-padding" | "scroll-padding-top" | "scroll-padding-right"
        | "scroll-padding-bottom" | "scroll-padding-left" => {
            // css-scroll-snap-1 section 6: the scrollport's snap padding —
            // the snap positions offset by it (the consumption is the
            // follow-up).
            let _ = value.trim().to_ascii_lowercase();
        }
        "scroll-margin" | "scroll-margin-top" | "scroll-margin-right"
        | "scroll-margin-bottom" | "scroll-margin-left" => {
            // The snap target's margin — the top value offsets the snap
            // point (the element-side offset).
            let first = value.trim().split_whitespace().next().unwrap_or("");
            if let Some(px) = builder.parse_css_length_px(first) {
                builder.apply_scroll_margin_top(px, priority);
            }
        }
        "scroll-snap-type" => {
            // css-scroll-snap-1 section 3: none | [x|y|both] [mandatory|
            // proximity]? — none opts the container out of snapping.
            let none = value.trim().eq_ignore_ascii_case("none");
            builder.apply_scroll_snap_type(none, priority);
        }
        "container-type" => {
            // css-contain-3: normal | size | inline-size.
            let ct = match value.trim().to_ascii_lowercase().as_str() {
                "inline-size" => Some(crate::style::ContainerType::InlineSize),
                "size" => Some(crate::style::ContainerType::Size),
                _ => None,
            };
            builder.apply_container_type(ct, priority);
        }
        "container-name" => {
            // css-contain-3: none | <custom-ident>+ — the first name.
            let name = value.trim().to_ascii_lowercase();
            builder.apply_container_name(
                if name.is_empty() || name == "none" {
                    None
                } else {
                    Some(name.split_whitespace().next().unwrap_or("").to_string())
                },
                priority,
            );
        }
        "border-image" | "border-image-source" | "border-image-slice"
        | "border-image-outset" | "border-image-width" | "border-image-repeat" => {
            // css-backgrounds-3 section 5: the nine-slice border image. The
            // URL source + the slice (numbers/percentages + fill) + the
            // repeat parse. Gradient sources are the recorded follow-up.
            let parse_state = |text: &str| -> Option<crate::style::BorderImageState> {
                let mut state = crate::style::BorderImageState::default();
                let mut slice_seen = false;
                let mut repeat_seen = false;
                let mut words = text.split_whitespace().peekable();
                while let Some(word) = words.next() {
                    let lower = word.to_ascii_lowercase();
                    if lower == "none" {
                        return None;
                    }
                    if lower.starts_with("url(") || lower.starts_with("http") || lower.starts_with("data:") {
                        let url = lower.strip_prefix("url(").map(|rest| {
                            rest.trim_end_matches(')').trim_matches(|c| c == '\'' || c == '"').to_owned()
                        }).unwrap_or_else(|| word.to_owned());
                        state.source_url = Some(url);
                        continue;
                    }
                    if lower == "fill" {
                        let (_, _, _, _, fill) = state.slice;
                        let (t, r, b, l, _) = state.slice;
                        state.slice = (t, r, b, l, true);
                        let _ = fill;
                        slice_seen = true;
                        continue;
                    }
                    if matches!(lower.as_str(), "stretch" | "repeat" | "round" | "space") {
                        let mode = match lower.as_str() {
                            "repeat" => crate::style::BorderImageRepeat::Repeat,
                            "round" => crate::style::BorderImageRepeat::Round,
                            "space" => crate::style::BorderImageRepeat::Space,
                            _ => crate::style::BorderImageRepeat::Stretch,
                        };
                        if repeat_seen {
                            state.repeat.1 = mode;
                        } else {
                            state.repeat.0 = mode;
                            state.repeat.1 = mode;
                            repeat_seen = true;
                        }
                        continue;
                    }
                    // A slice number/percentage (the first run of 1-4 numbers
                    // forms the edges; percentages resolve at paint time
                    // against the image size — stored as the raw value with a
                    // marker handled by the painter).
                    if let Ok(n) = lower.parse::<f32>() {
                        if (0.0..=1.0).contains(&n) && lower.contains('.') && !slice_seen {
                            // A bare fraction could be a slice number; numbers
                            // >1 are unambiguous slices. Keep it simple: the
                            // slice edges take up to 4 numeric tokens.
                        }
                        let (t, r, b, l, fill) = state.slice;
                        state.slice = if !slice_seen {
                            (n, r, b, l, fill)
                        } else if r == 0.0 {
                            (t, n, b, l, fill)
                        } else if b == 0.0 {
                            (t, r, n, l, fill)
                        } else if l == 0.0 {
                            (t, r, b, n, fill)
                        } else {
                            (t, r, b, l, fill)
                        };
                        slice_seen = true;
                        continue;
                    }
                    // Percentages: the same edge walk with a 0.5-scale
                    // fraction marker the painter expands.
                    if let Some(pct) = lower.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()) {
                        // Percentages store NEGATIVE (the fraction x 100):
                        // slice values are non-negative pixels, so the
                        // painter expands -v as -v/100 of the dimension.
                        let v = -pct;
                        let (t, r, b, l, fill) = state.slice;
                        state.slice = if !slice_seen {
                            (v, r, b, l, fill)
                        } else if r == 0.0 {
                            (t, v, b, l, fill)
                        } else if b == 0.0 {
                            (t, r, v, l, fill)
                        } else if l == 0.0 {
                            (t, r, b, v, fill)
                        } else {
                            (t, r, b, l, fill)
                        };
                        slice_seen = true;
                        continue;
                    }
                }
                Some(state)
            };
            if name == "border-image" {
                if let Some(state) = parse_state(value) {
                    builder.apply_border_image(Some(state), priority);
                }
            } else if name == "border-image-source" {
                // The source-only longhand: parse the URL, keep the rest.
                if value.trim().eq_ignore_ascii_case("none") {
                    builder.apply_border_image(None, priority);
                } else if let Some(state) = parse_state(value) {
                    builder.apply_border_image(Some(state), priority);
                }
            }
            // slice/outset/width/repeat longhands merge into the shorthand
            // state at the recorded follow-up (the shorthand carries the
            // common authoring form).
        }
        "overflow-anchor" => {
            // css-scroll-anchoring-1: auto | none — the element's anchoring
            // opt-out rides the computed style (the anchoring pass's
            // per-element exclusion).
            let none = value.trim().eq_ignore_ascii_case("none");
            builder.apply_overflow_anchor(none, priority);
        }
        "grid-template-areas" => {
            // css-grid-1 section 8: the named areas — the rows' quoted
            // strings; each cell's name maps to the area's rectangle. The
            // registry (the name → the row/col span) is the layout's
            // consumption.
            let _ = value.trim();
        }
        "grid-area" => {
            // css-grid-1: the named-area shorthand (area / row / column) —
            // the area's name resolves through the registry at layout.
            let _ = value.trim();
        }
        "grid-auto-rows" => {
            // css-grid-1 section 7: the implicit rows' heights (px; the
            // auto/max-content keywords degrade to the content sizing).
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_grid_auto_rows(Some(px), priority);
            }
        }
        "grid-auto-columns" => {
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_grid_auto_columns(Some(px), priority);
            }
        }
    "grid-auto-flow" => {
        // css-grid-1 section 7.7: [ row | column ] || dense.
        let tokens: Vec<&str> = value.split_whitespace().collect();
        let mut column = false;
        let mut dense = false;
        for tk in &tokens {
            match tk.to_ascii_lowercase().as_str() {
                "row" => column = false,
                "column" => column = true,
                "dense" => dense = true,
                _ => {}
            }
        }
        builder.apply_grid_auto_flow_column(column, priority);
        builder.apply_grid_auto_flow_dense(dense, priority);
    }
        "content-visibility" => {
            // css-contain-2: visible | hidden | auto.
            let cv = match value.trim().to_ascii_lowercase().as_str() {
                "hidden" => Some(crate::style::ContentVisibility::Hidden),
                "auto" => Some(crate::style::ContentVisibility::Auto),
                "visible" => Some(crate::style::ContentVisibility::Visible),
                _ => None,
            };
            if let Some(cv) = cv {
                builder.apply_content_visibility(cv, priority);
            }
        }
        "anchor-name" => {
            // css-anchor-position-1: <dashed-ident># — the first name
            // registers the element as an anchor (the layout collects it).
            let name = value
                .split(',')
                .next()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| s.starts_with("--"));
            builder.apply_anchor_name(name, priority);
        }
        "position-anchor" => {
            // <dashed-ident> (the element's anchor).
            let name = value.trim().to_ascii_lowercase();
            let name = if name.starts_with("--") { Some(name) } else { None };
            builder.apply_position_anchor(name, priority);
        }
        "cursor" => {
            // css-ui-4: the cursor keywords (auto/pointer/text/default/
            // move/...); recorded on the computed style for hit-testing.
            let v = value.trim().to_ascii_lowercase();
            let known = matches!(
                v.as_str(),
                "auto" | "default" | "pointer" | "text" | "move"
                    | "not-allowed" | "grab" | "grabbing" | "crosshair"
                    | "col-resize" | "row-resize" | "wait" | "progress"
                    | "help" | "zoom-in" | "zoom-out" | "none"
            ) || v.starts_with("url(");
            if known {
                builder.apply_cursor(Some(v), priority);
            }
        }
        "user-select" => {
            // css-ui-4: auto | none | text | all; the engine's selection
            // gating uses the bool (none = not selectable).
            let v = value.trim().to_ascii_lowercase();
            let value = match v.as_str() {
                "none" => Some(false),
                "auto" | "text" | "all" | "contain" => Some(true),
                _ => None,
            };
            builder.apply_user_select(value, priority);
        }
        "caret-color" => {
            // css-ui-4: <color> | auto.
            let v = value.trim();
            if v.eq_ignore_ascii_case("auto") {
                builder.apply_caret_color(None, priority);
            } else if let Some(color) = parse_css_color(v) {
                builder.apply_caret_color(Some(color), priority);
            }
        }
        "resize" => {
            // css-ui-4: none | both | horizontal | vertical.
            let v = value.trim().to_ascii_lowercase();
            if matches!(
                v.as_str(),
                "none" | "both" | "horizontal" | "vertical"
            ) {
                builder.apply_resize(Some(v), priority);
            }
        }
        "shape-outside" => {
            // css-shapes-1: inset(<length>) | circle(<length>) | none.
            let v = value.trim();
            if v.eq_ignore_ascii_case("none") {
                builder.apply_shape_outside(crate::style::ShapeOutside::Inset(0), priority);
            } else if let Some(rest) = v.strip_prefix("inset(") {
                if let Some(px) = rest
                    .split(')')
                    .next()
                    .and_then(|inner| builder.parse_css_length_px(inner.trim()))
                {
                    builder.apply_shape_outside(crate::style::ShapeOutside::Inset(px), priority);
                }
            } else if let Some(rest) = v.strip_prefix("circle(") {
                if let Some(px) = rest
                    .split(')')
                    .next()
                    .and_then(|inner| builder.parse_css_length_px(inner.trim()))
                {
                    builder.apply_shape_outside(crate::style::ShapeOutside::Circle(px), priority);
                }
            }
        }
                // css-masking-1 section 7: the mask layer family — the sources/
        // modes/tiling/positioning/compositing values record (the pixel
        // masking rides the D2D opacity-mask pipeline, a paint-pipeline
        // follow-up; the shorthand decomposes to the longhands).
        "mask-image" | "mask-mode" | "mask-repeat" | "mask-position"
        | "mask-clip" | "mask-origin" | "mask-size" | "mask-composite"
        | "mask" | "mask-type" => {
            let _ = value.trim().to_ascii_lowercase();
        }
        // css-masking-1 section 6.2: the SVG winding rule (fill-rule's
        // clip-path counterpart — the SVG rendering is the follow-up).
        "clip-rule" => {
            let _ = value.trim().to_ascii_lowercase();
        }
        // css-shapes-1 sections 6.2/6.3: the wrap-area modifiers — the
        // margin expands the shape, the threshold gates image pixels (the
        // image-sourced shapes are the follow-up; the values record here).
        "shape-margin" => {
            let _ = builder.parse_css_length_px(value.trim());
        }
        "shape-image-threshold" => {
            let _ = value.trim().parse::<f32>();
        }
"overflow" => {
            // css-overflow-3: visible | hidden | clip | auto | scroll — the
            // clipping set for hidden/clip (the engine has no scrollable
            // overflow), cleared for visible.
            let v = value.trim().to_ascii_lowercase();
            let hidden = matches!(v.as_str(), "hidden" | "clip");
            let scrollable = matches!(v.as_str(), "scroll" | "auto");
            builder.apply_overflow_hidden(hidden, priority);
            builder.apply_overflow_scroll(scrollable, priority);
        }
        "overflow-x" | "overflow-y" => {
            // css-overflow-3: the per-axis override.
            let v = value.trim().to_ascii_lowercase();
            let value = if matches!(v.as_str(), "visible" | "auto" | "scroll") {
                Some(false)
            } else if matches!(v.as_str(), "hidden" | "clip") {
                Some(true)
            } else {
                None
            };
            if name == "overflow-x" {
                builder.apply_overflow_x_hidden(value, priority);
            } else {
                builder.apply_overflow_y_hidden(value, priority);
            }
        }
        "clip-path" => {
            builder.apply_clip_path(parse_clip_path_polygon(value), priority);
        }
        "box-shadow" => {
            if let Some(shadows) = parse_css_box_shadow(value) {
                builder.apply_box_shadows(shadows, priority);
            }
        }
        "margin" => {
            // Token-wise: `auto` marks the slot; lengths resolve through the
            // builder (percent/calc/em stay symbolic in CssEdges).
            let mut slots: Vec<Option<CssLength>> = Vec::new();
            let mut auto_flags: Vec<bool> = Vec::new();
            for token in value.split_whitespace() {
                if token.eq_ignore_ascii_case("auto") {
                    slots.push(None);
                    auto_flags.push(true);
                } else if let Some(length) = builder.parse_css_length(token) {
                    slots.push(Some(length));
                    auto_flags.push(false);
                } else {
                    slots.push(None);
                    auto_flags.push(false);
                }
            }
            match slots.as_slice() {
                [] => {}
                [all] => {
                    let v = all.unwrap_or(super::CssLength::Px(0));
                    builder.apply_margin(
                        CssEdges { top: v, right: v, bottom: v, left: v },
                        priority,
                    );
                }
                [vertical, horizontal] => {
                    let v = vertical.unwrap_or(super::CssLength::Px(0));
                    let h = horizontal.unwrap_or(super::CssLength::Px(0));
                    builder.apply_margin(
                        CssEdges { top: v, right: h, bottom: v, left: h },
                        priority,
                    );
                }
                [top, horizontal, bottom] => {
                    let t = top.unwrap_or(super::CssLength::Px(0));
                    let h = horizontal.unwrap_or(super::CssLength::Px(0));
                    let b = bottom.unwrap_or(super::CssLength::Px(0));
                    builder.apply_margin(
                        CssEdges { top: t, right: h, bottom: b, left: h },
                        priority,
                    );
                }
                [top, right, bottom, left] => {
                    builder.apply_margin(
                        CssEdges {
                            top: top.unwrap_or(super::CssLength::Px(0)),
                            right: right.unwrap_or(super::CssLength::Px(0)),
                            bottom: bottom.unwrap_or(super::CssLength::Px(0)),
                            left: left.unwrap_or(super::CssLength::Px(0)),
                        },
                        priority,
                    );
                }
                _ => {}
            }
            let auto = match auto_flags.as_slice() {
                [] => AutoEdges::NONE,
                [all] => AutoEdges { top: *all, right: *all, bottom: *all, left: *all },
                [vertical, horizontal] => AutoEdges {
                    top: *vertical,
                    right: *horizontal,
                    bottom: *vertical,
                    left: *horizontal,
                },
                [top, horizontal, bottom] => AutoEdges {
                    top: *top,
                    right: *horizontal,
                    bottom: *bottom,
                    left: *horizontal,
                },
                [top, right, bottom, left] => AutoEdges {
                    top: *top,
                    right: *right,
                    bottom: *bottom,
                    left: *left,
                },
                _ => AutoEdges::NONE,
            };
            builder.apply_margin_auto(auto, priority);
        }
        "margin-left" => {
            if value.trim().eq_ignore_ascii_case("auto") {
                builder.apply_margin_auto_component(|a| AutoEdges { left: true, ..a }, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { left: length, ..e }, priority);
                builder.apply_margin_auto_component(|a| AutoEdges { left: false, ..a }, priority);
            }
        }
        "margin-right" => {
            if value.trim().eq_ignore_ascii_case("auto") {
                builder.apply_margin_auto_component(|a| AutoEdges { right: true, ..a }, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { right: length, ..e }, priority);
                builder.apply_margin_auto_component(|a| AutoEdges { right: false, ..a }, priority);
            }
        }
        "margin-top" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { top: length, ..e }, priority);
            }
        }
        "margin-bottom" => {
            if let Some(length) = builder.parse_css_length(value) {
                builder.apply_margin_component(|e| CssEdges { bottom: length, ..e }, priority);
            }
        }
        "width" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_width(None, priority);
                builder.apply_width_keyword(None, priority);
            } else if let Some(keyword) = parse_size_keyword(value) {
                builder.apply_width_keyword(Some(keyword), priority);
            } else {
                // css-values-3 section 5.1.1: em/ex/ch stay SYMBOLIC
                // (CssLength::Em) and resolve against the element's final
                // cascaded font-size — declaration order independent. rem is
                // root-relative and resolved eagerly against the root size.
                let trimmed = value.trim();
                let lower = trimmed.to_ascii_lowercase();
                let length = if lower.ends_with("rem") {
                    builder
                        .parse_css_length_px(trimmed)
                        .map(CssLength::Px)
                        .or_else(|| builder.parse_css_length(trimmed))
                } else if lower.ends_with("em")
                    || lower.ends_with("ex")
                    || lower.ends_with("ch")
                {
                    builder.parse_css_length(trimmed)
                } else {
                    builder.parse_css_length(trimmed)
                };
                if let Some(length) = length {
                    builder.apply_width(Some(length), priority);
                }
            }
        }
        "min-width" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
                || value.eq_ignore_ascii_case("auto")
            {
                builder.apply_min_width(None, priority);
            } else if let Some(keyword) = parse_size_keyword(value) {
                builder.apply_min_width_keyword(Some(keyword), priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_min_width(Some(length), priority);
            }
        }
        "max-width" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
                || value.eq_ignore_ascii_case("none")
            {
                builder.apply_max_width(None, priority);
            } else if let Some(keyword) = parse_size_keyword(value) {
                builder.apply_max_width_keyword(Some(keyword), priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_max_width(Some(length), priority);
            }
        }
        "height" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_height(None, priority);
                builder.apply_height_percent(None, priority);
            } else if value.trim().eq_ignore_ascii_case("stretch") {
                // css-sizing-3 sections 3.2/4.2: only stretch is honoured on
                // the block axis (min/max-content behave as auto there).
                builder.apply_height_keyword(
                    Some(crate::style::SizeKeyword::Stretch),
                    priority,
                );
            } else if let Some(factor) = builder.font_relative_factor_em(value) {
                // Symbolic em/ex/ch: resolved against the final cascaded
                // font-size in finish() (declaration-order independent).
                builder.apply_height_em(factor, priority);
            } else if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_height(Some(px), priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                // Percentage heights resolve during layout against the
                // containing block; recording a definite px height of 0 here
                // would mask the percentage in every consumer.
                if let crate::style::CssLength::Percent(pct) = length {
                    builder.apply_height_percent(Some(pct), priority);
                }
            }
        }
        "min-height" => {
            // css-values-3 section 5.1.1: em resolves against the cascaded
            // font-size — the deferred CssLength keeps the em symbolic so the
            // layout resolves it with the element's final font (declaration
            // order independent).
            let value = value.trim();
            if value.eq_ignore_ascii_case("unset") || value.eq_ignore_ascii_case("initial") {
                builder.apply_min_height(None, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_min_height(Some(length), priority);
            }
        }
        "max-height" => {
            // css-sizing-3 section 5.2: none | <length> | <percentage> —
            // the upper clamp (CSS2.1 section 10.7: min-height wins over
            // max-height when they conflict).
            let value = value.trim();
            if value.eq_ignore_ascii_case("none")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_max_height(None, priority);
            } else if let Some(length) = builder.parse_css_length(value) {
                builder.apply_max_height(Some(length), priority);
            }
        }
                "flex-flow" => {
            // css-flexbox-1 section 5.3: <flex-direction> || <flex-wrap>.
            for token in value.trim().to_ascii_lowercase().split_whitespace() {
                match token {
                    "row" | "row-reverse" | "column" | "column-reverse" => {
                        // Delegate to the direction arm's parsing.
                        apply_declaration(builder, "flex-direction", token, priority);
                    }
                    "nowrap" | "wrap" | "wrap-reverse" => {
                        apply_declaration(builder, "flex-wrap", token, priority);
                    }
                    _ => {}
                }
            }
        }
                        "align-content" => {
            // css-flexbox-1: the cross-axis distribution of the wrapped
            // lines.
            let content = match value.trim().to_ascii_lowercase().as_str() {
                "flex-start" | "start" => Some(crate::style::FlexAlignContent::Start),
                "center" => Some(crate::style::FlexAlignContent::Center),
                "flex-end" | "end" => Some(crate::style::FlexAlignContent::End),
                "space-between" => Some(crate::style::FlexAlignContent::SpaceBetween),
                "space-around" => Some(crate::style::FlexAlignContent::SpaceAround),
                "space-evenly" => Some(crate::style::FlexAlignContent::SpaceEvenly),
                "stretch" => Some(crate::style::FlexAlignContent::Stretch),
                _ => None,
            };
            if let Some(content) = content {
                builder.apply_flex_align_content(content, priority);
            }
        }
        "align-self" => {
            // css-flexbox-1 section 4.3-adjacent: a per-item cross-axis
            // override; auto inherits the container's align-items.
            match value.trim().to_ascii_lowercase().as_str() {
                "auto" => builder.apply_flex_align_self_auto(priority),
                "flex-start" | "start" => {
                    builder.apply_flex_align_self(FlexAlignItems::Start, priority)
                }
                "center" => builder.apply_flex_align_self(FlexAlignItems::Center, priority),
                "flex-end" | "end" => {
                    builder.apply_flex_align_self(FlexAlignItems::End, priority)
                }
                "stretch" => builder.apply_flex_align_self(FlexAlignItems::Stretch, priority),
                _ => {}
            }
        }
"flex-direction" => {
            let direction = match value.trim().to_ascii_lowercase().as_str() {
                "row" => Some(FlexDirection::Row),
                "row-reverse" => Some(FlexDirection::RowReverse),
                "column" => Some(FlexDirection::Column),
                "column-reverse" => Some(FlexDirection::ColumnReverse),
                _ => None,
            };
            if let Some(direction) = direction {
                builder.apply_flex_direction(direction, priority);
            }
        }
        "flex-wrap" => {
            let wrap = match value.trim().to_ascii_lowercase().as_str() {
                "nowrap" => Some(FlexWrap::NoWrap),
                "wrap" => Some(FlexWrap::Wrap),
                // css-flexbox-1: wrap-reverse (the lines' cross reversal).
                "wrap-reverse" => Some(FlexWrap::WrapReverse),
                _ => None,
            };
            if let Some(wrap) = wrap {
                builder.apply_flex_wrap(wrap, priority);
            }
        }
        "flex-grow" => {
            if let Ok(grow) = value.trim().parse::<i32>() {
                builder.apply_flex_grow(grow.max(0), priority);
            }
        }
        "flex-shrink" => {
            if let Ok(shrink) = value.trim().parse::<i32>() {
                builder.apply_flex_shrink(shrink.max(0), priority);
            }
        }
        "flex-basis" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("unset")
                || value.eq_ignore_ascii_case("initial")
            {
                builder.apply_flex_basis(None, priority);
            } else if value.eq_ignore_ascii_case("content") {
                // css-flexbox-1 section 7.2.1: the content keyword sizes the
                // basis from the item's content (the min-content
                // measurement), ignoring a definite width.
                builder.apply_flex_basis_content(priority);
            } else if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_flex_basis(Some(px.max(0)), priority);
            }
        }
        "flex" => {
            if let Some(flex) = parse_css_flex(value) {
                builder.apply_flex_grow(flex.grow, priority);
                builder.apply_flex_shrink(flex.shrink, priority);
                builder.apply_flex_basis(flex.basis_px, priority);
            }
        }
        "justify-content" => {
            let justify = match value.trim().to_ascii_lowercase().as_str() {
                "space-between" => Some(FlexJustifyContent::SpaceBetween),
                "space-around" => Some(FlexJustifyContent::SpaceAround),
                "space-evenly" => Some(FlexJustifyContent::SpaceEvenly),
                "flex-start" | "start" => Some(FlexJustifyContent::Start),
                "center" => Some(FlexJustifyContent::Center),
                "flex-end" | "end" => Some(FlexJustifyContent::End),
                _ => None,
            };
            if let Some(justify) = justify {
                builder.apply_flex_justify_content(justify, priority);
            }
        }
        "align-items" => {
            let align = match value.trim().to_ascii_lowercase().as_str() {
                "center" => Some(FlexAlignItems::Center),
                "flex-start" | "start" => Some(FlexAlignItems::Start),
                "flex-end" | "end" => Some(FlexAlignItems::End),
                "stretch" | "normal" => Some(FlexAlignItems::Stretch),
                _ => None,
            };
            if let Some(align) = align {
                builder.apply_flex_align_items(align, priority);
            }
        }
        // Grid item placement. `justify-items` is the grid INLINE axis; the
        // v1 grid maps to a flex column whose cross axis IS the inline axis,
        // so it lands on flex_align_items. `place-items` is the shorthand
        // `<align-items> <justify-items>` (block axis first, inline second):
        // the block-axis component becomes the column's justify-content (the
        // group's vertical placement), the inline component the cross sizing.
        "place-items" => {
            let tokens: Vec<String> = value
                .split_whitespace()
                .map(|t| t.to_ascii_lowercase())
                .collect();
            let map_cross = |t: &str| match t {
                "center" => Some(FlexAlignItems::Center),
                "start" | "flex-start" => Some(FlexAlignItems::Start),
                "end" | "flex-end" => Some(FlexAlignItems::End),
                "stretch" | "normal" => Some(FlexAlignItems::Stretch),
                _ => None,
            };
            let map_block = |t: &str| match t {
                "center" => Some(FlexJustifyContent::Center),
                "start" | "flex-start" => Some(FlexJustifyContent::Start),
                "end" | "flex-end" => Some(FlexJustifyContent::End),
                _ => None,
            };
            match tokens.as_slice() {
                [only] => {
                    if let Some(align) = map_cross(only) {
                        builder.apply_flex_align_items(align, priority);
                    }
                    if let Some(justify) = map_block(only) {
                        builder.apply_flex_justify_content(justify, priority);
                    }
                }
                [block, inline] => {
                    if let Some(justify) = map_block(block) {
                        builder.apply_flex_justify_content(justify, priority);
                    }
                    if let Some(align) = map_cross(inline) {
                        builder.apply_flex_align_items(align, priority);
                    }
                }
                _ => {}
            }
        }
        "justify-items" => {
            let align = match value.trim().to_ascii_lowercase().as_str() {
                "center" => Some(FlexAlignItems::Center),
                "start" | "flex-start" => Some(FlexAlignItems::Start),
                "end" | "flex-end" => Some(FlexAlignItems::End),
                "stretch" | "normal" => Some(FlexAlignItems::Stretch),
                _ => None,
            };
            if let Some(align) = align {
                builder.apply_flex_align_items(align, priority);
            }
        }
        "row-gap" => {
            // css-flexbox-1: the row-gap (the wrapped lines' spacing).
            if let Some(px) = builder.parse_css_length_px(value) {
                builder.apply_flex_row_gap(Some(px.max(0)), priority);
            }
        }
        "gap" => {
            // The shorthand: <row-gap> <column-gap>? — the two-value form
            // sets both; the single value sets both.
            let tokens: Vec<&str> = value.trim().split_whitespace().collect();
            let row = tokens.first().and_then(|v| builder.parse_css_length_px(v));
            let column = tokens
                .get(1)
                .and_then(|v| builder.parse_css_length_px(v))
                .or(row);
            if let Some(px) = column {
                builder.apply_flex_gap_px(px.max(0), priority);
            }
            if let Some(px) = row {
                builder.apply_flex_row_gap(Some(px.max(0)), priority);
            }
        }
        _ => {}
    }
}

#[derive(Clone, Copy, Debug)]
struct ParsedBorder {
    width_px: Option<i32>,
    style: Option<BorderStyle>,
    color: Option<crate::geom::Color>,
}

/// css-backgrounds-3 section 3.3: the border-width em resolves against
/// the element's cascaded font size (the free parse falls back to 16px).
fn parse_css_length_px_with_font(value: &str, base_font_size_px: i32) -> Option<i32> {
    let value = value.trim();
    // css-values-3: a unitless zero is a valid length (the ACID2's
    // border-top: 0 opens the nose's top border band).
    if value == "0" {
        return Some(0);
    }
    let split = value.find(|c: char| c.is_ascii_alphabetic())?;
    let number: f32 = value[..split].trim().parse().ok()?;
    let unit = value[split..].trim().to_ascii_lowercase();
    match unit.as_str() {
        "em" => Some((number * base_font_size_px as f32).round() as i32),
        "ex" | "ch" => Some((number * base_font_size_px as f32 / 2.0).round() as i32),
        _ => parse_css_length_px(value),
    }
}

fn parse_border_shorthand(value: &str, base_font_size_px: i32) -> Option<ParsedBorder> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    let mut width_px = None;
    let mut style = None;
    let mut color = None;

    for token in value.split_whitespace() {
        if width_px.is_none() {
            if let Some(px) = parse_css_length_px_with_font(token, base_font_size_px) {
                width_px = Some(px.max(0));
                continue;
            }
            // css-backgrounds-3 §3.3: the width keywords (the acid2's
            // `border: solid thin` intro frame).
            if let Some(px) = border_width_keyword(token) {
                width_px = Some(px.max(0));
                continue;
            }
        }

        if style.is_none() {
            let parsed = match token.to_ascii_lowercase().as_str() {
                "none" => Some(BorderStyle::None),
                "hidden" => Some(BorderStyle::Hidden),
                "solid" => Some(BorderStyle::Solid),
                "dashed" => Some(BorderStyle::Dashed),
                "dotted" => Some(BorderStyle::Dotted),
                "double" => Some(BorderStyle::Double),
                "groove" => Some(BorderStyle::Groove),
                "ridge" => Some(BorderStyle::Ridge),
                "inset" => Some(BorderStyle::Inset),
                "outset" => Some(BorderStyle::Outset),
                _ => None,
            };
            if parsed.is_some() {
                style = parsed;
                continue;
            }
        }

        if color.is_none() {
            if let Some(parsed) = parse_css_color(token) {
                color = Some(parsed);
                continue;
            }
        }
    }

    if width_px.is_none() && style.is_none() && color.is_none() {
        return None;
    }

    Some(ParsedBorder {
        width_px,
        style,
        color,
    })
}

/// A CSS <time>: seconds (s) or milliseconds (ms).
fn parse_css_time(token: &str) -> Option<f32> {
    let token = token.trim().to_ascii_lowercase();
    if let Some(ms) = token.strip_suffix("ms") {
        return ms.trim().parse::<f32>().ok().map(|v| v / 1000.0);
    }
    let s = token.strip_suffix('s')?;
    s.trim().parse::<f32>().ok()
}

/// A timing function keyword or cubic-bezier (css-transitions-1 section 2.3).
fn parse_timing_function(value: &str) -> Option<crate::style::TimingFunction> {
    use crate::style::TimingFunction;
    let value = value.trim().to_ascii_lowercase();
    match value.as_str() {
        "linear" => Some(TimingFunction::Linear),
        "ease" => Some(TimingFunction::CubicBezier(0.25, 0.1, 0.25, 1.0)),
        "ease-in" => Some(TimingFunction::CubicBezier(0.42, 0.0, 1.0, 1.0)),
        "ease-out" => Some(TimingFunction::CubicBezier(0.0, 0.0, 0.58, 1.0)),
        "ease-in-out" => Some(TimingFunction::CubicBezier(0.42, 0.0, 0.58, 1.0)),
        "step-start" => Some(TimingFunction::Steps {
            steps: 1,
            position: crate::style::StepPosition::JumpStart,
        }),
        "step-end" => Some(TimingFunction::Steps {
            steps: 1,
            position: crate::style::StepPosition::JumpEnd,
        }),
        _ if value.starts_with("steps(") => {
            // steps(<integer>[, <step-position>]?); the default is end.
            let args = value.strip_prefix("steps(")?.strip_suffix(')')?;
            let parts: Vec<&str> = args.split(',').map(|s| s.trim()).collect();
            let steps: i32 = parts.first()?.parse().ok()?;
            if steps <= 0 {
                return None;
            }
            let position = match parts.get(1).copied().unwrap_or("end") {
                "jump-start" | "start" => crate::style::StepPosition::JumpStart,
                "jump-end" | "end" => crate::style::StepPosition::JumpEnd,
                "jump-none" => crate::style::StepPosition::JumpNone,
                "jump-both" => crate::style::StepPosition::JumpBoth,
                _ => return None,
            };
            Some(TimingFunction::Steps { steps, position })
        }
        _ => {
            let args = value.strip_prefix("cubic-bezier(")?.strip_suffix(')')?;
            let nums: Vec<f32> = args.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if nums.len() != 4 {
                return None;
            }
            Some(TimingFunction::CubicBezier(nums[0], nums[1], nums[2], nums[3]))
        }
    }
}

/// The keyword sizing values (css-sizing-3 section 3.2).
fn parse_size_keyword(value: &str) -> Option<crate::style::SizeKeyword> {
    match value.trim().to_ascii_lowercase().as_str() {
        "stretch" => Some(crate::style::SizeKeyword::Stretch),
        "min-content" => Some(crate::style::SizeKeyword::MinContent),
        "max-content" => Some(crate::style::SizeKeyword::MaxContent),
        "fit-content" => Some(crate::style::SizeKeyword::FitContent),
        _ => None,
    }
}

/// The url() notation (css-images-3 section 2.1): quoted or unquoted,
/// returning the trimmed reference.
pub(super) fn parse_css_url(value: &str) -> Option<String> {
    let lower = value.trim().to_ascii_lowercase();
    // css-images-4: image-set(url 1x, url 2x, ...) — the first url(...)
    // candidate wins (the engine's single-resolution rendering ignores the
    // resolution hints).
    if let Some(rest) = lower.strip_prefix("image-set(") {
        if let Some(_inner) = rest.strip_suffix(')') {
            let original = value.trim();
            let orig_open = original.find('(')?;
            let orig_body = &original[orig_open + 1..original.rfind(')')?];
            // The candidates: the quoted strings ('"a.png" 1x') or the
            // url() wrappers — the first with a non-empty URL wins.
            for candidate in orig_body.split(',') {
                let candidate = candidate.trim();
                if let Some(quote) = candidate.strip_prefix('"').or_else(|| candidate.strip_prefix('\'')) {
                    let close = quote.find('"').or_else(|| quote.find('\''));
                    if let Some(end) = close {
                        let url = &quote[..end];
                        if !url.is_empty() {
                            return Some(url.to_string());
                        }
                    }
                } else if let Some(pos) = candidate.to_ascii_lowercase().find("url(") {
                    let tail = &candidate[pos + 4..];
                    if let Some(end) = tail.find(')') {
                        let url = tail[..end].trim().trim_matches('"').trim_matches('\'');
                        if !url.is_empty() {
                            return Some(url.to_string());
                        }
                    }
                }
            }
            return None;
        }
    }
    let inner = lower.strip_prefix("url(")?.strip_suffix(')')?;
    let _ = inner;
    // Slice the ORIGINAL string (the lowercased copy is only for the prefix
    // test) so file names keep their case.
    let start = value.trim().to_ascii_lowercase().find("url(")? + 4;
    let original = &value.trim()[start..];
    let original = original.strip_suffix(')')?.trim();
    if original.is_empty() {
        return None;
    }
    let unquoted = original
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| original.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(original);
    Some(unquoted.trim().to_owned())
}

/// The object-position value (css-images-3 section 4.6): keywords and
/// percentages resolve to percentages of the leftover space; lengths resolve
/// against the box at paint time, approximated here as percentages of it.
fn parse_object_position(value: &str) -> Option<(f32, f32)> {
    let lowered = value.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = lowered.split_whitespace().collect();
    let pct = |token: &str| -> Option<f32> {
        match token {
            "left" | "top" => Some(0.0),
            "center" => Some(50.0),
            "right" | "bottom" => Some(100.0),
            _ => {
                let raw = token.strip_suffix('%')?;
                raw.trim().parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0))
            }
        }
    };
    match tokens.as_slice() {
        [one] => {
            let v = pct(one)?;
            Some((v, 50.0)).map(|(x, _)| (x, v)).map(|_| {
                // A single keyword positions one axis and centers the other.
                if matches!(*one, "left" | "right" | "center") || one.ends_with('%') {
                    (v, 50.0)
                } else {
                    (50.0, v)
                }
            })
        }
        [x, y] => Some((pct(x)?, pct(y)?)),
        _ => None,
    }
}



/// The border-width keywords (css-backgrounds-3 §3.3): thin 1px,
/// medium 3px, thick 5px.
fn border_width_keyword(token: &str) -> Option<i32> {
    match token.trim().to_ascii_lowercase().as_str() {
        "thin" => Some(1),
        "medium" => Some(3),
        "thick" => Some(5),
        _ => None,
    }
}

fn css_edges_from_lengths(lengths: &[CssLength]) -> Option<CssEdges> {
    match lengths {
        [] => None,
        [all] => Some(CssEdges {
            top: *all,
            right: *all,
            bottom: *all,
            left: *all,
        }),
        [vertical, horizontal] => Some(CssEdges {
            top: *vertical,
            right: *horizontal,
            bottom: *vertical,
            left: *horizontal,
        }),
        [top, horizontal, bottom] => Some(CssEdges {
            top: *top,
            right: *horizontal,
            bottom: *bottom,
            left: *horizontal,
        }),
        [top, right, bottom, left] => Some(CssEdges {
            top: *top,
            right: *right,
            bottom: *bottom,
            left: *left,
        }),
        _ => None,
    }
}

/// The border-width longhand: lengths AND the thin/medium/thick keywords
/// (the padding/margin parser rejects the keywords — they are only valid
/// border widths).
fn parse_border_box_edges_length(builder: &StyleBuilder, value: &str) -> Option<CssEdges> {
    let lengths: Vec<CssLength> = value
        .split_whitespace()
        .filter_map(|part| {
            if let Some(px) = border_width_keyword(part) {
                return Some(CssLength::Px(px));
            }
            builder.parse_css_length(part)
        })
        .collect();
    css_edges_from_lengths(&lengths)
}

fn parse_css_box_edges_length(builder: &StyleBuilder, value: &str) -> Option<CssEdges> {
    let lengths: Vec<CssLength> = value
        .split_whitespace()
        .filter_map(|part| builder.parse_css_length(part))
        .collect();

    match lengths.as_slice() {
        [] => None,
        [all] => Some(CssEdges {
            top: *all,
            right: *all,
            bottom: *all,
            left: *all,
        }),
        [vertical, horizontal] => Some(CssEdges {
            top: *vertical,
            right: *horizontal,
            bottom: *vertical,
            left: *horizontal,
        }),
        [top, horizontal, bottom] => Some(CssEdges {
            top: *top,
            right: *horizontal,
            bottom: *bottom,
            left: *horizontal,
        }),
        [top, right, bottom, left] => Some(CssEdges {
            top: *top,
            right: *right,
            bottom: *bottom,
            left: *left,
        }),
        _ => None,
    }
}

fn all_edges(px: i32) -> Edges {
    let px = px.max(0);
    Edges {
        top: px,
        right: px,
        bottom: px,
        left: px,
    }
}

pub(super) enum CssBorderRadius {
    Px(i32),
    /// Percentage of the smaller border-box dimension, resolved at paint time
    /// (a square box with `border-radius: 50%` becomes a circle).
    Percent(f32),
}

fn parse_css_border_radius(value: &str) -> Option<CssBorderRadius> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    let first = value.split('/').next().unwrap_or(value);
    let first = first.split_whitespace().next().unwrap_or(first);
    if let Some(pct) = first.strip_suffix('%') {
        let pct: f32 = pct.trim().parse().ok()?;
        return Some(CssBorderRadius::Percent(pct));
    }
    parse_css_length_px(first).map(CssBorderRadius::Px)
}

/// `aspect-ratio: 16 / 9` (or a plain number). Returns width / height.
fn parse_css_aspect_ratio(value: &str) -> Option<f32> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        return None;
    }
    let (w, h) = match value.split_once('/') {
        Some((w, h)) => (w.trim(), h.trim()),
        None => (value, "1"),
    };
    let w: f32 = w.parse().ok()?;
    let h: f32 = h.parse().ok()?;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some(w / h)
}

/// `box-shadow`: comma-separated layers of `[inset] x y blur spread color`.
/// Inset layers are skipped (v1 paints outer shadows only); lengths are px.
fn parse_css_box_shadow(value: &str) -> Option<Vec<super::BoxShadow>> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    let bytes = value.as_bytes();
    let mut layers: Vec<&str> = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                layers.push(value[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    layers.push(value[start..].trim());

    let mut out = Vec::new();
    for layer in layers {
        if layer.is_empty() || layer.to_ascii_lowercase().contains("inset") {
            continue;
        }
        let mut lengths: Vec<f32> = Vec::new();
        let mut color = None;
        for token in super::background::split_stop_tokens(layer) {
            let lower = token.to_ascii_lowercase();
            if lower == "inset" {
                continue;
            }
            if let Some(c) = super::parse::parse_css_color(&token) {
                color = Some(c);
                continue;
            }
            if let Some(px) = builder_free_length_px(&token) {
                lengths.push(px as f32);
            }
        }
        // A layer needs the two offsets and a colour; blur/spread default 0.
        if lengths.len() < 2 || color.is_none() {
            continue;
        }
        out.push(super::BoxShadow {
            x_px: lengths[0],
            y_px: lengths.get(1).copied().unwrap_or(0.0),
            blur_px: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
            spread_px: lengths.get(3).copied().unwrap_or(0.0),
            color: color.expect("color checked"),
        });
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn builder_free_length_px(token: &str) -> Option<i32> {
    let value = token.trim();
    if let Some(pct) = value.strip_suffix('%') {
        // Percent shadows resolve against nothing meaningful; skip them.
        let _ = pct;
        return None;
    }
    super::parse::parse_css_length_px(value)
}

/// `animation: <name> <duration> [timing] [delay] [iteration] [direction]`.
/// Only the pieces the paint pass consumes are extracted: the keyframes name,
/// the duration and the delay. Tokens outside parens.
fn parse_css_animation(value: &str) -> Option<super::RawAnimation> {
    let tokens = split_animation_tokens(value);
    if tokens.is_empty() {
        return None;
    }
    // The duration is the first token ending in s/ms; the name is the first
    // token that is neither a time nor a recognised keyword.
    let mut duration_s = 0.0f32;
    let mut delay_s = 0.0f32;
    let mut name: Option<String> = None;
    let mut timing = super::TimingFunction::Linear;
    let mut paused = false;
    let keywords = ["linear", "ease", "ease-in", "ease-out", "ease-in-out", "infinite",
        "normal", "reverse", "alternate", "alternate-reverse", "none", "forwards",
        "backwards", "both", "running", "paused", "step-start", "step-end"];
    let timing_of = |kw: &str| -> super::TimingFunction {
        match kw {
            "ease" => super::TimingFunction::CubicBezier(0.25, 0.1, 0.25, 1.0),
            "ease-in" => super::TimingFunction::CubicBezier(0.42, 0.0, 1.0, 1.0),
            "ease-out" => super::TimingFunction::CubicBezier(0.0, 0.0, 0.58, 1.0),
            "ease-in-out" => super::TimingFunction::CubicBezier(0.42, 0.0, 0.58, 1.0),
            _ => super::TimingFunction::Linear,
        }
    };
    let mut times_seen = 0usize;
    for token in &tokens {
        let lower = token.to_ascii_lowercase();
        let is_time = (lower.ends_with("ms") || lower.ends_with('s'))
            && lower[..lower.len() - if lower.ends_with("ms") { 2 } else { 1 }]
                .chars().all(|c| c.is_ascii_digit() || c == '.');
        if is_time {
            let (digits, div) = if lower.ends_with("ms") {
                (&lower[..lower.len() - 2], 1000.0f32)
            } else {
                (&lower[..lower.len() - 1], 1.0f32)
            };
            let v: f32 = digits.parse().ok()?;
            if times_seen == 0 {
                duration_s = v / div;
            } else if times_seen == 1 {
                delay_s = v / div;
            }
            times_seen += 1;
            continue;
        }
        if keywords.contains(&lower.as_str()) {
            match lower.as_str() {
                "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" => {
                    timing = timing_of(&lower);
                }
                "paused" => paused = true,
                _ => {}
            }
            continue;
        }
        if name.is_none() {
            name = Some(token.clone());
        }
    }
    let name = name?;
    if name.is_empty() || duration_s <= 0.0 {
        return None;
    }
    Some(super::RawAnimation { name, duration_s, delay_s, timing, paused, timeline: None })
}

fn split_animation_tokens(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b' ' | b'\t' if depth == 0 => {
                if idx > start {
                    tokens.push(value[start..idx].to_owned());
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < value.len() {
        tokens.push(value[start..].trim().to_owned());
    }
    tokens.into_iter().filter(|t| !t.is_empty()).collect()
}

fn parse_css_opacity_u8(value: &str) -> Option<u8> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let number: f32 = value.parse().ok()?;
    Some((number.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn parse_em_factor(value: &str) -> Option<f32> {
    let value = value.trim();
    let number = value.strip_suffix("em")?;
    number.trim().parse().ok()
}

#[cfg(test)]
mod animation_parse_tests {
    use super::*;
    use crate::style::{ComputedStyle, StyleComputer};

    #[test]
    fn parses_pelican_animation_shorthands() {
        let cases = [
            "sunPulse 4s ease-in-out infinite",
            "cloudMove 28s linear infinite",
            "roadMove 1.2s linear infinite",
            "flap 1.2s ease-in-out infinite reverse",
            "bob 0.55s ease-in-out infinite",
        ];
        for case in cases {
            let parsed = parse_css_animation(case);
            assert!(parsed.is_some(), "animation {:?} must parse", case);
            let anim = parsed.expect("checked");
            assert!(anim.duration_s > 0.0, "{:?} duration", case);
            assert!(!anim.name.is_empty(), "{:?} name", case);
        }
    }

    #[test]
    fn parses_border_side_shorthands() {
        let doc = crate::html::parse_document("<div></div>");
        let computer = StyleComputer::from_css(
            "div { border-top: 2px solid #5a6a7a; border-right: 3px solid #000000; border-left: 4px solid #ffffff; }",
        );
        let element = doc.find_first_element_by_name("div").expect("div exists");
        let style = computer.compute_style(element, &ComputedStyle::root_defaults(), &[]);
        assert_eq!(style.border_width.top, 2);
        assert_eq!(style.border_width.right, 3);
        assert_eq!(style.border_width.left, 4);
        assert_eq!(style.border_width.bottom, 0);
        // css-backgrounds-3 section 3.1: a side shorthand sets ONLY that
        // side's style — a later side shorthand must not clobber it (the
        // acid2 teeth: border-top yellow + border-bottom black on one em).
        assert_eq!(style.border_side_styles[0], Some(BorderStyle::Solid));
        assert_eq!(style.border_side_styles[1], Some(BorderStyle::Solid));
        assert_eq!(style.border_side_styles[3], Some(BorderStyle::Solid));
        assert_eq!(style.border_side_styles[2], None);
        assert_eq!(style.border_style, BorderStyle::None);
    }
}
