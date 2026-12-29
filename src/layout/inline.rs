use crate::dom::{Element, Node};
use crate::geom::{Rect, Size};
use crate::render::{
    DisplayCommand, DrawText, FontMetricsPx, LinkHitRegion, TextStyle,
};
use crate::style::{ComputedStyle, Display, TextAlign, Visibility};
use std::collections::HashMap;
use std::rc::Rc;

use super::LayoutEngine;

const CANVAS_DEFAULT_WIDTH_PX: i32 = 300;
const CANVAS_DEFAULT_HEIGHT_PX: i32 = 150;

#[derive(Clone, Debug)]
enum InlineToken<'doc> {
    Word(String, TextStyle, bool, Option<Rc<str>>),
    Space(TextStyle, bool, Option<Rc<str>>),
    Newline,
    Spacer(Size),
    ElementBox(InlineElementBox<'doc>),
    /// Inline element boundaries (getBoundingClientRect + :hover hit rects).
    /// The element's own layout stays token-flattened; the markers only feed
    /// the element-rect bookkeeping.
    ElementStart(&'doc Element, ComputedStyle, bool),
    ElementEnd(&'doc Element, ComputedStyle, bool),
}

#[derive(Clone, Debug)]
struct InlineElementBox<'doc> {
    element: &'doc Element,
    style: ComputedStyle,
    size: Size,
    /// css-break-3: break-inside: avoid.
    break_inside_avoid: bool,
    visible: bool,
    link_href: Option<Rc<str>>,
    /// The margins resolved against the measuring width (percent and calc
    /// components need the basis; px are basis-independent).
    margin: crate::geom::Edges,
}

pub(super) fn layout_inline_nodes<'doc>(
    engine: &mut LayoutEngine<'_>,
    nodes: &[&'doc Node],
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    start_y: i32,
    paint: bool,
) -> Result<i32, String> {
    layout_inline_nodes_with_link(
        engine,
        nodes,
        parent_style,
        ancestors,
        content_box,
        start_y,
        paint,
        None,
    )
}

pub(super) fn layout_inline_nodes_with_link<'doc>(
    engine: &mut LayoutEngine<'_>,
    nodes: &[&'doc Node],
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    start_y: i32,
    paint: bool,
    link_href: Option<Rc<str>>,
) -> Result<i32, String> {
    let mut tokens = Vec::new();
    let mut cursor = InlineCursor::default();

    for &node in nodes {
        collect_tokens(
            engine,
            node,
            parent_style,
            ancestors,
            paint,
            link_href.clone(),
            &mut cursor,
            &mut tokens,
            content_box.width,
        )?;
    }

    // css-writing-modes-3 section 3.2: a vertical writing mode routes the
    // inline content to the vertical column layout (the inline direction
    // runs top-to-bottom; the block direction right/left-to-left).
    if parent_style.writing_mode != crate::style::WritingMode::HorizontalTb {
        return layout_vertical_tokens(engine, &tokens, parent_style, content_box, start_y, paint);
    }
    layout_tokens(
        engine,
        &tokens,
        parent_style,
        ancestors,
        content_box,
        start_y,
        paint,
    )
}


/// css-writing-modes-3 sections 3.2/7.1/7.3: vertical writing modes — the
/// inline direction runs top-to-bottom and the block direction runs
/// right-to-left (vertical-rl) or left-to-right (vertical-lr). The engine
/// renders one character per DrawText command stacked vertically (the
/// upright glyph approximation; rotated Latin glyphs for text-orientation:
/// mixed/sideways are the painter-level follow-up).
pub(super) fn layout_vertical_tokens(
    engine: &mut LayoutEngine<'_>,
    tokens: &[InlineToken<'_>],
    parent_style: &ComputedStyle,
    content_box: Rect,
    _start_y: i32,
    paint: bool,
) -> Result<i32, String> {
    let base_style = engine.text_style_for(parent_style);
    let metrics = engine.measurer.font_metrics_px(base_style);
    let char_advance = parent_style.font_size_px.max(1) as i32;
    // The column width: the line box's inline-size in the vertical mode —
    // the line-height when set, else ~1.15em.
    let column_width = parent_style
        .line_height
        .resolve_px(parent_style.font_size_px)
        .map(|value| value.max(1))
        .unwrap_or((parent_style.font_size_px as f32 * 1.15).round() as i32)
        .max(char_advance);
    let content_height = content_box.height.max(char_advance);
    let chars_per_column = (content_height / char_advance).max(1) as usize;

    // Flatten the tokens into a logical character stream (Word/Space/Newline).
    #[derive(Clone)]
    struct VChar {
        ch: char,
        style: TextStyle,
        visible: bool,
        link: Option<Rc<str>>,
    }
    let mut stream: Vec<VChar> = Vec::new();
    for token in tokens {
        match token {
            InlineToken::Word(text, style, visible, link) => {
                for ch in text.chars() {
                    stream.push(VChar { ch, style: *style, visible: *visible, link: link.clone() });
                }
            }
            InlineToken::Space(style, visible, link) => {
                stream.push(VChar { ch: ' ', style: *style, visible: *visible, link: link.clone() });
            }
            InlineToken::Newline => {
                // A forced break starts a new column (the inline direction
                // break in a vertical mode).
                stream.push(VChar { ch: '\n', style: base_style, visible: false, link: None });
            }
            // The remaining inline tokens (spacers, atomic inline boxes,
            // element markers) contribute no vertical text characters.
            _ => {}
        }
    }

    // Split into columns: a '\n' or the height exhaustion starts one.
    let mut columns: Vec<Vec<&VChar>> = vec![Vec::new()];
    for vc in &stream {
        if vc.ch == '\n' {
            columns.push(Vec::new());
            continue;
        }
        let last = columns.last_mut().unwrap();
        if last.len() >= chars_per_column {
            columns.push(Vec::new());
        }
        columns.last_mut().unwrap().push(vc);
    }
    // Trailing empty columns collapse (no phantom columns for a final break).
    while columns.len() > 1 && columns.last().map(|c| c.is_empty()).unwrap_or(false) {
        columns.pop();
    }

    // Column x positions: vertical-rl stacks right-to-left (the first
    // column at the content box's right edge); vertical-lr left-to-right.
    let rl = parent_style.writing_mode == crate::style::WritingMode::VerticalRl;
    let column_count = columns.len();
    for (ci, column) in columns.iter().enumerate() {
        let ci_i32 = ci as i32;
        let column_x = if rl {
            content_box
                .x
                .saturating_add(content_box.width)
                .saturating_sub((ci_i32 + 1) * column_width)
        } else {
            content_box.x.saturating_add(ci_i32 * column_width)
        };
        for (ri, vc) in column.iter().enumerate() {
            if !paint || !vc.visible || vc.ch == ' ' {
                continue;
            }
            // The baseline sits ~1em below the glyph top (the upright
            // approximation); the descent trims the stack height.
            let y_px = content_box.y
                .saturating_add(ri as i32 * char_advance)
                .saturating_add(metrics.ascent_px.max(char_advance));
            engine.list.commands.push(DisplayCommand::Text(DrawText {
                x_px: column_x,
                y_px,
                text: vc.ch.to_string(),
                style: vc.style,
            }));
            if let Some(href) = &vc.link {
                engine.link_regions.push(LinkHitRegion {
                    href: href.clone(),
                    x_px: column_x,
                    y_px: content_box.y.saturating_add(ri as i32 * char_advance),
                    width_px: column_width,
                    height_px: char_advance,
                    is_fixed: engine.fixed_depth > 0,
                });
            }
        }
    }
    // The flow bottom: the vertical content fills the assigned box height
    // (the orthogonal-flow child's block size; §7.3.1's available space).
    let used_columns = column_count.min(
        (content_box.width / column_width.max(1)).max(1) as usize,
    );
    Ok(content_box.y.saturating_add(content_height.max(
        used_columns as i32 * column_width,
    )))
}

pub(super) fn measure_inline_nodes<'doc>(
    engine: &LayoutEngine<'_>,
    nodes: &[&'doc Node],
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<Size, String> {
    let mut tokens = Vec::new();
    let mut cursor = InlineCursor::default();

    for &node in nodes {
        collect_tokens(
            engine,
            node,
            parent_style,
            ancestors,
            false,
            None,
            &mut cursor,
            &mut tokens,
            max_width,
        )?;
    }

    measure_tokens(engine, &tokens, parent_style, max_width)
}

#[derive(Default)]
struct InlineCursor {
    pending_space: Option<PendingSpace>,
}

#[derive(Clone, Debug)]
struct PendingSpace {
    style: TextStyle,
    visible: bool,
    link_href: Option<Rc<str>>,
}

impl InlineCursor {
    fn mark_pending_space(&mut self, style: TextStyle, visible: bool, link_href: Option<Rc<str>>) {
        self.pending_space = Some(PendingSpace {
            style,
            visible,
            link_href,
        });
    }

    fn clear_pending_space(&mut self) {
        self.pending_space = None;
    }

    fn flush_pending_space<'doc>(&mut self, out: &mut Vec<InlineToken<'doc>>) {
        let Some(space) = self.pending_space.take() else {
            return;
        };
        if matches!(out.last(), Some(InlineToken::Newline) | None) {
            return;
        }
        out.push(InlineToken::Space(
            space.style,
            space.visible,
            space.link_href,
        ));
    }
}

/// css2.1 section 12.3: resolves open-quote/close-quote markers against the
/// element's 'quotes' pairs and the running quote depth. open-quote emits
/// the current pair's opening string and descends; close-quote at depth 0
/// emits nothing, otherwise it emits the closing string and ascends.
/// no-open-quote/no-close-quote move the depth without emitting.
fn resolve_quote_markers(
    text: &str,
    quotes: &[(String, String)],
    depth: &std::cell::Cell<i32>,
) -> String {
    let mut out = String::new();
    let mut d = depth.get().max(0);
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x01 {
            let Some(close) = text[i + 1..].find(0x01 as char) else {
                break;
            };
            let tag = &text[i + 1..i + 1 + close];
            match tag {
                "OQ" => {
                    if let Some(pair) = quotes.get((d as usize).min(quotes.len().saturating_sub(1))) {
                        if !quotes.is_empty() {
                            out.push_str(&pair.0);
                        }
                    }
                    d += 1;
                }
                "CQ" => {
                    if d > 0 {
                        d -= 1;
                        if let Some(pair) =
                            quotes.get((d as usize).min(quotes.len().saturating_sub(1)))
                        {
                            if !quotes.is_empty() {
                                out.push_str(&pair.1);
                            }
                        }
                    }
                }
                "NO" => d += 1,
                "NC" => {
                    if d > 0 {
                        d -= 1;
                    }
                }
                _ => {}
            }
            i = i + 1 + close + 1;
            continue;
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    depth.set(d);
    out
}

fn collect_tokens<'doc>(
    engine: &LayoutEngine<'_>,
    node: &'doc Node,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    paint: bool,
    link_href: Option<Rc<str>>,
    cursor: &mut InlineCursor,
    out: &mut Vec<InlineToken<'doc>>,
    max_width: i32,
) -> Result<(), String> {
    match node {
        Node::Text(text) => {
            let visible = paint && parent_style.visibility == Visibility::Visible;
            // css2.1 section 12.3: open-quote/close-quote markers resolve
            // with the element's 'quotes' pairs and the document-order
            // quote depth (the tokens reach the layout in document order).
            let owned_text;
            let text: &str = if text.contains('\u{1}') {
                owned_text =
                    resolve_quote_markers(text, &parent_style.quotes, &engine.quote_depth);
                &owned_text
            } else {
                text
            };
            let transformed = parent_style.text_transform.apply(&text);
            // css-writing-modes-3 section 2.4: the Unicode bidi reordering
            // (UAX9, HL1: the base level comes from the element's
            // direction). The reorder runs per inline text node —
            // cross-element line scoping is the follow-up. bidi-override
            // forces every character to the direction's level (X5/X6);
            // embed/isolate open an embedding level.
            let bidi_owned;
            let text: &str = {
                // css-text-3 section 2.1: the TRANSFORMED text feeds the
                // bidi pass (the case change precedes the reordering).
                let base_level: u8 = match parent_style.direction {
                    crate::style::Direction::Rtl => 1,
                    crate::style::Direction::Ltr => 0,
                };
                let override_level: Option<u8> = match parent_style.unicode_bidi {
                    crate::style::UnicodeBidi::BidiOverride
                    | crate::style::UnicodeBidi::IsolateOverride => Some(base_level),
                    _ => None,
                };
                if crate::layout::bidi::contains_rtl(&transformed)
                    || parent_style.direction == crate::style::Direction::Rtl
                {
                    bidi_owned = crate::layout::bidi::reorder(&transformed, base_level, override_level);
                    bidi_owned.as_str()
                } else {
                    transformed.as_ref()
                }
            };
            push_text(
                text,
                engine.text_style_for(parent_style),
                visible,
                link_href,
                cursor,
                out,
                parent_style.white_space_pre,
                parent_style.white_space_break_spaces,
            );
            Ok(())
        }
        Node::Element(el) => {
            let mut style = engine.styles.compute_style_in_viewport(
                el,
                parent_style,
                ancestors,
                engine.viewport.width_px,
                engine.viewport.height_px,
            );
            engine.apply_style_transitions(el, &mut style);
            if style.display == Display::None {
                return Ok(());
            }

            if el.name == "br" {
                out.push(InlineToken::Newline);
                cursor.clear_pending_space();
                return Ok(());
            }

            // pointer-events:none (inherited) makes the whole subtree's links
            // unclickable: drop the inherited href at this boundary.
            let link_href = if style.pointer_events_none {
                None
            } else {
                anchor_href(el).or(link_href)
            };
            let paint = paint && style.visibility == Visibility::Visible;
            if is_replaced_element(el) {
                cursor.flush_pending_space(out);
                let size = measure_replaced_element_outer_size(el, &style, max_width)?;
                let margin = style.resolved_margin(max_width);
                out.push(InlineToken::ElementBox(InlineElementBox {
                    element: el,
                    break_inside_avoid: style.break_inside_avoid,
                    style,
                    size,
                    visible: paint,
                    link_href,
                    margin,
                }));
                return Ok(());
            }
            let display = style.display;
            ancestors.push(el);
            match display {
                Display::Inline => {
                    let padding = style.padding.resolve_px(max_width);
                    let margin = style.resolved_margin(max_width);
                    push_inline_spacing(out, margin.left);
                    out.push(InlineToken::ElementStart(el, style.clone(), paint));
                    push_inline_spacing(out, padding.left);
                    for child in &el.children {
                        collect_tokens(
                            engine,
                            child,
                            &style,
                            ancestors,
                            paint,
                            link_href.clone(),
                            cursor,
                            out,
                            max_width,
                        )?;
                    }
                    push_inline_spacing(out, padding.right);
                    out.push(InlineToken::ElementEnd(el, style.clone(), paint));
                    push_inline_spacing(out, margin.right);
                }
                _ => {
                    cursor.flush_pending_space(out);
                    let size = measure_inline_element_outer_size(
                        engine, el, &style, ancestors, max_width,
                    )?;
                    let margin = style.resolved_margin(max_width);
                    out.push(InlineToken::ElementBox(InlineElementBox {
                        element: el,
                        break_inside_avoid: style.break_inside_avoid,
                        style,
                        size,
                        visible: paint,
                        link_href,
                        margin,
                    }));
                }
            }
            ancestors.pop();
            Ok(())
        }
    }
}

fn anchor_href(element: &Element) -> Option<Rc<str>> {
    if element.name != "a" {
        return None;
    }
    let href = element.attributes.get("href")?.trim();
    if href.is_empty() {
        return None;
    }
    Some(Rc::from(href))
}

pub(super) fn is_replaced_element(element: &Element) -> bool {
    // progress is a replaced element: its rendering is a UA-drawn bar driven
    // by the value/max attributes (WHATWG HTML §3.2.1: a UA must update the
    // presentation when a script changes them).
    if element.name == "object" {
        // WHATWG HTML §4.8.6: an object whose data is an image renders as
        // a replaced element; any failing load falls back to the element's
        // children (the inline flow — the nested fallback chain).
        if let Some(data) = element.attributes.get("data") {
            let path = data.split(',').next().unwrap_or("");
            if data.starts_with("data:image/") {
                return true;
            }
            let _ = path;
        }
        return false;
    }
    matches!(
        element.name.as_str(),
        "img" | "input" | "svg" | "canvas" | "progress"
    )
}

fn push_inline_spacing<'doc>(out: &mut Vec<InlineToken<'doc>>, width: i32) {
    let width = width.max(0);
    if width == 0 {
        return;
    }
    out.push(InlineToken::Spacer(Size { width, height: 0 }));
}

fn measure_inline_element_outer_size<'doc>(
    engine: &LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<Size, String> {
    let max_width = max_width.max(0);
    let margin = style.resolved_margin(max_width);
    let available_border_width = max_width
        .saturating_sub(margin.left.saturating_add(margin.right))
        .max(0);

    let padding = style.padding.resolve_px(max_width);
    let inset = super::add_edges(style.border_width, padding);
    let horizontal_inset = inset.left.saturating_add(inset.right);
    let vertical_inset = inset.top.saturating_add(inset.bottom);

    let mut border_width = if let Some(width) = style.width_px {
        style.resolve_with_font(width, max_width).max(0)
    } else {
        let available_content_width = available_border_width
            .saturating_sub(horizontal_inset)
            .max(0);
        let nodes: Vec<&Node> = element.children.iter().collect();
        let content_size =
            measure_inline_nodes(engine, &nodes, style, ancestors, available_content_width)?;
        content_size.width.saturating_add(horizontal_inset)
    };

    if let Some(min_width) = style.min_width_px {
        border_width = border_width.max(min_width.resolve_px(max_width).max(0));
    }
    if let Some(max_width_value) = style.max_width_px {
        border_width = border_width.min(style.resolve_with_font(max_width_value, max_width).max(0));
    }
    border_width = border_width.min(available_border_width).max(0);

    let mut border_height = if let Some(height) = style.height_px {
        height.max(0)
    } else {
        let available_content_width = border_width.saturating_sub(horizontal_inset).max(0);
        let nodes: Vec<&Node> = element.children.iter().collect();
        let content_size =
            measure_inline_nodes(engine, &nodes, style, ancestors, available_content_width)?;
        content_size.height.saturating_add(vertical_inset)
    };

    if let Some(min_height) = style.min_height_px {
        border_height = border_height.max(style.resolve_with_font(min_height, available_border_width).max(0));
    }

    Ok(Size {
        width: margin
            .left
            .saturating_add(border_width)
            .saturating_add(margin.right),
        height: margin
            .top
            .saturating_add(border_height)
            .saturating_add(margin.bottom),
    })
}

pub(super) fn measure_replaced_element_outer_size(
    element: &Element,
    style: &ComputedStyle,
    max_width: i32,
) -> Result<Size, String> {
    let max_width = max_width.max(0);
    let margin = style.resolved_margin(max_width);
    let available_border_width = max_width
        .saturating_sub(margin.left.saturating_add(margin.right))
        .max(0);

    let padding = style.padding.resolve_px(max_width);
    let inset = super::add_edges(style.border_width, padding);
    let horizontal_inset = inset.left.saturating_add(inset.right);
    let vertical_inset = inset.top.saturating_add(inset.bottom);

    let mut content_width = style
        .width_px
        .map(|width| width.resolve_px(max_width).max(0).saturating_sub(horizontal_inset).max(0));
    let mut content_height = style
        .height_px
        .map(|height| height.max(0).saturating_sub(vertical_inset).max(0));

    let (intrinsic_width, intrinsic_height) = intrinsic_dimensions(element, style);
    let ratio = intrinsic_aspect_ratio(element, intrinsic_width, intrinsic_height);

    match (content_width, content_height) {
        (Some(_), Some(_)) => {}
        (Some(width), None) => {
            if let Some(ratio) = ratio {
                content_height = Some(((width as f32) / ratio).round() as i32);
            } else {
                content_height = intrinsic_height;
            }
        }
        (None, Some(height)) => {
            if let Some(ratio) = ratio {
                content_width = Some(((height as f32) * ratio).round() as i32);
            } else {
                content_width = intrinsic_width;
            }
        }
        (None, None) => {
            content_width = intrinsic_width;
            content_height = intrinsic_height;
        }
    }

    let mut border_width = content_width
        .unwrap_or(0)
        .max(0)
        .saturating_add(horizontal_inset);
    let mut border_height = content_height
        .unwrap_or(0)
        .max(0)
        .saturating_add(vertical_inset);

    if let Some(min_width) = style.min_width_px {
        border_width = border_width.max(min_width.resolve_px(max_width).max(0));
    }
    if let Some(max_width_value) = style.max_width_px {
        border_width = border_width.min(style.resolve_with_font(max_width_value, max_width).max(0));
    }
    border_width = border_width.min(available_border_width).max(0);

    if let Some(min_height) = style.min_height_px {
        border_height = border_height.max(style.resolve_with_font(min_height, available_border_width).max(0));
    }

    Ok(Size {
        width: margin
            .left
            .saturating_add(border_width)
            .saturating_add(margin.right),
        height: margin
            .top
            .saturating_add(border_height)
            .saturating_add(margin.bottom),
    })
}

fn intrinsic_dimensions(element: &Element, style: &ComputedStyle) -> (Option<i32>, Option<i32>) {
    let mut width = element
        .attributes
        .get("width")
        .and_then(|value| parse_dimension(value))
        .and_then(|value| i32::try_from(value.round() as i64).ok())
        .filter(|value| *value > 0);
    let mut height = element
        .attributes
        .get("height")
        .and_then(|value| parse_dimension(value))
        .and_then(|value| i32::try_from(value.round() as i64).ok())
        .filter(|value| *value > 0);

    if element.name == "svg" {
        if let Some((w, h)) = parse_svg_viewbox_dimensions(element.attributes.get("viewbox")) {
            if width.is_none() {
                width = Some(w.round() as i32);
            }
            if height.is_none() {
                height = Some(h.round() as i32);
            }
        }
    }

    if element.name == "input" {
        let (default_width, default_height) = intrinsic_input_content_dimensions(element, style);
        if width.is_none() {
            width = default_width;
        }
        if height.is_none() {
            height = default_height;
        }
    }

    if element.name == "canvas" {
        // HTML canvas default backing size: 300x150 CSS px.
        if width.is_none() {
            width = Some(CANVAS_DEFAULT_WIDTH_PX);
        }
        if height.is_none() {
            height = Some(CANVAS_DEFAULT_HEIGHT_PX);
        }
    }

    if element.name == "object" {
        let (w, h) = object_intrinsic_dimensions(element);
        if width.is_none() {
            width = w;
        }
        if height.is_none() {
            height = h;
        }
    }

    if element.name == "img" {
        // WHATWG HTML section 4.8.4.1: an img's natural size comes from the
        // decoded image data; the width/height attributes are only
        // presentational hints. A data: URI decodes synchronously (the
        // object path does the same), so the natural size is available at
        // layout time (the acid2's image-height-test img has neither
        // attribute and must still occupy its 64x64 natural box).
        if width.is_none() || height.is_none() {
            if let Some(src) = element.attributes.get("src") {
                if let Some(image) = crate::resources::decode_data_uri_image(src) {
                    if width.is_none() {
                        width = Some(image.width.max(0) as i32);
                    }
                    if height.is_none() {
                        height = Some(image.height.max(0) as i32);
                    }
                }
            }
        }
    }

    (width, height)
}

/// The object's natural image size (the data URI's decoded dimensions —
/// WHATWG HTML section 4.8.6: the replaced object's intrinsic size).
fn object_intrinsic_dimensions(element: &Element) -> (Option<i32>, Option<i32>) {
    let Some(data) = element.attributes.get("data") else {
        return (None, None);
    };
    if !data.starts_with("data:image/") {
        return (None, None);
    }
    if let Some(image) = crate::resources::decode_data_uri_image(data) {
        return (
            Some(image.width.max(0) as i32),
            Some(image.height.max(0) as i32),
        );
    }
    (None, None)
}

fn intrinsic_input_content_dimensions(
    element: &Element,
    style: &ComputedStyle,
) -> (Option<i32>, Option<i32>) {
    let font_size_px = style.font_size_px.max(0);
    let line_height_px = style
        .line_height
        .resolve_px(font_size_px)
        .unwrap_or(font_size_px)
        .max(0)
        .max(1);

    let input_type = element
        .attributes
        .get("type")
        .unwrap_or("text")
        .trim()
        .to_ascii_lowercase();

    let width = match input_type.as_str() {
        "submit" | "button" | "reset" => {
            let mut label = element.attributes.get("value").unwrap_or("").trim();
            if label.is_empty() {
                label = match input_type.as_str() {
                    "reset" => "Reset",
                    _ => "Submit",
                };
            }
            let chars = label.chars().count() as i32;
            let approximate_char_width_px = ((font_size_px as f32) * 0.6).round() as i32;
            let letter_spacing_px = style.letter_spacing_px.max(0);
            let spacing_px = letter_spacing_px.saturating_mul(chars.saturating_sub(1)).max(0);
            let text_px = approximate_char_width_px.saturating_mul(chars).saturating_add(spacing_px);
            Some(text_px.saturating_add(font_size_px / 2).max(font_size_px * 2).max(1))
        }
        _ => Some(font_size_px.saturating_mul(10).max(80).max(1)),
    };

    (width, Some(line_height_px))
}

fn intrinsic_aspect_ratio(
    element: &Element,
    intrinsic_width: Option<i32>,
    intrinsic_height: Option<i32>,
) -> Option<f32> {
    if element.name == "input" {
        return None;
    }
    if element.name == "svg" {
        if let Some((w, h)) = parse_svg_viewbox_dimensions(element.attributes.get("viewbox")) {
            if h > 0.0 {
                return Some(w / h);
            }
        }
    }

    let w = intrinsic_width? as f32;
    let h = intrinsic_height? as f32;
    if h <= 0.0 {
        return None;
    }
    Some(w / h)
}

fn parse_number(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok()
}

fn parse_dimension(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.ends_with('%') {
        return None;
    }

    let number = trimmed
        .strip_suffix("px")
        .or_else(|| trimmed.strip_suffix("PX"))
        .unwrap_or(trimmed);
    parse_number(number)
}

fn parse_svg_viewbox_dimensions(view_box: Option<&str>) -> Option<(f32, f32)> {
    let view_box = view_box?.trim();
    if view_box.is_empty() {
        return None;
    }

    let parts: Vec<&str> = view_box
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 4 {
        return None;
    }

    let width = parse_number(parts[2])?;
    let height = parse_number(parts[3])?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some((width, height))
}

pub(super) fn serialize_element_xml_with_transforms(
    element: &Element,
    vars: &crate::style::CustomProperties,
    transforms: &HashMap<usize, [f32; 6]>,
    paint: &HashMap<usize, super::svg_xml::SvgPaintOverride>,
) -> String {
    super::svg_xml::serialize_element_xml_with_transforms(element, vars, transforms, paint)
}

fn push_text<'doc>(
    text: &str,
    style: TextStyle,
    visible: bool,
    link_href: Option<Rc<str>>,
    cursor: &mut InlineCursor,
    out: &mut Vec<InlineToken<'doc>>,
    pre: bool,
    break_spaces: bool,
) {
    let mut iter = text.chars().peekable();
    while let Some(ch) = iter.next() {
        if is_collapsible_whitespace(ch) {
            if pre {
                // white-space: pre keeps every character: a run of spaces and
                // a line break travel through as words/breaks.
                if ch == '\n' {
                    cursor.flush_pending_space(out);
                    out.push(InlineToken::Newline);
                    continue;
                }
                cursor.flush_pending_space(out);
                let mut spaces = String::new();
                spaces.push(ch);
                while let Some(&next) = iter.peek() {
                    if !next.is_whitespace() || next == '\n' { break; }
                    spaces.push(next);
                    iter.next();
                }
                out.push(InlineToken::Word(spaces, style, visible, link_href.clone()));
                continue;
            }
            cursor.mark_pending_space(style, visible, link_href.clone());
            continue;
        }

        cursor.flush_pending_space(out);

        let mut word = String::new();
        word.push(ch);
        while let Some(&next) = iter.peek() {
            if is_collapsible_whitespace(next) {
                break;
            }
            word.push(next);
            iter.next();
        }
        out.push(InlineToken::Word(word, style, visible, link_href.clone()));
    }
}

/// css-text-3 section 4: the collapsible whitespace set — U+00A0 (no-break
/// space) renders as a real character and never collapses.
pub(crate) fn is_collapsible_whitespace_pub(ch: char) -> bool {
    is_collapsible_whitespace(ch)
}

fn is_collapsible_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn layout_tokens<'doc>(
    engine: &mut LayoutEngine<'_>,
    tokens: &[InlineToken<'doc>],
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    start_y: i32,
    paint: bool,
) -> Result<i32, String> {
    let mut lines: Vec<Line<'doc>> = Vec::new();
    let base_style = engine.text_style_for(parent_style);
    let base_metrics = engine.measurer.font_metrics_px(base_style);
    let explicit_line_height_px = parent_style
        .line_height
        .resolve_px(parent_style.font_size_px)
        .map(|value| value.max(1));
    let mut line = Line::new(explicit_line_height_px, base_metrics);
    // css-text-3: text-indent shifts the FIRST line's start (signed;
    // percentages resolve against the content width).
    let first_indent_px = parent_style
        .text_indent
        .map(|length| match length {
            crate::style::CssLength::Px(px) => px,
            crate::style::CssLength::Percent(pct) => {
                ((content_box.width.max(0) as f32) * (pct / 100.0)).round() as i32
            }
            crate::style::CssLength::Calc { .. } => 0,
            // css-values-3 section 5.1.1: text-indent's em resolves against
            // the element's own cascaded font-size.
            crate::style::CssLength::Em(f) => {
                (f * parent_style.font_size_px.max(0) as f32).round() as i32
            }
        })
        .unwrap_or(0);
    // css-multicol-1: N balanced columns split the content box; each column
    // wraps independently and the columns fill top-to-bottom, left-to-right.
    let column_count = parent_style.column_count.unwrap_or(1).max(1) as usize;
    let column_gap = if column_count > 1 {
        parent_style.flex_gap_px.max(0)
    } else {
        0
    };
    let column_width = if column_count > 1 {
        content_box
            .width
            .saturating_sub(column_gap.saturating_mul(column_count as i32 - 1))
            .max(0)
            / column_count as i32
    } else {
        content_box.width
    };
    // The balanced column height: the single-column text height / N.
    let column_height = if column_count > 1 {
        let single = measure_tokens(engine, tokens, parent_style, column_width)
            .map(|s| s.height)
            .unwrap_or(0)
            .max(1);
        (single + column_count as i32 - 1) / column_count as i32
    } else {
        0
    };
    // The per-line column and the in-column y offset (parallel to `lines`).
    let mut line_cols: Vec<usize> = Vec::new();
    let mut line_ys: Vec<i32> = Vec::new();
    let mut current_col = 0usize;
    let mut col_y = 0i32;
    let mut x_px = first_indent_px;
    // white-space: nowrap — the text flows past the container width without
    // breaking (the Newline token still breaks, per CSS).
    let nowrap = parent_style.white_space_nowrap;
    let mut open_inline: Vec<(&'doc Element, ComputedStyle, bool, i32, i32)> = Vec::new();

    for token in tokens {
        match token {
            InlineToken::Newline => {
                trim_trailing_spaces(&mut line);
                line_cols.push(current_col);
                line_ys.push(col_y);
                col_y += line.height_px.max(0);
                if column_height > 0 && col_y >= column_height {
                    current_col += 1;
                    col_y = 0;
                }
                lines.push(std::mem::replace(
                    &mut line,
                    Line::new(explicit_line_height_px, base_metrics),
                ));
                x_px = 0;
            }
            InlineToken::Space(style, visible, link_href) => {
                if x_px == 0 {
                    continue;
                }
                // css-text-3 section 7.1: the word-spacing is added at each
                // word separator (never inverting the space itself).
                let space_width_px = engine
                    .measurer
                    .text_width_px(" ", *style)?
                    .saturating_add(style.word_spacing_px)
                    .max(0);
                if x_px.saturating_add(space_width_px) > column_width {
                    continue;
                }
                let metrics = engine.measurer.font_metrics_px(*style);
                line.push(Fragment::Text(
                    " ".to_owned(),
                    *style,
                    space_width_px,
                    metrics,
                    *visible,
                    link_href.clone(),
                ));
                x_px = x_px.saturating_add(space_width_px);
            }
            InlineToken::Word(text, style, visible, link_href) => {
                if text.is_empty() {
                    continue;
                }
                // css-text-3 section 4.2: a preserved tab advances by the
                // tab-size measure (uniform expansion approximation).
                let expanded;
                if std::env::var_os("OAB_TAB_DEBUG").is_some() {
                    eprintln!("TABDBG word={:?} tab_size_px={}", text, style.tab_size_px);
                }
                let text: &str = if text.contains('\t') && style.tab_size_px > 0 {
                    let space_px = engine.measurer.text_width_px(" ", *style)?.max(1);
                    let count = ((style.tab_size_px as f32) / (space_px as f32))
                        .round()
                        .max(1.0) as usize;
                    expanded = text.replace('\t', &" ".repeat(count));
                    &expanded
                } else {
                    text
                };
                let word_width_px = engine.measurer.text_width_px(text, *style)?;
                // css-text-3 section 5.4: an otherwise-unbreakable string that
                // cannot fit a full line breaks at an arbitrary point when
                // overflow-wrap allows it (break-word/anywhere).
                // css-text-3 section 5.1: break-all makes every letter a
                // soft wrap opportunity.
                let break_all = parent_style.word_break == crate::style::WordBreak::BreakAll
                    || parent_style.line_break == crate::style::LineBreakStyle::Anywhere;
                let wrap_allowed = matches!(
                    parent_style.overflow_wrap,
                    crate::style::OverflowWrap::BreakWord | crate::style::OverflowWrap::Anywhere
                );
                if !nowrap
                    && (break_all
                        || (wrap_allowed && word_width_px > column_width))
                {
                    // Break per character (grapheme clusters beyond ASCII are
                    // approximated by chars; no hyphen is inserted).
                    let metrics = engine.measurer.font_metrics_px(*style);
                    let mut piece = String::new();
                    let mut piece_width = 0i32;
                    let mut used = x_px;
                    // css-text-3 section 5.1 + UAX14 GL: line-break: anywhere
                    // still honors the non-breaking class — no break before
                    // or after U+00A0.
                    let mut prev_ch: Option<char> = None;
                    for ch in text.chars() {
                        let ch_width = engine
                            .measurer
                            .text_width_px(&ch.to_string(), *style)
                            .unwrap_or(0);
                        let gl_forbidden =
                            prev_ch == Some('\u{00A0}') || ch == '\u{00A0}';
                        if used != 0
                            && !gl_forbidden
                            && used.saturating_add(ch_width) > column_width
                        {
                            line.push(Fragment::Text(
                                std::mem::take(&mut piece),
                                *style,
                                piece_width,
                                metrics,
                                *visible,
                                link_href.clone(),
                            ));
                            trim_trailing_spaces(&mut line);
                            line_cols.push(current_col);
                            line_ys.push(col_y);
                            col_y += line.height_px.max(0);
                            if column_height > 0 && col_y >= column_height {
                                current_col += 1;
                                col_y = 0;
                            }
                            lines.push(std::mem::replace(
                                &mut line,
                                Line::new(explicit_line_height_px, base_metrics),
                            ));
                            x_px = 0;
                            used = 0;
                            piece_width = 0;
                        }
                        piece.push(ch);
                        piece_width = piece_width.saturating_add(ch_width);
                        used = used.saturating_add(ch_width);
                        prev_ch = Some(ch);
                    }
                    if !piece.is_empty() {
                        line.push(Fragment::Text(
                            piece,
                            *style,
                            piece_width,
                            metrics,
                            *visible,
                            link_href.clone(),
                        ));
                        x_px = used;
                    }
                    continue;
                }
                if !nowrap && x_px != 0 && x_px.saturating_add(word_width_px) > column_width {
                    trim_trailing_spaces(&mut line);
                    line_cols.push(current_col);
                    line_ys.push(col_y);
                    col_y += line.height_px.max(0);
                    if column_height > 0 && col_y >= column_height {
                        current_col += 1;
                        col_y = 0;
                    }
                    lines.push(std::mem::replace(
                        &mut line,
                        Line::new(explicit_line_height_px, base_metrics),
                    ));
                    x_px = 0;
                }

                let metrics = engine.measurer.font_metrics_px(*style);
                line.push(Fragment::Text(
                    text.to_owned(),
                    *style,
                    word_width_px,
                    metrics,
                    *visible,
                    link_href.clone(),
                ));
                x_px = x_px.saturating_add(word_width_px);
            }
            InlineToken::Spacer(size) => {
                line.push(Fragment::Spacer(*size));
                x_px = x_px.saturating_add(size.width);
            }
            InlineToken::ElementStart(el, style, visible) => {
                line.push(Fragment::ElementStart(el, style.clone(), *visible));
            }
            InlineToken::ElementEnd(el, style, visible) => {
                line.push(Fragment::ElementEnd(el, style.clone(), *visible));
            }
            InlineToken::ElementBox(b) => {
                // css-break-3: a break-inside: avoid box moves whole to the
                // next column when the remaining column height cannot hold
                // it.
                if b.break_inside_avoid && column_height > 0 {
                    let box_h = b.size.height.max(1);
                    if col_y < column_height && col_y + box_h > column_height {
                        trim_trailing_spaces(&mut line);
                        line_cols.push(current_col);
                        line_ys.push(col_y);
                        current_col += 1;
                        col_y = 0;
                        lines.push(std::mem::replace(
                            &mut line,
                            Line::new(explicit_line_height_px, base_metrics),
                        ));
                        x_px = 0;
                    }
                }
                if x_px != 0 && x_px.saturating_add(b.size.width) > column_width {
                    trim_trailing_spaces(&mut line);
                    line_cols.push(current_col);
                    line_ys.push(col_y);
                    col_y += line.height_px.max(0);
                    if column_height > 0 && col_y >= column_height {
                        current_col += 1;
                        col_y = 0;
                    }
                    lines.push(std::mem::replace(
                        &mut line,
                        Line::new(explicit_line_height_px, base_metrics),
                    ));
                    x_px = 0;
                }
                line.push(Fragment::ElementBox(b.clone()));
                x_px = x_px.saturating_add(b.size.width);
            }
        }
    }

    if !line.fragments.is_empty() {
        line_cols.push(current_col);
        line_ys.push(col_y);
        lines.push(line);
    }

    // css-ui-3 section 5.2: `text-overflow: ellipsis` — when the container
    // has overflow other than visible and a line's content overflows the
    // line box's end edge, hide the trailing content and render an
    // ellipsis character (U+2026) immediately adjacent to the end edge of
    // the remaining inline content.
    if parent_style.text_overflow == crate::style::TextOverflow::Ellipsis
        && parent_style.overflow_hidden
    {
        let ellipsis_w = engine
            .measurer
            .text_width_px("\u{2026}", base_style)?
            .max(0);
        for line in lines.iter_mut() {
            let line_width: i32 = line
                .fragments
                .iter()
                .map(|frag| match frag {
                    Fragment::Text(_, _, w, _, _, _) => *w,
                    Fragment::Spacer(size) => size.width,
                    Fragment::ElementBox(b) => b.size.width,
                    _ => 0,
                })
                .sum();
            if line_width <= column_width || line.fragments.is_empty() {
                continue;
            }
            // Shrink from the end: drop whole fragments, then clip the last
            // text fragment so the remaining line plus the ellipsis fits.
            let budget = (column_width - ellipsis_w).max(0);
            let mut used = 0i32;
            let mut cut: Option<(usize, Option<(String, TextStyle, i32, FontMetricsPx, bool, Option<Rc<str>>)>)> = None;
            for (fi, frag) in line.fragments.iter().enumerate() {
                let w = match frag {
                    Fragment::Text(_, _, w, _, _, _) => *w,
                    Fragment::Spacer(size) => size.width,
                    Fragment::ElementBox(b) => b.size.width,
                    _ => 0,
                };
                if used + w <= budget {
                    used += w;
                } else {
                    // Clip the text fragment's characters to the remainder.
                    if let Fragment::Text(text, style, _, metrics, visible, link) = frag {
                        let remain = (budget - used).max(0);
                        let mut acc = 0i32;
                        let mut end_char = 0usize;
                        for (chi, ch) in text.char_indices() {
                            let cw = engine
                                .measurer
                                .text_width_px(&ch.to_string(), *style)?
                                .max(0);
                            if acc + cw > remain {
                                break;
                            }
                            acc += cw;
                            end_char = chi + ch.len_utf8();
                        }
                        if end_char > 0 {
                            cut = Some((fi, Some((
                                text[..end_char].to_owned(),
                                *style,
                                acc,
                                *metrics,
                                *visible,
                                link.clone(),
                            ))));
                        } else {
                            cut = Some((fi, None));
                        }
                    } else {
                        cut = Some((fi, None));
                    }
                    break;
                }
            }
            if let Some((fi, clipped)) = cut {
                line.fragments.truncate(fi);
                if let Some(frag) = clipped {
                    line.fragments.push(Fragment::Text(
                        frag.0, frag.1, frag.2, frag.3, frag.4, frag.5,
                    ));
                }
                line.fragments.push(Fragment::Text(
                    "\u{2026}".to_owned(),
                    base_style,
                    ellipsis_w,
                    base_metrics,
                    true,
                    None,
                ));
            }
        }
    }

    let line_meta: Vec<(usize, i32)> = line_cols
        .iter()
        .zip(line_ys.iter())
        .map(|(c, y)| (*c, *y))
        .collect();
    let line_heights: Vec<i32> =
        lines.iter().map(|line| line.height_px.max(0)).collect();
    let mut line_no = 0usize;
    for (line_index, line) in lines.into_iter().enumerate() {
        let line_col = line_meta.get(line_index).copied().unwrap_or((0, 0)).0;
        let line_y = line_meta.get(line_index).copied().unwrap_or((0, 0)).1;
        // css-multicol-1: each column starts at its own x; the in-column y
        // offset stacks the lines inside it.
        let column_x = content_box.x
            + (line_col * ((column_width + column_gap) as usize)) as i32;
        // css-multicol-1 section 4: the column rule — the separator line at
        // each column's right edge (the first column_count - 1 edges; drawn
        // once per line's column, idempotent by the x check).
        if parent_style.column_rule_width > 0 && line_col + 1 < column_count {
            let rule_w = parent_style.column_rule_width.max(1);
            let rule_x = column_x + column_width + (column_gap / 2) - rule_w / 2;
            let color = parent_style
                .column_rule_color
                .unwrap_or(crate::geom::Color::BLACK);
            engine
                .list
                .commands
                .push(DisplayCommand::Rect(crate::render::DrawRect {
                    x_px: rule_x,
                    y_px: start_y,
                    width_px: rule_w,
                    height_px: content_box.height,
                    color,
                }));
        }
        let line_width = line.width_px;
        let align = parent_style.text_align;
        let x_offset = match align {
            TextAlign::Left => 0,
            TextAlign::Center => ((column_width - line_width) / 2).max(0),
            TextAlign::Right => (column_width - line_width).max(0),
        };
        
        // css-text-3: text-indent shifts the first line's draw start.
        let indent = if line_no == 0 { first_indent_px } else { 0 };
        line_no += 1;
        let y_px = start_y + line_y;

        let baseline_y = y_px.saturating_add(line.baseline_offset_px());
        let mut x_px = column_x
            .saturating_add(x_offset)
            .saturating_add(indent);
        for frag in line.fragments {
            match frag {
                Fragment::ElementStart(element, style, visible) => {
                    open_inline.push((element, style, visible, x_px, y_px));
                }
                Fragment::ElementEnd(element, _style, _visible) => {
                    if let Some(pos) = open_inline
                        .iter()
                        .rposition(|(open, _, _, _, _)| std::ptr::eq(*open, element))
                    {
                        let (_, open_style, open_visible, start_x, start_y) =
                            open_inline.remove(pos);
                        let rect = if start_y == y_px {
                            Rect {
                                x: start_x,
                                y: start_y,
                                width: x_px.saturating_sub(start_x).max(0),
                                height: line.height_px.max(1),
                            }
                        } else {
                            // The box wrapped across lines: cover from the
                            // first line's start to the last line's end.
                            let right = (column_x + column_width).max(x_px);
                            Rect {
                                x: start_x,
                                y: start_y,
                                width: right.saturating_sub(start_x).max(0),
                                height: (y_px + line.height_px).saturating_sub(start_y).max(1),
                            }
                        };
                        engine.record_element_rect(
                            element,
                            &open_style,
                            rect,
                            paint && open_visible,
                        );
                    }
                }
                Fragment::Text(text, style, width, _metrics, visible, link_href) => {
                    if paint && visible {
                        // css-content-3: a counter() placeholder token
                        // renders the layout-time counter value.
                        let resolved = if text.contains('\u{0}') {
                            resolve_counter_tokens(text.as_str(), engine)
                        } else {
                            text.clone()
                        };
                        engine.list.commands.push(DisplayCommand::Text(DrawText {
                            x_px,
                            y_px: baseline_y,
                            text: resolved,
                            style,
                        }));
                        // css-text-decor-3 section 3: emphasis marks — the
                        // mark glyph above (over) or below (under) each
                        // character, in the emphasis color. The mark lives on
                        // the parent computed style (inherited).
                        if let Some(mark) = &parent_style.text_emphasis_mark {
                            if !mark.is_empty() {
                                let mut mark_style = style.clone();
                                mark_style.color = parent_style
                                    .text_emphasis_color
                                    .unwrap_or(style.color);
                                let mut char_x = x_px;
                                for ch in text.chars() {
                                    let cw = engine
                                        .measurer
                                        .text_width_px(&ch.to_string(), style)?
                                        .max(0);
                                    let mark_y = if parent_style.text_emphasis_under {
                                        baseline_y + parent_style.font_size_px.max(1)
                                    } else {
                                        baseline_y - parent_style.font_size_px.max(1)
                                    };
                                    engine.list.commands.push(DisplayCommand::Text(DrawText {
                                        x_px: char_x,
                                        y_px: mark_y,
                                        text: mark.clone(),
                                        style: mark_style.clone(),
                                    }));
                                    char_x = char_x.saturating_add(cw);
                                }
                            }
                        }
                        // css-text-decor-3 section 2: the decoration
                        // lines (underline/line-through) drawn per text
                        // fragment — the underline sits ~1/8 font below
                        // the baseline, the line-through at ~1/2 the
                        // x-height above it; the color defaults to the
                        // text color (section 2.3).
                        if style.underline || style.line_through {
                            let deco_color = style
                                .decoration_color
                                .unwrap_or(style.color);
                            let line_style = style.decoration_style;
                            let thickness = style
                                .decoration_thickness_px
                                .filter(|t| *t > 0)
                                .unwrap_or((style.font_size_px / 14).max(1));
                            let mut push_line = |y: i32| {
                                let _ = &line_style;
                                engine.list.commands.push(DisplayCommand::Rect(
                                    crate::render::DrawRect {
                                        x_px,
                                        y_px: y,
                                        width_px: width,
                                        height_px: thickness,
                                        color: deco_color,
                                    },
                                ));
                            };
                            if style.underline {
                                let underline_y = baseline_y
                                    + (style.font_size_px * 9 / 8).max(1)
                                    - thickness;
                                push_line(underline_y);
                            }
                            if style.line_through {
                                let mid_y = baseline_y
                                    - (style.font_size_px / 3).max(1)
                                    - thickness / 2;
                                push_line(mid_y);
                            }
                        }
                        if let Some(href) = link_href {
                            engine.link_regions.push(LinkHitRegion {
                                href,
                                x_px,
                                y_px,
                                width_px: width,
                                height_px: line.height_px,
                                is_fixed: engine.fixed_depth > 0,
                            });
                        }
                    }
                    x_px = x_px.saturating_add(width);
                }
                Fragment::Spacer(size) => {
                    x_px = x_px.saturating_add(size.width);
                }
                Fragment::ElementBox(element_box) => {
                    let border_width = element_box
                        .size
                        .width
                        .saturating_sub(
                            element_box.margin.left.saturating_add(element_box.margin.right),
                        )
                        .max(0);
                    let border_height = element_box
                        .size
                        .height
                        .saturating_sub(
                            element_box.margin.top.saturating_add(element_box.margin.bottom),
                        )
                        .max(0);
                    // css2 §10.8.1: an inline replaced element's default
                    // baseline is its bottom edge, so the border box bottom
                    // sits on the line's baseline (y = baseline_y -
                    // margin.top - height). The engine only implements the
                    // vertical-align: baseline default; other boxes stay
                    // aligned to the line box top.
                    let box_y = if is_replaced_element(element_box.element) {
                        baseline_y
                            .saturating_sub(element_box.margin.top)
                            .saturating_sub(border_height)
                    } else {
                        y_px
                    };
                    let border_box = Rect {
                        x: x_px.saturating_add(element_box.margin.left),
                        y: box_y.saturating_add(element_box.margin.top),
                        width: border_width,
                        height: border_height,
                    };

                    let mut element_paint = paint && element_box.visible;
                    if element_paint && element_box.style.opacity == 0 {
                        element_paint = false;
                    }
                    // cssom-view-1 ch.6/8: inline-level boxes need element
                    // rects too (img.x/y, getBoundingClientRect on inline
                    // images) — the block/positioned paths record theirs.
                    engine.record_element_rect(
                        element_box.element,
                        &element_box.style,
                        border_box,
                        element_paint,
                    );
                    let opacity = element_box.style.opacity;
                    let needs_opacity_group = element_paint && opacity < 255;
                    if needs_opacity_group {
                        engine
                            .list
                            .commands
                            .push(DisplayCommand::PushOpacity(opacity));
                    }

                    if element_paint {
                        let _ =
                            engine.push_background(border_box, &element_box.style, border_box.height);

                        engine.paint_border(border_box, &element_box.style);

                        if is_replaced_element(element_box.element) {
                            let padding = element_box.style.padding.resolve_px(content_box.width);
                            let content_box = border_box.inset(super::add_edges(
                                element_box.style.border_width,
                                padding,
                            ));
                            engine.paint_replaced_content(
                                element_box.element,
                                &element_box.style,
                                ancestors,
                                content_box,
                            )?;
                        }

                        if let Some(href) = element_box.link_href.clone() {
                            // pointer-events:none subtrees are not clickable.
                            if !element_box.style.pointer_events_none {
                                engine.link_regions.push(LinkHitRegion {
                                    href,
                                    x_px: border_box.x,
                                    y_px: border_box.y,
                                    width_px: border_box.width,
                                    height_px: border_box.height,
                                    is_fixed: engine.fixed_depth > 0,
                                });
                            }
                        }
                    }

                    if !is_replaced_element(element_box.element) {
                        let padding = element_box.style.padding.resolve_px(content_box.width);
                        let content_box = border_box.inset(super::add_edges(
                            element_box.style.border_width,
                            padding,
                        ));
                        ancestors.push(element_box.element);
                        engine.layout_flow_children(
                            &element_box.element.children,
                            &element_box.style,
                            ancestors,
                            content_box,
                            element_paint,
                            None,
                            false,
                            true,
                        )
                        .map(|(h, _)| h)?;
                        ancestors.pop();
                    }

                    if needs_opacity_group {
                        engine
                            .list
                            .commands
                            .push(DisplayCommand::PopOpacity(opacity));
                    }

                    x_px = x_px.saturating_add(element_box.size.width);
                }
            }
        }


    }

    // css-multicol-1: the flow height is the tallest column's bottom; the
    // single-column flow keeps the sequential last-line bottom.
    let last_bottom = line_meta
        .last()
        .map(|(_, y)| y.saturating_add(line_heights.last().copied().unwrap_or(0)))
        .unwrap_or(0);
    if column_count == 1 {
        return Ok(last_bottom.max(0));
    }
    let mut max_bottom = 0i32;
    for (line_index, &(column, y)) in line_meta.iter().enumerate() {
        let bottom = y + line_heights.get(line_index).copied().unwrap_or(0);
        if column + 1 == column_count {
            max_bottom = max_bottom.max(bottom);
        }
    }
    Ok(max_bottom.max(0))
}

fn measure_tokens<'doc>(
    engine: &LayoutEngine<'_>,
    tokens: &[InlineToken<'doc>],
    parent_style: &ComputedStyle,
    max_width: i32,
) -> Result<Size, String> {
    let max_width = max_width.max(0);
    let mut lines: Vec<Line<'doc>> = Vec::new();
    let base_style = engine.text_style_for(parent_style);
    let base_metrics = engine.measurer.font_metrics_px(base_style);
    let explicit_line_height_px = parent_style
        .line_height
        .resolve_px(parent_style.font_size_px)
        .map(|value| value.max(1));
    let mut line = Line::new(explicit_line_height_px, base_metrics);
    let mut x_px = 0i32;
    // white-space: nowrap — the text flows past the container width without
    // breaking (the Newline token still breaks, per CSS).
    let nowrap = parent_style.white_space_nowrap;

    for token in tokens {
        match token {
            InlineToken::Newline => {
                trim_trailing_spaces(&mut line);
                lines.push(std::mem::replace(
                    &mut line,
                    Line::new(explicit_line_height_px, base_metrics),
                ));
                x_px = 0;
            }
            InlineToken::Space(style, _visible, _link_href) => {
                if x_px == 0 {
                    continue;
                }
                let space_width_px = engine.measurer.text_width_px(" ", *style)?;
                if x_px.saturating_add(space_width_px) > max_width {
                    continue;
                }
                let metrics = engine.measurer.font_metrics_px(*style);
                line.push(Fragment::Text(
                    " ".to_owned(),
                    *style,
                    space_width_px,
                    metrics,
                    false,
                    None,
                ));
                x_px = x_px.saturating_add(space_width_px);
            }
            InlineToken::Word(text, style, _visible, _link_href) => {
                if text.is_empty() {
                    continue;
                }
                let word_width_px = engine.measurer.text_width_px(text, *style)?;

                if !nowrap && x_px != 0 && x_px.saturating_add(word_width_px) > max_width {
                    trim_trailing_spaces(&mut line);
                lines.push(std::mem::replace(
                        &mut line,
                        Line::new(explicit_line_height_px, base_metrics),
                    ));
                    x_px = 0;
                }

                let metrics = engine.measurer.font_metrics_px(*style);
                line.push(Fragment::Text(
                    text.clone(),
                    *style,
                    word_width_px,
                    metrics,
                    false,
                    None,
                ));
                x_px = x_px.saturating_add(word_width_px);
            }
            InlineToken::Spacer(size) => {
                line.push(Fragment::Spacer(*size));
                x_px = x_px.saturating_add(size.width);
            }
            InlineToken::ElementStart(..) | InlineToken::ElementEnd(..) => {}
            InlineToken::ElementBox(b) => {
                if x_px != 0 && x_px.saturating_add(b.size.width) > max_width {
                    trim_trailing_spaces(&mut line);
                lines.push(std::mem::replace(
                        &mut line,
                        Line::new(explicit_line_height_px, base_metrics),
                    ));
                    x_px = 0;
                }
                line.push(Fragment::ElementBox(b.clone()));
                x_px = x_px.saturating_add(b.size.width);
            }
        }
    }

    if !line.fragments.is_empty() {
        lines.push(line);
    }

    let mut width_px = 0i32;
    let mut height_px = 0i32;
    for line in lines {
        width_px = width_px.max(line.width_px);
        height_px = height_px.saturating_add(line.height_px);
    }

    Ok(Size {
        width: width_px.max(0),
        height: height_px.max(0),
    })
}

#[derive(Clone, Debug)]
enum Fragment<'doc> {
    Text(String, TextStyle, i32, FontMetricsPx, bool, Option<Rc<str>>),
    Spacer(Size),
    ElementBox(InlineElementBox<'doc>),
    ElementStart(&'doc Element, ComputedStyle, bool),
    ElementEnd(&'doc Element, ComputedStyle, bool),
}

/// css-text-3 section 4.1: spaces at the end of a line are removed when the
/// line is closed.
fn trim_trailing_spaces(line: &mut Line) {
    while let Some(Fragment::Text(text, ..)) = line.fragments.last() {
        if text.chars().all(is_collapsible_whitespace) {
            line.fragments.pop();
        } else {
            break;
        }
    }
}

struct Line<'doc> {
    fragments: Vec<Fragment<'doc>>,
    width_px: i32,
    ascent_px: i32,
    descent_px: i32,
    height_px: i32,
    max_element_height_px: i32,
    explicit_line_height_px: Option<i32>,
}

impl<'doc> Line<'doc> {
    fn new(explicit_line_height_px: Option<i32>, base_metrics: FontMetricsPx) -> Line<'doc> {
        let ascent_px = base_metrics.ascent_px.max(1);
        let descent_px = base_metrics.descent_px.max(0);
        let text_height_px = ascent_px.saturating_add(descent_px).max(1);
        let height_px = explicit_line_height_px.unwrap_or(text_height_px).max(1);
        let mut line = Line {
            fragments: Vec::new(),
            width_px: 0,
            ascent_px,
            descent_px,
            height_px,
            max_element_height_px: 0,
            explicit_line_height_px,
        };
        line.recompute_height();
        line
    }

    fn push(&mut self, fragment: Fragment<'doc>) {
        match &fragment {
            Fragment::Text(_, _, width, metrics, _, _) => {
                self.width_px = self.width_px.saturating_add(*width);
                self.ascent_px = self.ascent_px.max(metrics.ascent_px.max(1));
                self.descent_px = self.descent_px.max(metrics.descent_px.max(0));
            }
            Fragment::Spacer(size) => {
                self.width_px = self.width_px.saturating_add(size.width);
            }
            Fragment::ElementBox(element_box) => {
                self.width_px = self.width_px.saturating_add(element_box.size.width);
                self.max_element_height_px = self
                    .max_element_height_px
                    .max(element_box.size.height.max(1));
                // css2 §10.8.1: a replaced box baseline-aligns with its
                // bottom edge on the line's baseline, so the line's ascent
                // must cover the box's extent above that baseline (top
                // margin + border box) and its descent the part below (the
                // bottom margin) — otherwise the baseline-aligned paint
                // position would overflow the line box.
                if is_replaced_element(element_box.element) {
                    let border_height = element_box
                        .size
                        .height
                        .saturating_sub(
                            element_box.margin.top.saturating_add(element_box.margin.bottom),
                        )
                        .max(0);
                    self.ascent_px = self
                        .ascent_px
                        .max(element_box.margin.top.saturating_add(border_height));
                    self.descent_px = self.descent_px.max(element_box.margin.bottom.max(0));
                }
            }
            Fragment::ElementStart(..) | Fragment::ElementEnd(..) => {}
        }
        self.recompute_height();
        self.fragments.push(fragment);
    }

    fn recompute_height(&mut self) {
        let text_height_px = self.ascent_px.saturating_add(self.descent_px).max(1);
        let base_height_px = self
            .explicit_line_height_px
            .unwrap_or(text_height_px)
            .max(1);
        self.height_px = base_height_px.max(self.max_element_height_px).max(1);
    }

    fn baseline_offset_px(&self) -> i32 {
        let text_height_px = self.ascent_px.saturating_add(self.descent_px).max(1);
        let extra = self.height_px.saturating_sub(text_height_px).max(0);
        self.ascent_px.saturating_add(extra / 2)
    }
}

/// css-content-3: replaces the counter() placeholder tokens in the drawn
/// text with the layout-time counter values.
pub(super) fn resolve_counter_tokens(
    text: &str,
    engine: &LayoutEngine<'_>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('\u{0}') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('\u{0}') {
            Some(end) => {
                let token = &after[..end];
                if let Some(name) = token.strip_prefix("c:") {
                    let value = engine.counter_values.get(name).copied().unwrap_or(0);
                    out.push_str(&value.to_string());
                }
                rest = &after[end + 1..];
            }
            None => {
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
