use crate::dom::{Element, Node};
use crate::geom::{Rect, Size};
use crate::style::{
    ComputedStyle, Display, FlexAlignItems, FlexDirection, FlexJustifyContent, FlexWrap, Position,
    Visibility,
};
use std::rc::Rc;

use super::{inline, table, LayoutEngine};

fn compute_style<'doc>(
    engine: &LayoutEngine<'_>,
    element: &'doc Element,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
) -> ComputedStyle {
    engine.styles.compute_style_in_viewport(
        element,
        parent_style,
        ancestors,
        engine.viewport.width_px,
        engine.viewport.height_px,
    )
}

pub(super) fn layout_flex_row<'doc>(
    engine: &mut LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
) -> Result<i32, String> {
    if style.display != Display::Flex {
        return Ok(0);
    }

    match style.flex_direction {
        FlexDirection::Row | FlexDirection::RowReverse => {
            layout_flex_row_container(engine, element, style, ancestors, content_box, paint)
        }
        FlexDirection::Column | FlexDirection::ColumnReverse => {
            layout_flex_column_container(engine, element, style, ancestors, content_box, paint)
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum FlexNode<'doc> {
    Text(&'doc Node),
    Element(&'doc Element),
}

struct FlexItem<'doc> {
    node: FlexNode<'doc>,
    style: ComputedStyle,
    margin: crate::geom::Edges,
}

fn layout_flex_row_container<'doc>(
    engine: &mut LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
) -> Result<i32, String> {
    if content_box.width <= 0 {
        layout_positioned_children(engine, element, style, ancestors, content_box, paint)?;
        return Ok(0);
    }

    let items = collect_items(engine, element, style, ancestors, content_box.width)?;
    if items.is_empty() {
        layout_positioned_children(engine, element, style, ancestors, content_box, paint)?;
        return Ok(0);
    }

    let height = match style.flex_wrap {
        FlexWrap::NoWrap => layout_flex_row_single_line(engine, style, ancestors, content_box, paint, &items),
        FlexWrap::Wrap => layout_flex_row_wrapped(engine, style, ancestors, content_box, paint, &items),
        FlexWrap::WrapReverse => layout_flex_row_wrapped(engine, style, ancestors, content_box, paint, &items),
    }?;

    layout_positioned_children(engine, element, style, ancestors, content_box, paint)?;
    Ok(height)
}

fn layout_flex_row_single_line<'doc>(
    engine: &mut LayoutEngine<'_>,
    container_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
    items: &[FlexItem<'doc>],
) -> Result<i32, String> {
    let mut sizes = Vec::with_capacity(items.len());
    for item in items {
        let main_size = measure_item_main_size_row(engine, container_style, ancestors, item, content_box.width)?;
        let border_width = main_size.clamp(0, content_box.width);
        let border_height =
            measure_item_border_height_opt(engine, container_style, ancestors, item, border_width, content_box.height, content_box.width, true)?;
        sizes.push(Size {
            width: border_width,
            height: border_height,
        });
    }

    distribute_flex_shrink_row(
        engine,
        container_style,
        ancestors,
        items,
        content_box.width,
        &mut sizes,
    );
    distribute_flex_grow_row(container_style, items, content_box.width, &mut sizes);

    let mut outer_heights: Vec<i32> = Vec::with_capacity(items.len());
    for (item, size) in items.iter().zip(&sizes) {
        outer_heights.push(
            item.margin
                .top
                .saturating_add(size.height)
                .saturating_add(item.margin.bottom),
        );
    }
    // align-content: stretch (the default) --?a single line fills the
    // container's definite cross size, so align-items:center centres within
    // the STRETCHED line (a min-height container must centre its items in
    // the full height, not the content-driven one). Auto-height containers
    // resolve content_box.height to the same value, so this is a no-op there.
    let line_height = outer_heights
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(0)
        .max(content_box.height.max(0));

    let positions = compute_main_positions(
        container_style.flex_justify_content,
        content_box.width,
        container_style.flex_gap_px,
        items,
        &sizes,
    );

    // css-flexbox-1 section 5.1: row-reverse mirrors the main axis — the
    // items pack right-to-left within the line.
    let reverse = container_style.flex_direction == FlexDirection::RowReverse;
    for ((item, size), x_offset) in items.iter().zip(&sizes).zip(positions) {
        let outer_width = item.margin.left + size.width + item.margin.right;
        let outer_x = if reverse {
            content_box
                .x
                .saturating_add(content_box.width.max(0))
                .saturating_sub(x_offset)
                .saturating_sub(outer_width)
        } else {
            content_box.x.saturating_add(x_offset)
        };
        let border_x = outer_x.saturating_add(item.margin.left);
        let effective_align = item
            .style
            .flex_align_self
            .unwrap_or(container_style.flex_align_items);
        let border_y = align_cross_start(
            effective_align,
            content_box.y,
            line_height,
            size.height,
            item.margin.top,
            item.margin.bottom,
        );

        layout_item_box(
            engine,
            container_style,
            ancestors,
            item,
            Rect {
                x: border_x,
                y: border_y,
                width: size.width,
                height: size.height,
            },
            content_box.width,
            paint,
            content_box.height,
        false,
        )?;
    }

    Ok(line_height.max(0))
}

fn layout_flex_row_wrapped<'doc>(
    engine: &mut LayoutEngine<'_>,
    container_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
    items: &[FlexItem<'doc>],
) -> Result<i32, String> {
    let gap = container_style.flex_gap_px.max(0);
    let mut line_start = 0usize;
    let mut line_used = 0i32;

    let mut measured_main: Vec<i32> = Vec::with_capacity(items.len());
    for item in items {
        measured_main.push(measure_item_main_size_row(engine, container_style, ancestors, item, content_box.width)?);
    }

    // Segment the items into lines (no layout yet).
    let mut lines: Vec<(usize, usize)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let outer = item
            .margin
            .left
            .saturating_add(measured_main[idx].max(0))
            .saturating_add(item.margin.right);
        let addition = if idx == line_start { outer } else { gap.saturating_add(outer) };
        if line_used > 0 && line_used.saturating_add(addition) > content_box.width {
            lines.push((line_start, idx));
            line_start = idx;
            line_used = outer;
        } else {
            line_used = line_used.saturating_add(addition);
        }
    }
    if line_start < items.len() {
        lines.push((line_start, items.len()));
    }

    // Dry-run each line's height (paint=false) for the cross distribution.
    let mut line_heights: Vec<i32> = Vec::with_capacity(lines.len());
    for (s, e) in &lines {
        let height = layout_flex_row_line(
            engine,
            container_style,
            ancestors,
            Rect {
                x: content_box.x,
                y: content_box.y,
                width: content_box.width,
                height: content_box.height,
            },
            false,
            &items[*s..*e],
            &measured_main[*s..*e],
        )?;
        line_heights.push(height.max(0));
    }

    // css-flexbox-1 (align-content): distribute the lines in the cross axis.
    let total = line_heights
        .iter()
        .sum::<i32>()
        .saturating_add(gap.saturating_mul(lines.len().saturating_sub(1) as i32));
    let free = content_box.height.saturating_sub(total).max(0);
    let (start_offset, between) = match container_style.flex_align_content {
        crate::style::FlexAlignContent::Start => (0, gap),
        crate::style::FlexAlignContent::Center => (free / 2, gap),
        crate::style::FlexAlignContent::End => (free, gap),
        crate::style::FlexAlignContent::SpaceBetween => {
            if lines.len() <= 1 {
                (0, gap)
            } else {
                (0, gap.saturating_add(free / (lines.len() - 1) as i32))
            }
        }
        crate::style::FlexAlignContent::SpaceAround => {
            if lines.is_empty() {
                (0, gap)
            } else {
                let share = free / (2 * lines.len() as i32);
                (share, gap.saturating_add(2 * share))
            }
        }
        crate::style::FlexAlignContent::SpaceEvenly => {
            if lines.is_empty() {
                (0, gap)
            } else {
                let share = free / (lines.len() as i32 + 1);
                (share, gap.saturating_add(share))
            }
        }
        crate::style::FlexAlignContent::Stretch => {
            // css-align-3: stretch — the lines grow to fill the free cross
            // space (the line_heights' pre-growth; the paint loop's
            // .max(height) keeps the measured minimum).
            if !lines.is_empty() && free > 0 {
                let grow = free / lines.len() as i32;
                for h in line_heights.iter_mut() {
                    *h += grow;
                }
            }
            (0, gap)
        }
    };

    // Paint the lines at their distributed positions. css-flexbox-1:
    // wrap-reverse stacks the lines bottom-up (the cross reversal — the
    // container's last line paints first at the cross start).
    let reversed = container_style.flex_wrap == crate::style::FlexWrap::WrapReverse;
    let mut cursor_y = content_box.y.saturating_add(start_offset);
    let mut placed_height = 0i32;
    let line_order: Vec<usize> = if reversed {
        (0..lines.len()).rev().collect()
    } else {
        (0..lines.len()).collect()
    };
    for &line_idx in &line_order {
        let (s, e) = &lines[line_idx];
        let height = layout_flex_row_line(
            engine,
            container_style,
            ancestors,
            Rect {
                x: content_box.x,
                y: cursor_y,
                width: content_box.width,
                height: content_box.height,
            },
            paint,
            &items[*s..*e],
            &measured_main[*s..*e],
        )?;
        placed_height = cursor_y.saturating_add(height).saturating_sub(content_box.y);
        cursor_y = cursor_y
            .saturating_add(line_heights[line_idx].max(height))
            .saturating_add(between);
    }

    Ok(placed_height.max(0))
}

fn layout_flex_row_line<'doc>(
    engine: &mut LayoutEngine<'_>,
    container_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    line_box: Rect,
    paint: bool,
    line_items: &[FlexItem<'doc>],
    measured_main_sizes: &[i32],
) -> Result<i32, String> {
    if line_items.is_empty() || line_box.width <= 0 {
        return Ok(0);
    }

    let mut sizes = Vec::with_capacity(line_items.len());
    for (item, &main_size) in line_items.iter().zip(measured_main_sizes) {
        let border_width = main_size.clamp(0, line_box.width);
        let border_height =
            measure_item_border_height_opt(engine, container_style, ancestors, item, border_width, line_box.height, line_box.width, true)?;
        sizes.push(Size {
            width: border_width,
            height: border_height,
        });
    }

    distribute_flex_shrink_row(
        engine,
        container_style,
        ancestors,
        line_items,
        line_box.width,
        &mut sizes,
    );

    distribute_flex_grow_row(container_style, line_items, line_box.width, &mut sizes);

    let mut line_height = 0i32;
    for (item, size) in line_items.iter().zip(&sizes) {
        let outer = item
            .margin
            .top
            .saturating_add(size.height)
            .saturating_add(item.margin.bottom);
        line_height = line_height.max(outer);
    }
    line_height = line_height.max(0);

    let positions = compute_main_positions(
        container_style.flex_justify_content,
        line_box.width,
        container_style.flex_gap_px,
        line_items,
        &sizes,
    );

    // css-flexbox-1 section 5.1: row-reverse mirrors the main axis in every
    // wrapped line as well.
    let reverse = container_style.flex_direction == FlexDirection::RowReverse;
    for ((item, size), x_offset) in line_items.iter().zip(&sizes).zip(positions) {
        let outer_width = item.margin.left + size.width + item.margin.right;
        let outer_x = if reverse {
            line_box
                .x
                .saturating_add(line_box.width.max(0))
                .saturating_sub(x_offset)
                .saturating_sub(outer_width)
        } else {
            line_box.x.saturating_add(x_offset)
        };
        let border_x = outer_x.saturating_add(item.margin.left);
        let effective_align = item
            .style
            .flex_align_self
            .unwrap_or(container_style.flex_align_items);
        let border_y = align_cross_start(
            effective_align,
            line_box.y,
            line_height,
            size.height,
            item.margin.top,
            item.margin.bottom,
        );
        layout_item_box(
            engine,
            container_style,
            ancestors,
            item,
            Rect {
                x: border_x,
                y: border_y,
                width: size.width,
                height: size.height,
            },
            line_box.width,
            paint,
            line_box.height,
        false,
        )?;
    }

    Ok(line_height.max(0))
}

fn layout_flex_column_container<'doc>(
    engine: &mut LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
) -> Result<i32, String> {
    let items = collect_items(engine, element, style, ancestors, content_box.width)?;
    if items.is_empty() {
        layout_positioned_children(engine, element, style, ancestors, content_box, paint)?;
        return Ok(0);
    }

    let gap = style.flex_gap_px.max(0);

    // Measure every item first: justify-content needs the total column height
    // before the first item can be placed (a centred overlay is the common case).
    let mut measured: Vec<(i32, i32)> = Vec::with_capacity(items.len());
    let mut total: i32 = 0;
    for (idx, item) in items.iter().enumerate() {
        let border_width = resolve_column_item_width(content_box.width, item);
        let border_height =
            measure_item_border_height_opt(engine, style, ancestors, item, border_width, content_box.height, content_box.width, true)?;
        total = total
            .saturating_add(item.margin.top)
            .saturating_add(border_height)
            .saturating_add(item.margin.bottom);
        if idx + 1 < items.len() {
            total = total.saturating_add(gap);
        }
        measured.push((border_width, border_height));
    }
    let free = content_box.height.saturating_sub(total).max(0);
    let mut extra_gap = 0i32;
    let mut cursor_y = match style.flex_justify_content {
        FlexJustifyContent::Center => content_box.y.saturating_add(free / 2),
        FlexJustifyContent::End => content_box.y.saturating_add(free),
        FlexJustifyContent::SpaceBetween => {
            if items.len() > 1 {
                extra_gap = free / (items.len() as i32 - 1);
            }
            content_box.y
        }
        // Half a share above the first item, one share between items; the
        // trailing half-share is left at the bottom by integer rounding.
        FlexJustifyContent::SpaceAround => {
            if items.is_empty() {
                content_box.y
            } else {
                let share = free / (2 * items.len() as i32);
                extra_gap = 2 * share;
                content_box.y.saturating_add(share)
            }
        }
        // One equal share above, between, and below.
        FlexJustifyContent::SpaceEvenly => {
            if items.is_empty() {
                content_box.y
            } else {
                let share = free / (items.len() as i32 + 1);
                extra_gap = share;
                content_box.y.saturating_add(share)
            }
        }
        FlexJustifyContent::Start => content_box.y,
    };

    // Pass 1: the margin-box top of every item (the column cursor walk).
    let mut margin_tops: Vec<i32> = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let (_, border_height) = measured[idx];
        margin_tops.push(cursor_y);
        cursor_y = cursor_y
            .saturating_add(item.margin.top)
            .saturating_add(border_height)
            .saturating_add(item.margin.bottom);
        if idx + 1 < items.len() {
            cursor_y = cursor_y.saturating_add(gap).saturating_add(extra_gap);
        }
    }

    // css-flexbox-1 section 5.1: column-reverse mirrors the main axis — the
    // items pack bottom-to-top within the container's height.
    let reverse = style.flex_direction == FlexDirection::ColumnReverse;

    // Pass 2: place.
    for (idx, item) in items.iter().enumerate() {
        let (border_width, border_height) = measured[idx];

        let effective_align = item
            .style
            .flex_align_self
            .unwrap_or(style.flex_align_items);
        let aligned_x = align_column_cross_start(
            effective_align,
            content_box.x,
            content_box.width,
            border_width,
            item.margin.left,
            item.margin.right,
            item.style.margin_auto.left,
            item.style.margin_auto.right,
        );

        let margin_top = margin_tops[idx];
        let y = if reverse {
            // Mirror the margin box: its top becomes box_bottom - outer_h.
            let outer = item
                .margin
                .top
                .saturating_add(border_height)
                .saturating_add(item.margin.bottom);
            content_box
                .y
                .saturating_add(content_box.height.max(0))
                .saturating_sub(margin_top.saturating_sub(content_box.y))
                .saturating_sub(outer)
                .saturating_add(item.margin.top)
        } else {
            margin_top.saturating_add(item.margin.top)
        };

        layout_item_box(
            engine,
            style,
            ancestors,
            item,
            Rect {
                x: aligned_x,
                y,
                width: border_width,
                height: border_height,
            },
            content_box.width,
            paint,
            content_box.height,
        false,
        )?;
    }

    layout_positioned_children(engine, element, style, ancestors, content_box, paint)?;
    Ok(cursor_y.saturating_sub(content_box.y).max(0))
}

fn align_cross_start(
    align: FlexAlignItems,
    line_y: i32,
    line_height: i32,
    item_height: i32,
    margin_top: i32,
    margin_bottom: i32,
) -> i32 {
    let item_height = item_height.max(0);
    let line_height = line_height.max(0);
    match align {
        FlexAlignItems::Start => line_y.saturating_add(margin_top),
        // Rows have no cross-size stretch in this engine: a stretched item
        // keeps its natural height at the line start.
        FlexAlignItems::Stretch => line_y.saturating_add(margin_top),
        FlexAlignItems::Center => {
            let remaining = line_height
                .saturating_sub(margin_top.saturating_add(item_height).saturating_add(margin_bottom))
                .max(0);
            line_y
                .saturating_add(margin_top)
                .saturating_add(remaining / 2)
        }
        FlexAlignItems::End => {
            let remaining = line_height
                .saturating_sub(margin_top.saturating_add(item_height).saturating_add(margin_bottom))
                .max(0);
            line_y
                .saturating_add(margin_top)
                .saturating_add(remaining)
        }
    }
}

fn align_column_cross_start(
    align: FlexAlignItems,
    container_x: i32,
    container_width: i32,
    item_width: i32,
    margin_left: i32,
    margin_right: i32,
    margin_auto_left: bool,
    margin_auto_right: bool,
) -> i32 {
    let margin_left = if margin_auto_left { 0 } else { margin_left };
    let margin_right = if margin_auto_right { 0 } else { margin_right };
    let available = container_width
        .saturating_sub(margin_left.saturating_add(margin_right))
        .max(0);
    let item_width = item_width.max(0);
    let remaining = available.saturating_sub(item_width).max(0);

    if margin_auto_left && margin_auto_right {
        return container_x
            .saturating_add(margin_left)
            .saturating_add(remaining / 2);
    }
    if margin_auto_left {
        return container_x.saturating_add(margin_left).saturating_add(remaining);
    }
    if margin_auto_right {
        return container_x.saturating_add(margin_left);
    }

    match align {
        FlexAlignItems::Start => container_x.saturating_add(margin_left),
        // Grid `justify-items: stretch` (the default): the child takes the
        // full line width, which for a definite-width child is the same as
        // Start (the width was already resolved against the container).
        FlexAlignItems::Stretch => container_x.saturating_add(margin_left),
        FlexAlignItems::Center => container_x
            .saturating_add(margin_left)
            .saturating_add(remaining / 2),
        FlexAlignItems::End => container_x.saturating_add(margin_left).saturating_add(remaining),
    }
}

fn collect_items<'doc>(
    engine: &LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_width: i32,
) -> Result<Vec<FlexItem<'doc>>, String> {
    let mut items = Vec::new();
    for child in &element.children {
        match child {
            Node::Text(text) => {
                if text.trim().is_empty() {
                    continue;
                }
                items.push(FlexItem {
                    node: FlexNode::Text(child),
                    style: style.clone(),
                    margin: crate::geom::Edges::ZERO,
                });
            }
            Node::Element(el) => {
                let child_style = compute_style(engine, el, style, ancestors);
                if child_style.display == Display::None {
                    continue;
                }
                if matches!(child_style.position, Position::Absolute | Position::Fixed) {
                    continue;
                }
                // `display: contents` (css-display-3 section 2.5): the child
                // generates no box; its element children become flex items in
                // its place.
                if child_style.display == Display::Contents {
                    for grandchild in &el.children {
                        let Node::Element(grand) = grandchild else { continue };
                        let grand_style = compute_style(engine, grand, style, ancestors);
                        if grand_style.display == Display::None
                            || matches!(
                                grand_style.position,
                                Position::Absolute | Position::Fixed
                            )
                        {
                            continue;
                        }
                        let margin = grand_style.resolved_margin(content_width);
                        items.push(FlexItem {
                            node: FlexNode::Element(grand),
                            style: grand_style,
                            margin,
                        });
                    }
                    continue;
                }
                let margin = child_style.resolved_margin(content_width);
                items.push(FlexItem {
                    node: FlexNode::Element(el),
                    style: child_style,
                    margin,
                });
            }
        }
    }
    // css-display-3 section 3: the items reorder by their order value
    // (a stable sort keeps the document order for equal values).
    items.sort_by_key(|item| item.style.order);
    Ok(items)
}

fn layout_positioned_children<'doc>(
    engine: &mut LayoutEngine<'_>,
    element: &'doc Element,
    container_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    _containing: Rect,
    paint: bool,
) -> Result<(), String> {
    let containing = engine.current_positioned_containing_block();
    for child in &element.children {
        let Node::Element(el) = child else { continue };
        let style = compute_style(engine, el, container_style, ancestors);
        if style.display == Display::None {
            continue;
        }
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            engine.layout_positioned_box(el, &style, ancestors, containing, paint)?;
        }
    }
    Ok(())
}

fn measure_item_main_size_row<'doc>(
    engine: &LayoutEngine<'_>,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    item: &FlexItem<'doc>,
    max_width: i32,
) -> Result<i32, String> {
    let border_width = if let Some(basis) = item.style.flex_basis_px {
        if basis == i32::MIN {
            // css-flexbox-1: `flex-basis: content` — size from the content.
            match item.node {
                FlexNode::Text(node) => inline::measure_inline_nodes(
                    engine,
                    &[node],
                    parent_style,
                    ancestors,
                    max_width,
                )
                .map(|size| size.width)
                .unwrap_or(0),
                FlexNode::Element(el) => {
                    // The content sizing ignores a definite width.
                    let mut basis_style = item.style.clone();
                    basis_style.width_px = None;
                    measure_element_min_content_width(
                        engine,
                        el,
                        &basis_style,
                        ancestors,
                        max_width,
                    )
                    .unwrap_or(0)
                }
            }
        } else {
            basis
        }
    } else if let Some(width) = item.style.width_px {
        item.style.resolve_with_font(width, max_width)
    } else {
        match item.node {
            FlexNode::Text(node) => inline::measure_inline_nodes(
                engine,
                &[node],
                parent_style,
                ancestors,
                max_width,
            )?
            .width,
            FlexNode::Element(el) => measure_element_max_content_width(engine, el, &item.style, ancestors, max_width)?,
        }
    };

    let mut border_width = border_width.max(0);
    if let Some(min) = item.style.min_width_px {
        border_width =
            border_width.max(item.style.resolve_with_font(min, max_width).max(0));
    }
    if let Some(max) = item.style.max_width_px {
        border_width = border_width.min(item.style.resolve_with_font(max, max_width).max(0));
    }
    Ok(border_width.min(max_width.max(0)))
}

/// The min-content width (css-sizing-3 section 5.1): the narrowest the box
/// can be without overflowing — for text, the widest unbreakable word.
pub(super) fn measure_element_min_content_width<'doc>(
    engine: &LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<i32, String> {
    let max_width = max_width.max(0);
    if let Some(width) = style.width_px {
        // An explicit width fixes the contribution.
        return Ok(style.resolve_with_font(width, max_width).max(0).min(max_width));
    }

    if super::inline::is_replaced_element(element) {
        let size = super::inline::measure_replaced_element_outer_size(element, style, max_width)?;
        let border_width = size
            .width
            .saturating_sub(
                style.resolved_margin(max_width).left.saturating_add(style.resolved_margin(max_width).right),
            )
            .max(0);
        return Ok(border_width.min(max_width.max(0)));
    }

    let is_block = super::is_flow_block(style, element);
    let mut width_px = 0i32;

    ancestors.push(element);
    if is_block {
        for child in &element.children {
            width_px = width_px.max(measure_node_min_content_width(
                engine,
                child,
                style,
                ancestors,
                max_width,
            )?);
        }
    } else {
        // Inline: the min-content width sums the pieces.
        for child in &element.children {
            width_px = width_px.saturating_add(measure_node_min_content_width(
                engine,
                child,
                style,
                ancestors,
                max_width,
            )?);
        }
    }
    ancestors.pop();

    let padding = style.resolve_edges_with_font(&style.padding, max_width);
    width_px = width_px
        .saturating_add(style.border_width.left)
        .saturating_add(style.border_width.right)
        .saturating_add(padding.left)
        .saturating_add(padding.right);

    Ok(width_px.max(0).min(max_width))
}

fn measure_node_min_content_width<'doc>(
    engine: &LayoutEngine<'_>,
    node: &'doc Node,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<i32, String> {
    match node {
        Node::Text(text) => {
            // The widest whitespace-separated word.
            let text_style = engine.text_style_for(parent_style);
            let mut widest = 0i32;
            for word in text.split_whitespace() {
                widest = widest.max(engine.measurer.text_width_px(word, text_style)?);
            }
            Ok(widest)
        }
        Node::Element(el) => {
            let style = compute_style(engine, el, parent_style, ancestors);
            if style.display == Display::None {
                return Ok(0);
            }
            measure_element_min_content_width(engine, el, &style, ancestors, max_width)
        }
    }
}

pub(super) fn measure_element_max_content_width<'doc>(
    engine: &LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<i32, String> {
    let max_width = max_width.max(0);
    if let Some(width) = style.width_px {
        // css-sizing-3: the max-content CONTRIBUTION of a box with a
        // specified width is its OUTER (border box) size — the content
        // width plus the box's own padding and border (the acid2's
        // #eyes-c: 10em content + 2em borders = 144, not 120).
        let content = style.resolve_with_font(width, max_width).max(0);
        let padding = style.resolve_edges_with_font(&style.padding, content);
        let border = style.effective_border_width();
        let outer = content
            .saturating_add(padding.left)
            .saturating_add(padding.right)
            .saturating_add(border.left)
            .saturating_add(border.right);
        return Ok(outer.max(0).min(max_width.max(0)));
    }

    if style.display == Display::Flex {
        return measure_flex_container_max_content_width(engine, element, style, ancestors, max_width);
    }

    if super::inline::is_replaced_element(element) {
        let size = super::inline::measure_replaced_element_outer_size(element, style, max_width)?;
        let border_width = size
            .width
            .saturating_sub(
                style.resolved_margin(max_width).left.saturating_add(style.resolved_margin(max_width).right),
            )
            .max(0);
        return Ok(border_width.min(max_width.max(0)));
    }

    let is_block = super::is_flow_block(style, element);
    let mut width_px = 0i32;

    ancestors.push(element);
    if is_block {
        // A block container's max-content width is the widest of its block
        // children, but a run of inline children lays out on one line: its
        // width is the SUM of the run (css-sizing-3 section 3.1). Taking the
        // max over inline children made a flex item's nav inner-width equal to
        // its widest single link, wrapping the links one per line.
        width_px = measure_block_children_max_content_width(
            engine,
            &element.children,
            style,
            ancestors,
            max_width,
        )?;
    } else {
        width_px = measure_inline_children_width(engine, &element.children, style, ancestors, max_width)?;
    }
    ancestors.pop();

    let padding = style.resolve_edges_with_font(&style.padding, max_width);
    width_px = width_px
        .saturating_add(style.border_width.left)
        .saturating_add(style.border_width.right)
        .saturating_add(padding.left)
        .saturating_add(padding.right);

    Ok(width_px.max(0).min(max_width))
}

/// The max-content width of a block container's children: block-level
/// children contribute their own max-content width; each run of inline
/// children contributes the width of one unbroken line (sum of the run).
fn measure_block_children_max_content_width<'doc>(
    engine: &LayoutEngine<'_>,
    children: &'doc [Node],
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<i32, String> {
    let mut width_px = 0i32;
    let mut run: Vec<&'doc Node> = Vec::new();
    for child in children {
        match child {
            Node::Text(_) => run.push(child),
            Node::Element(el) => {
                let style = compute_style(engine, el, parent_style, ancestors);
                if style.display == Display::None {
                    continue;
                }
                // A floated child blockifies (css-display-3 section 2.3 /
                // css2.1 section 9.7): its max-content is its border box,
                // measured as a block — the inline-run path would drop the
                // float's own side borders (the acid2's abs-pos mouth box
                // measured 96 instead of 120 exactly this way).
                if super::is_flow_block(&style, el)
                    || style.float != crate::style::Float::None
                {
                    if !run.is_empty() {
                        let run_width = inline::measure_inline_nodes(
                            engine,
                            &run,
                            parent_style,
                            ancestors,
                            i32::MAX / 2,
                        )?
                        .width;
                        width_px = width_px.max(run_width);
                        run.clear();
                    }
                    let value = if let Some(explicit) = style.width_px {
                        // css-sizing-3: the contribution is the outer
                        // (border box) size — the child's own padding and
                        // border join the specified width.
                        let content = style.resolve_with_font(explicit, max_width).max(0);
                        let padding =
                            style.resolve_edges_with_font(&style.padding, content);
                        let border = style.effective_border_width();
                        content
                            .saturating_add(padding.left)
                            .saturating_add(padding.right)
                            .saturating_add(border.left)
                            .saturating_add(border.right)
                            .max(0)
                            .min(max_width.max(0))
                    } else {
                        measure_element_max_content_width(engine, el, &style, ancestors, max_width)?
                    };
                    width_px = width_px.max(value);
                } else {
                    run.push(child);
                }
            }
        }
    }
    if !run.is_empty() {
        let run_width =
            inline::measure_inline_nodes(engine, &run, parent_style, ancestors, i32::MAX / 2)?
                .width;
        width_px = width_px.max(run_width);
    }
    Ok(width_px)
}

fn measure_flex_container_max_content_width<'doc>(
    engine: &LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<i32, String> {
    let max_width = max_width.max(0);
    let gap = style.flex_gap_px.max(0);

    let mut primary = match style.flex_direction {
        FlexDirection::Row | FlexDirection::RowReverse => 0i32,
        FlexDirection::Column | FlexDirection::ColumnReverse => 0i32,
    };
    let mut has_any_item = false;

    ancestors.push(element);
    for child in &element.children {
        let (child_width, margin_left, margin_right) = match child {
            Node::Text(text) => {
                if text.trim().is_empty() {
                    continue;
                }
                let width = inline::measure_inline_nodes(
                    engine,
                    &[child],
                    style,
                    ancestors,
                    max_width,
                )?
                .width;
                (width, 0i32, 0i32)
            }
            Node::Element(el) => {
                let child_style = compute_style(engine, el, style, ancestors);
                if child_style.display == Display::None {
                    continue;
                }

                let mut width = if let Some(basis) = child_style.flex_basis_px {
                    basis.max(0)
                } else if let Some(width) = child_style.width_px {
                    child_style.resolve_with_font(width, max_width).max(0)
                } else {
                    measure_element_max_content_width(engine, el, &child_style, ancestors, max_width)?
                };

                if let Some(min) = child_style.min_width_px {
                    width =
                        width.max(child_style.resolve_with_font(min, max_width).max(0));
                }
                if let Some(max) = child_style.max_width_px {
                    width = width.min(child_style.resolve_with_font(max, max_width).max(0));
                }

                let margins = child_style.resolved_margin(max_width);
                (
                    width.min(max_width),
                    margins.left,
                    margins.right,
                )
            }
        };

        let outer_width = margin_left
            .saturating_add(child_width.max(0))
            .saturating_add(margin_right);

        match style.flex_direction {
            FlexDirection::Row | FlexDirection::RowReverse => {
                if has_any_item {
                    primary = primary.saturating_add(gap);
                }
                primary = primary.saturating_add(outer_width);
            }
            FlexDirection::Column | FlexDirection::ColumnReverse => {
                primary = primary.max(outer_width);
            }
        }
        has_any_item = true;
    }
    ancestors.pop();

    let padding = style.resolve_edges_with_font(&style.padding, max_width);
    let total = primary
        .saturating_add(style.border_width.left)
        .saturating_add(style.border_width.right)
        .saturating_add(padding.left)
        .saturating_add(padding.right);

    Ok(total.max(0).min(max_width))
}

fn measure_inline_children_width<'doc>(
    engine: &LayoutEngine<'_>,
    children: &'doc [Node],
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> Result<i32, String> {
    let mut total = 0i32;
    let mut pending_space = false;

    for child in children {
        match child {
            Node::Text(text) => {
                let (segment_width, space_after) =
                    measure_text_run_width_with_pending_space(engine, text, engine.text_style_for(parent_style), pending_space)?;
                total = total.saturating_add(segment_width);
                pending_space = space_after;
            }
            Node::Element(el) => {
                let style = compute_style(engine, el, parent_style, ancestors);
                if style.display == Display::None {
                    continue;
                }
                let width = if super::inline::is_replaced_element(el) {
                    let size = super::inline::measure_replaced_element_outer_size(el, &style, max_width)?;
                    size.width
                        .saturating_sub(
                style.resolved_margin(max_width).left.saturating_add(style.resolved_margin(max_width).right),
            )
                        .max(0)
                } else if super::is_flow_block(&style, el) {
                    measure_element_max_content_width(engine, el, &style, ancestors, max_width)?
                } else {
                    measure_element_max_content_width(engine, el, &style, ancestors, max_width)?
                };

                if pending_space && width > 0 {
                    total = total.saturating_add(engine.measurer.text_width_px(" ", engine.text_style_for(parent_style))?);
                }
                pending_space = false;

                let margins = style.resolved_margin(max_width);
                total = total
                    .saturating_add(width)
                    .saturating_add(margins.left)
                    .saturating_add(margins.right);
            }
        }
    }

    Ok(total.max(0).min(max_width))
}

fn measure_text_run_width_with_pending_space(
    engine: &LayoutEngine<'_>,
    text: &str,
    style: crate::render::TextStyle,
    pending_space: bool,
) -> Result<(i32, bool), String> {
    let mut width = 0i32;
    let mut any_word = false;
    let mut first_word = true;
    for word in text.split_whitespace() {
        if word.is_empty() {
            continue;
        }
        if pending_space && first_word {
            width = width.saturating_add(engine.measurer.text_width_px(" ", style)?);
        } else if any_word {
            width = width.saturating_add(engine.measurer.text_width_px(" ", style)?);
        }
        first_word = false;
        any_word = true;
        width = width.saturating_add(engine.measurer.text_width_px(word, style)?);
    }

    let ends_with_space = text.chars().last().is_some_and(|ch| ch.is_whitespace());
    Ok((width.max(0), ends_with_space))
}

/// css-flexbox-1 section 4.5: when the line overflows, shrink the items
/// proportionally to flex-shrink × base size, floored at the automatic
/// minimum (min-width: auto = the min-content size).
/// css-grid-1: a row-major auto-flow grid with px/auto/fr tracks. The
/// items flow into the cells in document order; each row's height is its
/// tallest item; fr columns/rows split the leftover space.
/// Replaces repeat(auto-fit|auto-fill, minmax(min, fr)) with the concrete
/// column list for this container width: the repeat count is the largest N
/// with N*min + (N-1)*gap <= available. auto-fit additionally collapses the
/// trailing tracks no item uses; auto-fill keeps them empty.
fn expand_grid_auto_repeats(
    columns: &[crate::style::GridTrack],
    width: i32,
    gap: i32,
    item_count: usize,
) -> Vec<crate::style::GridTrack> {
    let auto_count = columns
        .iter()
        .filter(|t| matches!(t, crate::style::GridTrack::AutoRepeat { .. }))
        .count();
    if auto_count == 0 {
        return columns.to_vec();
    }
    let mut out: Vec<crate::style::GridTrack> = Vec::new();
    for (idx, track) in columns.iter().enumerate() {
        match track {
            crate::style::GridTrack::AutoRepeat {
                fit,
                min_px,
                max_px,
                fr,
            } => {
                // Width left for this repeat after the fixed-sized siblings.
                let mut fixed_other = 0i32;
                for (other_idx, other) in columns.iter().enumerate() {
                    if other_idx == idx {
                        continue;
                    }
                    if let crate::style::GridTrack::Px(px) = other {
                        fixed_other = fixed_other.saturating_add(px.round().max(0.0) as i32);
                    }
                }
                let other_count = (columns.len() - 1).max(0) as i32;
                let available = width
                    .saturating_sub(fixed_other)
                    .saturating_sub(gap.saturating_mul(other_count))
                    .max(0);
                let min_px = (*min_px).max(1.0);
                let gap_f = gap.max(0) as f32;
                let mut count = (((available.max(0) as f32) + gap_f) / (min_px + gap_f))
                    .floor()
                    .max(1.0) as usize;
                if *fit {
                    count = count.min(item_count.max(1));
                }
                for _ in 0..count {
                    if let Some(max_px) = max_px {
                        out.push(crate::style::GridTrack::Px(*max_px));
                    } else if *fr > 0.0 {
                        out.push(crate::style::GridTrack::Fr(*fr));
                    } else {
                        out.push(crate::style::GridTrack::Px(min_px));
                    }
                }
            }
            other => out.push(*other),
            &crate::style::GridTrack::Subgrid => { /* subgrid renders as auto (spec fallback) */ }
    }
    }
    if out.is_empty() {
        out.push(crate::style::GridTrack::Auto);
    }
    out
}

pub(super) fn layout_grid<'doc>(
    engine: &mut LayoutEngine<'_>,
    element: &'doc Element,
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
) -> Result<i32, String> {
    let items = collect_items(engine, element, style, ancestors, content_box.width)?;
    layout_positioned_children(engine, element, style, ancestors, content_box, paint)?;
    if items.is_empty() {
        return Ok(0);
    }

    let gap = style.flex_gap_px.max(0);
    let Some(columns) = style.grid_template_columns.clone() else {
        // Without template columns, degrade to the single-column flow.
        return layout_flex_column_container(engine, element, style, ancestors, content_box, paint);
    };
    // css-grid-1 section 7.2.3.2: auto-repeat tracks get their count from the
    // container's available inline size (and auto-fit collapses tracks left
    // empty by the placed items).
    let columns = expand_grid_auto_repeats(&columns, content_box.width, gap, items.len());
    let mut column_count = columns.len().max(1);
    let mut row_count = items.len().div_ceil(column_count);
    let template_rows = style.grid_template_rows.clone();

    // css-grid-1 section 8: the cells — the explicit placements reserve
    // their cells first; the auto items then take the free cells in
    // document order.
    let mut cells: Vec<(usize, usize)> = vec![(usize::MAX, usize::MAX); items.len()];
    let grow_to = |row: usize, column: usize, column_count: &mut usize, row_count: &mut usize| {
        if column + 1 > *column_count {
            *column_count = column + 1;
        }
        if row + 1 > *row_count {
            *row_count = row + 1;
        }
    };
    let free = |cells: &[(usize, usize)], row: usize, column: usize| -> bool {
        !cells.iter().any(|&(r, c)| r == row && c == column)
    };
    // Pass A: both dimensions explicit.
    for (idx, item) in items.iter().enumerate() {
        if let (Some(column), Some(row)) = (
            item.style
                .grid_column_start
                .map(|line| (line.max(1) - 1) as usize),
            item.style
                .grid_row_start
                .map(|line| (line.max(1) - 1) as usize),
        ) {
            cells[idx] = (row, column);
            grow_to(row, column, &mut column_count, &mut row_count);
        }
    }
    // The column spans: the item's span reserves span cells (css-grid-1
    // section 8.3: grid-column: span N).
    let column_spans: Vec<i32> = items
        .iter()
        .map(|item| item.style.grid_column_span.unwrap_or(1).max(1))
        .collect();
    // Pass B: the column explicit, the row auto — the first free row in that
    // column.
        for (idx, item) in items.iter().enumerate() {
        if cells[idx] != (usize::MAX, usize::MAX) {
            continue;
        }
        if let Some(column) = item
            .style
            .grid_column_start
            .map(|line| (line.max(1) - 1) as usize)
        {
            let mut row = 0usize;
            while !free(&cells, row, column) {
                row += 1;
                if row >= row_count {
                    row_count = row + 1;
                }
            }
            cells[idx] = (row, column);
            let span = column_spans[idx];
            for c in column..column + span as usize {
                grow_to(row, c, &mut column_count, &mut row_count);
                // Reserve the span's extra cells.
                for rr in 0..row_count {
                    if cells.iter().any(|&(r, cc)| r == rr && cc == c) {
                        continue;
                    }
                }
            }
        }
    }
    // Pass C: the row explicit, the column auto — the first free column in
    // that row.
        for (idx, item) in items.iter().enumerate() {
        if cells[idx] != (usize::MAX, usize::MAX) {
            continue;
        }
        if let Some(row) = item
            .style
            .grid_row_start
            .map(|line| (line.max(1) - 1) as usize)
        {
            let mut column = 0usize;
            while !free(&cells, row, column) {
                column += 1;
                if column >= column_count {
                    column_count = column + 1;
                }
            }
            cells[idx] = (row, column);
            grow_to(row, column, &mut column_count, &mut row_count);
        }
    }
    // Pass D: fully auto — the free cells in document order.
    {
            // grid-auto-flow (css-grid-1 7.7): column-major fill and
            // dense packing (the cursor resets for each item).
            let flow_column = style.grid_auto_flow_column;
            let flow_dense = style.grid_auto_flow_dense;
            let mut cursor = (0usize, 0usize);
        for (idx, _) in items.iter().enumerate() {
            if cells[idx] != (usize::MAX, usize::MAX) {
                continue;
            }
            if flow_dense && cells[idx] == (usize::MAX, usize::MAX) {
                cursor = (0, 0);
            }
            while !free(&cells, cursor.0, cursor.1) {
                cursor.1 += 1;
                if cursor.1 >= column_count {
                    cursor.1 = 0;
                    cursor.0 += 1;
                    if cursor.0 >= row_count {
                        row_count = cursor.0 + 1;
                    }
                }
            }
            cells[idx] = cursor;
            grow_to(cursor.0, cursor.1, &mut column_count, &mut row_count);
            if flow_column {
                cursor.0 += 1;
                if cursor.0 >= row_count {
                    cursor.0 = 0;
                    cursor.1 += 1;
                    if cursor.1 >= column_count {
                        column_count = cursor.1 + 1;
                    }
                }
            } else {
                cursor.1 += 1;
                if cursor.1 >= column_count {
                    cursor.1 = 0;
                    cursor.0 += 1;
                    if cursor.0 >= row_count {
                        row_count = cursor.0 + 1;
                    }
                }
            }
        }
    }
    // The column widths: px fixed; auto = the max min-content of the items
    // in that column; fr splits the leftover.
    let mut column_widths: Vec<i32> = vec![0; column_count];
    let mut fixed_total = 0i32;
    let mut fr_total = 0f32;
    let mut auto_columns: Vec<usize> = Vec::new();
    for (idx, track) in columns.iter().enumerate() {
        match track {
            crate::style::GridTrack::Px(px) => {
                column_widths[idx] = (*px).round().max(0.0) as i32;
                fixed_total = fixed_total.saturating_add(column_widths[idx]);
            }
            crate::style::GridTrack::Auto => auto_columns.push(idx),
            crate::style::GridTrack::Fr(f) => {
                fr_total += f.max(0.0);
            }
            crate::style::GridTrack::AutoRepeat { .. } => {
                // Expanded by expand_grid_auto_repeats before sizing.
            }
            &crate::style::GridTrack::Subgrid => { /* subgrid fallback */ }
    }
    }
    let gap_total = gap.saturating_mul(column_count.saturating_sub(1) as i32);
    // The auto columns: the max min-content over the items in each (the
    // explicit placements decide the column).
    for (item_idx, item) in items.iter().enumerate() {
        let column = cells[item_idx].1;
        if !auto_columns.contains(&column) {
            continue;
        }
        let min_w = match item.node {
            FlexNode::Text(node) => measure_node_min_content_width(
                engine,
                node,
                &item.style,
                ancestors,
                content_box.width,
            )
            .unwrap_or(0),
            FlexNode::Element(el) => measure_element_min_content_width(
                engine,
                el,
                &item.style,
                ancestors,
                content_box.width,
            )
            .unwrap_or(0),
        };
        column_widths[column] = column_widths[column].max(min_w);
    }
    for &column in &auto_columns {
        fixed_total = fixed_total.saturating_add(column_widths[column]);
    }
    fixed_total = fixed_total.saturating_add(gap_total);
    let leftover = content_box.width.saturating_sub(fixed_total).max(0);
    if fr_total > 0.0 {
        let mut distributed = 0f32;
        for (idx, track) in columns.iter().enumerate() {
            if let crate::style::GridTrack::Fr(f) = track {
                let width = if fr_total > 0.0 {
                    leftover as f32 * f / fr_total
                } else {
                    0.0
                };
                distributed += width;
                column_widths[idx] = width.round() as i32;
            }
        }
        // Fix the rounding drift on the last fr column.
        let drift = leftover - distributed.round() as i32;
        if drift != 0 {
            for (idx, track) in columns.iter().enumerate().rev() {
                if let crate::style::GridTrack::Fr(_) = track {
                    column_widths[idx] = (column_widths[idx] + drift).max(0);
                    break;
                }
            }
        }
    }

    // The row heights: the tallest item's measured height per row (the
    // shared cells).
    let mut row_heights: Vec<i32> = vec![0; row_count];
    // css-grid-1 section 7: the implicit rows (beyond the template) get
    // the grid-auto-rows' height as the minimum.
    if let Some(auto_px) = style.grid_auto_row_px {
        let template_len = template_rows.as_ref().map(|r| r.len()).unwrap_or(0);
        for row in template_len..row_count {
            row_heights[row] = row_heights[row].max(auto_px);
        }
    }
    for (item_idx, item) in items.iter().enumerate() {
        let (row, column) = cells[item_idx];
        let border_width = column_widths[column];
        let height = match item.node {
            FlexNode::Text(node) => inline::measure_inline_nodes(
                engine,
                &[node],
                &item.style,
                ancestors,
                border_width,
            )
            .map(|s| s.height.max(0))?,
            FlexNode::Element(_el) => {
                measure_item_border_height_opt(
                    engine,
                    style,
                    ancestors,
                    item,
                    border_width,
                    content_box.height,
                    border_width,
                    true,
                )?
            }
        };
        row_heights[row] = row_heights[row].max(height);
    }
    // css-grid-1 section 7.2.3.1: the template's Px rows are the FIXED
    // track heights (the content's measured height does not shrink them,
    // but a taller item grows the track).
    if let Some(rows) = &template_rows {
        for (row, track) in rows.iter().enumerate().take(row_count) {
            if let crate::style::GridTrack::Px(px) = track {
                row_heights[row] = row_heights[row].max(*px as i32);
            }
        }
    }
    // The fr rows split the leftover height when the container has a
    // definite height.
    if let Some(rows) = &template_rows {
        let fr_row_total: f32 = rows
            .iter()
            .map(|track| match track {
                crate::style::GridTrack::Fr(f) => f.max(0.0),
                _ => 0.0,
            })
            .sum();
        let rows_height: i32 = row_heights.iter().sum::<i32>()
            + gap.saturating_mul(row_count.saturating_sub(1) as i32);
        let free = content_box.height.saturating_sub(rows_height).max(0);
        if fr_row_total > 0.0 && free > 0 {
            for (row, track) in rows.iter().enumerate().take(row_count) {
                if let crate::style::GridTrack::Fr(f) = track {
                    let extra = free as f32 * f / fr_row_total;
                    row_heights[row] = row_heights[row].saturating_add(extra.round() as i32);
                }
            }
        }
    }

    let mut y = content_box.y;
    for row in 0..row_count {
        let mut x = content_box.x;
        for column in 0..column_count {
            let Some(item_idx) =
                cells.iter().position(|&(r, c)| r == row && c == column)
            else {
                x = x.saturating_add(column_widths[column]).saturating_add(gap);
                continue;
            };
            let item = &items[item_idx];
            // css-align-3: the justify-self positions the item's border box
            // within its cell along the inline axis (the cell width is
            // column_widths[column]).
            let cell_width = column_widths[column];
            let item_span = column_spans[item_idx].max(1) as usize;
            // The span's total cell width: the columns + the gaps between.
            let span_cell_width: i32 = (column..column + item_span)
                .enumerate()
                .map(|(k, c)| {
                    column_widths
                        .get(c)
                        .copied()
                        .unwrap_or(cell_width)
                        + if k + 1 < item_span { gap } else { 0 }
                })
                .sum();
            let cell_width = span_cell_width;
            let item_width = grid_item_width(engine, item, ancestors, cell_width);
            let justify_shift = match item.style.flex_justify_self {
                Some(crate::style::FlexJustifyContent::Center) => {
                    cell_width.saturating_sub(item_width) / 2
                }
                Some(crate::style::FlexJustifyContent::End) => {
                    cell_width.saturating_sub(item_width)
                }
                // The stretch/normal default: the item's box fills the cell
                // (the existing behavior).
                _ => 0,
            };
            // The non-stretch justify-self: the item's box is its own width
            // positioned within the cell.
            let box_width = if item.style.flex_justify_self.is_some() {
                item_width
            } else {
                cell_width
            };
            layout_item_box(
                engine,
                style,
                ancestors,
                item,
                Rect {
                    x: x + item.margin.left + justify_shift,
                    y: y + item.margin.top,
                    width: box_width,
                    height: row_heights[row],
                },
                content_box.width,
                paint,
                content_box.height,
                true,
            )?;
            x = x
                .saturating_add(column_widths[column])
                .saturating_add(gap);
        }
        y = y.saturating_add(row_heights[row])
            .saturating_add(style.flex_row_gap_px.unwrap_or(gap));
    }

    let total_height = row_heights.iter().sum::<i32>()
        + gap.saturating_mul(row_count.saturating_sub(1) as i32);
    Ok(total_height.max(0))
}


/// The item's own border-box width for the grid's justify-self (the
/// definite width, else the min-content estimate).
fn grid_item_width<'doc>(
    engine: &LayoutEngine<'_>,
    item: &FlexItem<'doc>,
    ancestors: &mut Vec<&'doc Element>,
    max_width: i32,
) -> i32 {
    if let Some(width) = item.style.width_px {
        return item.style.resolve_with_font(width, max_width).max(0);
    }
    match item.node {
        FlexNode::Text(node) => measure_node_min_content_width(
            engine,
            node,
            &item.style,
            ancestors,
            max_width,
        )
        .unwrap_or(0),
        FlexNode::Element(el) => measure_element_min_content_width(
            engine,
            el,
            &item.style,
            ancestors,
            max_width,
        )
        .unwrap_or(0),
    }
}

fn distribute_flex_shrink_row<'doc>(
    engine: &mut LayoutEngine<'_>,
    container_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    items: &[FlexItem<'doc>],
    max_width: i32,
    sizes: &mut [Size],
) {
    let max_width = max_width.max(0);
    if max_width <= 0 || items.is_empty() {
        return;
    }

    let gap = container_style.flex_gap_px.max(0);
    let mut total_outer = gap.saturating_mul(items.len().saturating_sub(1) as i32);
    for (item, size) in items.iter().zip(sizes.iter()) {
        total_outer = total_outer
            .saturating_add(item.margin.left)
            .saturating_add(size.width)
            .saturating_add(item.margin.right);
    }
    let deficit = total_outer.saturating_sub(max_width);
    if deficit <= 0 {
        return;
    }

    // The scaled shrink factor: flex-shrink × base size.
    let mut total_factor = 0f64;
    for (item, size) in items.iter().zip(sizes.iter()) {
        total_factor += item.style.flex_shrink.max(0) as f64 * size.width.max(0) as f64;
    }
    if total_factor <= 0.0 {
        return;
    }

    let mut shrunk = 0f64;
    for (idx, (item, size)) in items.iter().zip(sizes.iter_mut()).enumerate() {
        let factor = item.style.flex_shrink.max(0) as f64 * size.width.max(0) as f64;
        let cut = if idx + 1 == items.len() {
            deficit as f64 - shrunk
        } else {
            deficit as f64 * factor / total_factor
        };
        shrunk += cut;
        let new_width = (size.width.max(0) as f64 - cut).round() as i32;
        // The automatic minimum (section 4.5): min-width: auto floors at
        // min(specified size suggestion, content size suggestion) — the
        // content suggestion is the min-content size.
        let min_content = match item.node {
            FlexNode::Text(node) => measure_node_min_content_width(
                engine,
                node,
                &item.style,
                ancestors,
                max_width,
            )
            .unwrap_or(0),
            FlexNode::Element(el) => {
                if item.style.width_px.is_some() {
                    let mut content_style = item.style.clone();
                    content_style.width_px = None;
                    let content = measure_element_min_content_width(
                        engine,
                        el,
                        &content_style,
                        ancestors,
                        max_width,
                    )
                    .unwrap_or(0);
                    let specified = item
                        .style
                        .width_px
                        .map(|w| item.style.resolve_with_font(w, max_width))
                        .unwrap_or(0)
                        .max(0);
                    specified.min(content)
                } else {
                    measure_element_min_content_width(
                        engine,
                        el,
                        &item.style,
                        ancestors,
                        max_width,
                    )
                    .unwrap_or(0)
                }
            }
        };
        size.width = new_width.max(min_content).max(0);
    }
}

fn distribute_flex_grow_row<'doc>(
    container_style: &ComputedStyle,
    items: &[FlexItem<'doc>],
    max_width: i32,
    sizes: &mut [Size],
) {
    let max_width = max_width.max(0);
    if max_width <= 0 || items.is_empty() {
        return;
    }

    let gap = container_style.flex_gap_px.max(0);
    let total_gap = gap.saturating_mul((items.len().saturating_sub(1)) as i32);

    let mut total_outer = total_gap;
    for (item, size) in items.iter().zip(sizes.iter()) {
        total_outer = total_outer
            .saturating_add(item.margin.left)
            .saturating_add(size.width)
            .saturating_add(item.margin.right);
    }

    let remaining = max_width.saturating_sub(total_outer).max(0);
    if remaining == 0 {
        return;
    }

    let mut total_grow = 0i32;
    for item in items {
        total_grow = total_grow.saturating_add(item.style.flex_grow.max(0));
    }
    if total_grow <= 0 {
        return;
    }

    let mut distributed = 0i32;
    for (idx, (item, size)) in items.iter().zip(sizes.iter_mut()).enumerate() {
        let grow = item.style.flex_grow.max(0);
        if grow == 0 {
            continue;
        }
        let extra = if idx + 1 == items.len() {
            remaining.saturating_sub(distributed)
        } else {
            (remaining as i64 * grow as i64 / total_grow as i64) as i32
        };
        distributed = distributed.saturating_add(extra);
        size.width = size.width.saturating_add(extra).min(max_width);
    }
}

fn compute_main_positions<'doc>(
    justify: FlexJustifyContent,
    max_width: i32,
    gap_px: i32,
    items: &[FlexItem<'doc>],
    sizes: &[Size],
) -> Vec<i32> {
    let gap = gap_px.max(0);
    if items.is_empty() || sizes.is_empty() {
        return Vec::new();
    }

    let mut total_outer = 0i32;
    for (item, size) in items.iter().zip(sizes.iter()) {
        total_outer = total_outer
            .saturating_add(item.margin.left)
            .saturating_add(size.width)
            .saturating_add(item.margin.right);
    }
    total_outer = total_outer.saturating_add(gap.saturating_mul((items.len().saturating_sub(1)) as i32));

    let remaining = max_width.saturating_sub(total_outer).max(0);

    let (start_offset, spacing) = match justify {
        FlexJustifyContent::Start => (0, gap),
        FlexJustifyContent::Center => (remaining / 2, gap),
        FlexJustifyContent::End => (remaining, gap),
        FlexJustifyContent::SpaceBetween => {
            if items.len() <= 1 {
                (0, gap)
            } else {
                (0, gap.saturating_add(remaining / (items.len().saturating_sub(1)) as i32))
            }
        }
        // Half a share on each side of every item: the space between two
        // neighbours is one full share, and the first item starts half a share in.
        FlexJustifyContent::SpaceAround => {
            if items.is_empty() {
                (0, gap)
            } else {
                let share = remaining / (2 * items.len() as i32);
                (share, gap.saturating_add(2 * share))
            }
        }
        // One share everywhere: n + 1 equal slots.
        FlexJustifyContent::SpaceEvenly => {
            if items.is_empty() {
                (0, gap)
            } else {
                let share = remaining / (items.len() as i32 + 1);
                (share, gap.saturating_add(share))
            }
        }
    };

    let mut positions = Vec::with_capacity(items.len());
    let mut cursor = start_offset.max(0);
    for (idx, (item, size)) in items.iter().zip(sizes.iter()).enumerate() {
        positions.push(cursor);
        cursor = cursor
            .saturating_add(item.margin.left)
            .saturating_add(size.width)
            .saturating_add(item.margin.right);
        if idx + 1 < items.len() {
            cursor = cursor.saturating_add(spacing);
        }
    }

    positions
}

/// `measure_item_border_height` with the content-height mode selectable: the
/// dry run starts the box at a zero height so a nested flex container wraps
/// its content instead of stretching to the container's cross size.
fn measure_item_border_height_opt<'doc>(
    engine: &mut LayoutEngine<'_>,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    item: &FlexItem<'doc>,
    border_width: i32,
    containing_height: i32,
    padding_reference_width_px: i32,
    content_height_only: bool,
) -> Result<i32, String> {
    let border_width = border_width.max(0);
    match item.node {
        FlexNode::Text(node) => inline::measure_inline_nodes(
            engine,
            &[node],
            parent_style,
            ancestors,
            border_width,
        )
        .map(|s| s.height.max(0)),
        FlexNode::Element(_el) => {
            // A flex line stretches to whatever cross size it is handed, so a
            // nested flex CONTAINER measured with the container's height
            // reports the container's height instead of its own content's. The
            // bottom-anchor caller (content_height_only) starts the box at 0
            // so the line wraps its content; everyone else keeps the real
            // basis, which their percent heights and inline measurement need.
            let box_height = if content_height_only {
                0
            } else {
                containing_height
            };
            let border_height = layout_item_box(
                engine,
                parent_style,
                ancestors,
                item,
                Rect {
                    x: 0,
                    y: 0,
                    width: border_width,
                    height: box_height,
                },
                padding_reference_width_px,
                false,
                containing_height,
            false,
            )?;
            Ok(border_height.max(0))
        }
    }
}

fn resolve_column_item_width(container_width: i32, item: &FlexItem<'_>) -> i32 {
    if let Some(width) = item.style.width_px {
        return item
            .style
            .resolve_with_font(width, container_width)
            .max(0)
            .min(container_width.max(0));
    }
    container_width.max(0)
}

fn layout_item_box<'doc>(
    engine: &mut LayoutEngine<'_>,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    item: &FlexItem<'doc>,
    border_box: Rect,
    padding_reference_width_px: i32,
    paint: bool,
    percent_height_basis_px: i32,
    in_grid_stretch: bool,
) -> Result<i32, String> {
    if border_box.width <= 0 {
        return Ok(0);
    }

    let mut background_index = None;
    let mut clip_path_index: Option<usize> = None;
    let mut paint = paint && item.style.visibility == Visibility::Visible;
    if paint && item.style.opacity == 0 {
        paint = false;
    }
    let opacity = item.style.opacity;
    let needs_opacity_group = paint && opacity < 255;
    if needs_opacity_group {
        engine.list.commands.push(crate::render::DisplayCommand::PushOpacity(opacity));
    }

    // A CSS animation on a flex item behaves exactly as on a block box: the
    // current frame's translate is baked into the layout position (children
    // follow), the paint matrix carries only the non-translate functions.
    // Without this the whole item's animation was silently dropped --?a
    // flex-item scene never moved.
    let animated = item.style.animation.is_some();
    let mut border_box = border_box;
    if animated {
        engine.saw_animation = true;
        let element = match item.node {
            FlexNode::Element(el) => Some(el),
            FlexNode::Text(_) => None,
        };
        let (dx, dy) = {
            let transform = engine.effective_transform(element, &item.style);
            LayoutEngine::resolve_translate_offset(
                &transform,
                border_box.width,
                percent_height_basis_px,
            )
        };
        border_box.x = border_box.x.saturating_add(dx);
        border_box.y = border_box.y.saturating_add(dy);
    }
    let paint_matrix = if paint && animated {
        let (ox_rel, oy_rel) = item.style.transform_origin;
        let ox = border_box.x as f32 + ox_rel.resolve_px(border_box.width) as f32;
        let oy = border_box.y as f32 + oy_rel.resolve_px(percent_height_basis_px) as f32;
        let element = match item.node {
            FlexNode::Element(el) => Some(el),
            FlexNode::Text(_) => None,
        };
        let transform = engine.effective_transform(element, &item.style);
        let matrix_source: Vec<_> = transform
            .iter()
            .filter(|f| !matches!(f, crate::style::TransformFn::Translate { .. }))
            .cloned()
            .collect();
        LayoutEngine::compose_paint_matrix_pub(
            &matrix_source,
            border_box.width,
            percent_height_basis_px,
            ox,
            oy,
        )
    } else {
        None
    };
    if let Some(m) = paint_matrix {
        engine.list
            .commands
            .push(crate::render::DisplayCommand::PushTransform(m));
    }

    if paint {
        // clip-path clips the element's own background too, so the polygon
        // opens before the background (mirror of the overflow clip below).
        clip_path_index = engine.push_clip_path(border_box, &item.style);
        background_index = engine.push_background(border_box, &item.style, 0);
    }

    let border = item.style.border_width;
    let padding = item
        .style
        .padding
        .resolve_px(padding_reference_width_px);
    let content_box = border_box.inset(super::add_edges(border, padding));

    // overflow:hidden on a flex item clips its subtree to the content box --?
    // the scene-wrap (a flex item of the body) needs this for its rounded
    // corners and to keep clouds/stripes inside the scene.
    let clip_index = if paint && item.style.overflow_hidden {
        engine.list.commands.push(crate::render::DisplayCommand::PushClipRect(
            crate::render::DrawRect {
                x_px: content_box.x,
                y_px: content_box.y,
                width_px: content_box.width,
                height_px: content_box.height,
                color: crate::geom::Color::BLACK,
            },
        ));
        Some(engine.list.commands.len() - 1)
    } else {
        None
    };

        // A percent-height flex item resolves its own height here (the dry-run
    // measure and the paint pass share this path); without it the item and
    // its subtree collapse to 0. The percentage resolves against the
    // containing-block height passed by the caller --?never against an
    // already-resolved height, which would square the percentage.
    let mut border_box = border_box;
    if let Some(pct) = item.style.height_percent {
        let resolved = ((percent_height_basis_px.max(0) as f32) * (pct / 100.0)).round() as i32;
        border_box.height = resolved.max(0);
    }
let content_height = match item.node {
        FlexNode::Text(node) => inline::layout_inline_nodes(
            engine,
            &[node],
            parent_style,
            ancestors,
            content_box,
            content_box.y,
            paint,
        )?,
        FlexNode::Element(el) => {
            if super::inline::is_replaced_element(el) {
                let mut forced_style = item.style.clone();
                forced_style.margin = crate::style::CssEdges::ZERO;
                forced_style.margin_auto = crate::style::AutoEdges::NONE;
                forced_style.width_px = Some(crate::style::CssLength::Px(border_box.width));
                let size = super::inline::measure_replaced_element_outer_size(
                    el,
                    &forced_style,
                    border_box.width,
                )?;
                let border_height = size.height.max(0);
                let inset = border
                    .top
                    .saturating_add(padding.top)
                    .saturating_add(padding.bottom)
                    .saturating_add(border.bottom);
                border_height.saturating_sub(inset).max(0)
            } else {
                let mut pushed_positioning = false;
                if item.style.position != Position::Static {
                    engine.push_positioned_containing_block(border_box, border);
                    pushed_positioning = true;
                }
            ancestors.push(el);
            let height = match item.style.display {
                Display::Table => table::layout_table(engine, el, &item.style, ancestors, content_box, paint)?.height,
                Display::Flex => layout_flex_row(engine, el, &item.style, ancestors, content_box, paint)?,
                Display::None => 0,
                _ => {
                    if el.name == "a" {
                        let nodes: Vec<&Node> = el.children.iter().collect();
                        inline::layout_inline_nodes_with_link(
                            engine,
                            &nodes,
                            &item.style,
                            ancestors,
                            content_box,
                            content_box.y,
                            paint,
                            anchor_href(el),
                        )?
                    } else {
                        engine.layout_flow_children(&el.children, &item.style, ancestors, content_box, paint, None, false, true).map(|(h, _)| h)?
                    }
                }
            };
            ancestors.pop();
                if pushed_positioning {
                    let _ = engine.positioned_containing_blocks.pop();
                }
            height
            }
        }
    };

    let mut border_height = border
        .top
        .saturating_add(padding.top)
        .saturating_add(content_height)
        .saturating_add(padding.bottom)
        .saturating_add(border.bottom)
        .max(0);
    if let Some(height) = item.style.height_px {
        border_height = border_height.max(height.max(0));
    } else if in_grid_stretch {
        // css-align-3 §3: the grid item's stretch (the align-items
        // default) — the item's border box fills the row height when the
        // item has no explicit height (the content box grows; the
        // children's percentage heights resolve against it).
        border_height = border_height.max(border_box.height);
    }
    // A percent-height flex item resolves against the containing block
    // height passed in via percent_height_basis_px (the .hills: height 28%
    // of the scene). Same basis as the border_box resolution above so the
    // measure and the floor agree.
    if let Some(pct) = item.style.height_percent {
        border_height = border_height.max(
            ((percent_height_basis_px.max(0) as f32) * (pct / 100.0)).round() as i32,
        );
    }
    // CSS aspect-ratio: definite main size + auto cross size -> cross = main / ratio.
    if item.style.height_px.is_none() {
        if let Some(ratio) = item.style.aspect_ratio {
            if border_box.width > 0 && ratio > 0.0 {
                let derived = ((border_box.width as f32) / ratio).round() as i32;
                border_height = border_height.max(derived.max(0));
            }
        }
    }
    if let Some(min_height) = item.style.min_height_px {
        border_height = border_height.max(item.style.resolve_with_font(min_height, percent_height_basis_px).max(0));
    }

    if let Some(index) = background_index {
        engine.set_background_height(
            index,
            border_height,
            &item.style,
            None,
            clip_path_index,
        );
    }
    engine.patch_clip_path_height(clip_path_index, border_height);

    if paint {
        engine.paint_border(
            Rect {
                x: border_box.x,
                y: border_box.y,
                width: border_box.width,
                height: border_height,
            },
            &item.style,
        );

        if let FlexNode::Element(el) = item.node {
            if super::inline::is_replaced_element(el) {
                engine.paint_replaced_content(el, &item.style, ancestors, content_box)?;
            }
        }
    }

    if clip_index.is_some() {
        engine.list.commands.push(crate::render::DisplayCommand::PopClip);
    }
    engine.pop_clip_path(clip_path_index);

    if paint_matrix.is_some() {
        engine.list
            .commands
            .push(crate::render::DisplayCommand::PopTransform);
    }

    if needs_opacity_group {
        engine.list.commands.push(crate::render::DisplayCommand::PopOpacity(opacity));
    }

    // cssom-view-1: flex/grid items need their element rects too — the
    // block/positioned/inline paths record theirs, but the item paths
    // (flex and grid both go through layout_item_box) never did, so
    // getBoundingClientRect() returned an empty rect for every flex/grid
    // child. The final border height is known here (after the content
    // height, min-height and aspect-ratio resolutions).
    if let FlexNode::Element(el) = item.node {
        engine.record_element_rect(
            el,
            &item.style,
            Rect {
                x: border_box.x,
                y: border_box.y,
                width: border_box.width,
                height: border_height,
            },
            paint,
        );
    }
    Ok(border_height)
}

/// Measures an element's used border height the way a flex column item is
/// measured: a dry-run (paint-free) layout at (0, 0) with the given width.
/// Used by absolute positioning to place a `bottom`-anchored box whose height
/// is content-driven.
///
/// `content_height_only` measures the element's own CONTENT height: a flex
/// line stretches to whatever cross size it is handed, so a nested flex
/// container measured with the containing height reports the container's
/// height instead of its own content's. A `bottom`-anchored flex panel then
/// resolves to `container.bottom - bottom - container height`, i.e. above the
/// container's top edge. Only the bottom-anchor caller needs this; flex line
/// and column sizing keep the real basis so percent heights resolve.
pub(crate) fn measure_element_border_height<'doc>(
    engine: &mut LayoutEngine<'_>,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    element: &'doc Element,
    border_width: i32,
    containing_height: i32,
    padding_reference_width_px: i32,
) -> Result<i32, String> {
    measure_element_border_height_opt(
        engine,
        parent_style,
        ancestors,
        element,
        border_width,
        containing_height,
        padding_reference_width_px,
        false,
    )
}

/// `measure_element_border_height` with the content-height mode selectable.
pub(crate) fn measure_element_border_height_opt<'doc>(
    engine: &mut LayoutEngine<'_>,
    parent_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    element: &'doc Element,
    border_width: i32,
    containing_height: i32,
    padding_reference_width_px: i32,
    content_height_only: bool,
) -> Result<i32, String> {
    let item = FlexItem {
        node: FlexNode::Element(element),
        style: parent_style.clone(),
        margin: parent_style.resolved_margin(border_width),
    };
    measure_item_border_height_opt(
        engine,
        parent_style,
        ancestors,
        &item,
        border_width,
        containing_height,
        padding_reference_width_px,
        content_height_only,
    )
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