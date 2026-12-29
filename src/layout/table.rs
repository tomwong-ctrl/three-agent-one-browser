use crate::dom::{Element, Node};
use crate::geom::{Edges, Rect, Size};
use crate::render::{DisplayCommand, TextStyle};
use crate::style::{ComputedStyle, Display, Visibility};

use super::LayoutEngine;

/// The measured column grid of a table: the shared first phase of
/// `layout_table` and of the auto-width box sizing.
struct TableColumns<'doc> {
    grid: Grid<'doc>,
    col_widths: Vec<i32>,
    fixed: Vec<bool>,
    cellpadding: i32,
    cellspacing: i32,
    total_min: i32,
}

fn measure_table_columns<'doc>(
    engine: &LayoutEngine<'_>,
    table: &'doc Element,
    table_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    measure_available: i32,
) -> Result<TableColumns<'doc>, String> {
    let cellpadding = table
        .attributes
        .get("cellpadding")
        .and_then(parse_i32)
        .unwrap_or(0)
        .max(0);
    let cellspacing = table
        .attributes
        .get("cellspacing")
        .and_then(parse_i32)
        .unwrap_or(0)
        .max(0);

    let mut rows: Vec<&'doc Element> = Vec::new();
    for child in &table.children {
        if let Node::Element(el) = child {
            if el.name == "tr" {
                rows.push(el);
            }
        }
    }

    // css2.1 section 17.2.1: a display:table's children that are not rows
    // (e.g. the li's of `ul { display: table }`) generate an anonymous row;
    // each child acts as a cell (the cell/list-item/table children are
    // wrapped by anonymous cells per the spec - approximated here by using
    // the child as the cell directly so its own background paints).
    let grid = if rows.is_empty() {
        let mut cells: Vec<GridCell> = Vec::new();
        let mut col_index = 0usize;
        for child in &table.children {
            if let Node::Element(el) = child {
                cells.push(GridCell {
                    element: el,
                    col_index,
                    colspan: 1,
                });
                col_index = col_index.saturating_add(1);
            }
        }
        Grid {
            columns: col_index.max(1),
            rows: vec![GridRow {
                element: table,
                cells,
            }],
        }
    } else {
        build_grid(rows)
    };
    let mut col_widths = vec![0i32; grid.columns];
    let mut fixed = vec![false; grid.columns];

    for row in &grid.rows {
        for cell in &row.cells {
            if cell.colspan != 1 {
                continue;
            }
            let cell_style = engine.styles.compute_style_in_viewport(
                cell.element,
                table_style,
                ancestors,
                engine.viewport.width_px,
                engine.viewport.height_px,
            );
            let min_width = measure_cell_min_width(
                engine,
                cell.element,
                &cell_style,
                ancestors,
                cellpadding,
                measure_available,
            )?;

            if let Some(width) = cell_style
                .width_px
                .map(|width| cell_style.resolve_with_font(width, measure_available))
            {
                col_widths[cell.col_index] = col_widths[cell.col_index].max(width);
                fixed[cell.col_index] = true;
            } else {
                col_widths[cell.col_index] = col_widths[cell.col_index].max(min_width);
                if cell_style.text_align == crate::style::TextAlign::Right {
                    fixed[cell.col_index] = true;
                }
            }
        }
    }

    let total_min = sum_table_width(&col_widths, cellspacing);
    Ok(TableColumns {
        grid,
        col_widths,
        fixed,
        cellpadding,
        cellspacing,
        total_min,
    })
}

/// css2.1 section 17.5.2: an auto-width table's shrink-to-fit border-box
/// width — the summed column widths plus the table's own border and
/// padding. Measured before layout so the table's own background box ends
/// at the last column (the acid2's final-line ul: the red background must
/// not fill the line).
pub(super) fn measure_auto_table_border_width<'doc>(
    engine: &LayoutEngine<'_>,
    table: &'doc Element,
    table_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    available_width: i32,
) -> Result<i32, String> {
    let measured = {
        // The measurement can run before the layout's own ancestors push
        // (resolve_used_width for an auto table): the table must be in the
        // ancestor chain so `ul li`-style selectors match the cells.
        ancestors.push(table);
        let measured =
            measure_table_columns(engine, table, table_style, ancestors, available_width)?;
        ancestors.pop();
        measured
    };
    let insets = add_edges(
        table_style.effective_border_width(),
        table_style.padding.resolve_px(available_width),
    );
    Ok(measured
        .total_min
        .saturating_add(insets.left)
        .saturating_add(insets.right)
        .max(0))
}

pub(super) fn layout_table<'doc>(
    engine: &mut LayoutEngine<'_>,
    table: &'doc Element,
    table_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    content_box: Rect,
    paint: bool,
) -> Result<Size, String> {
    let measured =
        measure_table_columns(engine, table, table_style, ancestors, content_box.width)?;
    let grid = measured.grid;
    let cellpadding = measured.cellpadding;
    let cellspacing = measured.cellspacing;
    let mut col_widths = measured.col_widths;
    let fixed = measured.fixed;
    let total_min = measured.total_min;
    // css-tables: a table with width:auto shrink-to-fits to its column
    // min widths - the extra space is NOT distributed into the columns
    // (the ACID2's ul li cells with width:1em must stay 1em, showing
    // the ul's red background between them). Distribution happens only
    // when the table itself has a specified width.
    let table_width_specified = table_style.width_px.is_some();
    let extra = if table_width_specified {
        content_box.width.saturating_sub(total_min).max(0)
    } else {
        0
    };
    if extra > 0 {
        if let Some(idx) = best_extra_column(&col_widths, &fixed) {
            // css2.1 section 17.5.2.2: a single auto column absorbs the
            // extra width.
            col_widths[idx] = col_widths[idx].saturating_add(extra);
        } else if !col_widths.is_empty() {
            // css2.1 section 17.5.2.2: with NO auto columns, the fixed
            // columns share the extra proportionally to their widths (the
            // acid2's final-line table: the fixed 1em cells must stretch to
            // cover the red background).
            let total_fixed: i64 = col_widths.iter().map(|w| *w as i64).sum();
            let mut distributed = 0i32;
            for idx in 0..col_widths.len() {
                let share = if total_fixed > 0 {
                    (extra as i64 * col_widths[idx] as i64 / total_fixed) as i32
                } else {
                    extra / col_widths.len() as i32
                };
                col_widths[idx] = col_widths[idx].saturating_add(share);
                distributed = distributed.saturating_add(share);
            }
            let last = col_widths.len() - 1;
            col_widths[last] = col_widths[last].saturating_add(extra - distributed);
        }
    }

    let mut y = content_box.y;
    for row in &grid.rows {
        let row_style = engine.styles.compute_style_in_viewport(
            row.element,
            table_style,
            ancestors,
            engine.viewport.width_px,
            engine.viewport.height_px,
        );
        if row_style.display == Display::None {
            continue;
        }
        let row_paint = paint && row_style.visibility == Visibility::Visible;

        let mut row_height = row_style.height_px.unwrap_or(0).max(0);
        let mut cell_rects: Vec<(&'doc Element, ComputedStyle, Rect, bool)> = Vec::new();

        ancestors.push(row.element);
        let mut x = content_box.x;
        for cell in &row.cells {
            let cell_style = engine.styles.compute_style_in_viewport(
                cell.element,
                &row_style,
                ancestors,
                engine.viewport.width_px,
                engine.viewport.height_px,
            );
            if cell_style.display == Display::None {
                continue;
            }
            let mut cell_paint = row_paint && cell_style.visibility == Visibility::Visible;
            if cell_paint && cell_style.opacity == 0 {
                cell_paint = false;
            }
            let opacity = cell_style.opacity;
            let needs_opacity_group = cell_paint && opacity < 255;
            if needs_opacity_group {
                engine.list.commands.push(DisplayCommand::PushOpacity(opacity));
            }

            let span_width = cell_span_width(&col_widths, cell.col_index, cell.colspan, cellspacing);
            // The cell's getBoundingClientRect box; its height is known
            // after the row height is final (cells stretch to the row).
            cell_rects.push((
                cell.element,
                cell_style.clone(),
                Rect { x, y, width: span_width, height: 0 },
                cell_paint,
            ));

            let cell_padding = Edges {
                top: cellpadding,
                right: cellpadding,
                bottom: cellpadding,
                left: cellpadding,
            };
            let padding = add_edges(cell_padding, cell_style.padding.resolve_px(span_width));

            let border_box = Rect {
                x,
                y,
                width: span_width,
                height: 0,
            };
            let content = border_box.inset(padding);

            let background_index = if cell_paint {
                engine.push_background(border_box, &cell_style, 0)
            } else {
                None
            };

            ancestors.push(cell.element);
            let content_height = engine.layout_flow_children(
                &cell.element.children,
                &cell_style,
                ancestors,
                content,
                cell_paint,
                None,
                false,
                true,
            )
            .map(|(h, _)| h)?;
            ancestors.pop();
            let mut cell_height =
                padding.top.saturating_add(content_height).saturating_add(padding.bottom);
            if let Some(min_height) = cell_style.height_px {
                cell_height = cell_height.max(min_height);
            }

            if let Some(index) = background_index {
                engine.set_background_height(index, cell_height, &cell_style, None, None);
            }

            if needs_opacity_group {
                engine.list.commands.push(DisplayCommand::PopOpacity(opacity));
            }

            row_height = row_height.max(cell_height);
            // css2.1 section 17.5.3: a cell's height stretches to the row
            // height (the third-part's 0.5em cell in the acid2's last line
            // must cover the ul's red background).
            if let Some(index) = background_index {
                if row_height > cell_height {
                    engine.set_background_height(index, row_height, &cell_style, None, None);
                }
            }
            x = x.saturating_add(span_width).saturating_add(cellspacing);
        }
        ancestors.pop();

        // cssom-view-1: table rows and cells are elements too — record their
        // border boxes for getBoundingClientRect/hit testing.
        for (cell_element, cell_style, mut rect, cell_paint) in cell_rects {
            rect.height = row_height;
            engine.record_element_rect(cell_element, &cell_style, rect, cell_paint);
        }
        engine.record_element_rect(
            row.element,
            &row_style,
            Rect {
                x: content_box.x,
                y,
                width: sum_table_width(&col_widths, cellspacing),
                height: row_height,
            },
            row_paint,
        );

        y = y.saturating_add(row_height).saturating_add(cellspacing);
    }

    Ok(Size {
        width: content_box.width,
        height: y.saturating_sub(content_box.y).max(0),
    })
}

struct GridRow<'doc> {
    element: &'doc Element,
    cells: Vec<GridCell<'doc>>,
}

struct GridCell<'doc> {
    element: &'doc Element,
    col_index: usize,
    colspan: usize,
}

struct Grid<'doc> {
    columns: usize,
    rows: Vec<GridRow<'doc>>,
}

fn build_grid<'doc>(rows: Vec<&'doc Element>) -> Grid<'doc> {
    let mut grid_rows = Vec::new();
    let mut columns = 0usize;

    for row in rows {
        let mut col_index = 0usize;
        let mut cells = Vec::new();
        for child in &row.children {
            let Node::Element(el) = child else {
                continue;
            };
            if el.name != "td" {
                continue;
            }
            let colspan = el
                .attributes
                .get("colspan")
                .and_then(parse_usize)
                .unwrap_or(1)
                .max(1);
            cells.push(GridCell {
                element: el,
                col_index,
                colspan,
            });
            col_index = col_index.saturating_add(colspan);
        }
        columns = columns.max(col_index);
        grid_rows.push(GridRow { element: row, cells });
    }

    Grid {
        columns: columns.max(1),
        rows: grid_rows,
    }
}

fn sum_table_width(col_widths: &[i32], cellspacing: i32) -> i32 {
    let mut total = 0i32;
    for (idx, width) in col_widths.iter().enumerate() {
        total = total.saturating_add(*width);
        if idx + 1 < col_widths.len() {
            total = total.saturating_add(cellspacing);
        }
    }
    total
}

fn cell_span_width(col_widths: &[i32], start: usize, span: usize, cellspacing: i32) -> i32 {
    let mut width = 0i32;
    for idx in 0..span {
        let col = start + idx;
        if col >= col_widths.len() {
            break;
        }
        width = width.saturating_add(col_widths[col]);
        if idx + 1 < span {
            width = width.saturating_add(cellspacing);
        }
    }
    width
}

fn best_extra_column(col_widths: &[i32], fixed: &[bool]) -> Option<usize> {
    let mut best: Option<(usize, i32)> = None;
    for (idx, width) in col_widths.iter().enumerate() {
        if fixed.get(idx).copied().unwrap_or(true) {
            continue;
        }
        best = Some(match best {
            Some((best_idx, best_width)) => {
                if *width > best_width {
                    (idx, *width)
                } else {
                    (best_idx, best_width)
                }
            }
            None => (idx, *width),
        });
    }
    best.map(|(idx, _)| idx)
}

fn add_edges(a: Edges, b: Edges) -> Edges {
    Edges {
        top: a.top.saturating_add(b.top),
        right: a.right.saturating_add(b.right),
        bottom: a.bottom.saturating_add(b.bottom),
        left: a.left.saturating_add(b.left),
    }
}

fn parse_i32(value: &str) -> Option<i32> {
    value.trim().parse().ok()
}

fn parse_usize(value: &str) -> Option<usize> {
    value.trim().parse().ok()
}

fn measure_cell_min_width<'doc>(
    engine: &LayoutEngine<'_>,
    cell: &'doc Element,
    cell_style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    cellpadding: i32,
    available_width: i32,
) -> Result<i32, String> {
    let mut max_width = 0i32;
    let text_style = engine.text_style_for(cell_style);

    ancestors.push(cell);
    measure_inline_words(
        engine,
        &cell.children,
        cell_style,
        ancestors,
        &mut max_width,
        text_style,
        available_width,
    )?;
    ancestors.pop();

    let padding = cell_style.padding.resolve_px(0);
    let padding = padding.left.saturating_add(padding.right);
    Ok(max_width
        .saturating_add(cellpadding.saturating_mul(2))
        .saturating_add(padding))
}

fn measure_inline_words<'doc>(
    engine: &LayoutEngine<'_>,
    nodes: &'doc [Node],
    style: &ComputedStyle,
    ancestors: &mut Vec<&'doc Element>,
    out: &mut i32,
    text_style: TextStyle,
    available_width: i32,
) -> Result<(), String> {
    for node in nodes {
        match node {
            Node::Text(text) => {
                for word in text.split_whitespace() {
                    if word.is_empty() {
                        continue;
                    }
                    let width = engine.measurer.text_width_px(word, text_style)?;
                    *out = (*out).max(width);
                }
            }
            Node::Element(el) => {
                let child_style = engine.styles.compute_style_in_viewport(
                    el,
                    style,
                    ancestors,
                    engine.viewport.width_px,
                    engine.viewport.height_px,
                );
                if child_style.display == Display::None {
                    continue;
                }

                // A replaced element's margin-box size IS its min-content
                // contribution (css2.1 section 17.5.2: the column must fit
                // the cell's min-content width — an img whose box collapses
                // to 0x0 never paints). The natural size comes from the
                // decoded image data (inline::measure_replaced_element_outer_size).
                if super::inline::is_replaced_element(el) {
                    let size = super::inline::measure_replaced_element_outer_size(
                        el,
                        &child_style,
                        available_width,
                    )?;
                    *out = (*out).max(size.width);
                    continue;
                }

                if let Some(width) = child_style.width_px {
                    let padding = child_style.padding.resolve_px(0);
                    let total = width
                        .resolve_px(0)
                        .saturating_add(child_style.resolved_margin(0).left)
                        .saturating_add(child_style.resolved_margin(0).right)
                        .saturating_add(padding.left)
                        .saturating_add(padding.right);
                    *out = (*out).max(total);
                }

                ancestors.push(el);
                let child_text_style = engine.text_style_for(&child_style);
                measure_inline_words(
                    engine,
                    &el.children,
                    &child_style,
                    ancestors,
                    out,
                    child_text_style,
                    available_width,
                )?;
                ancestors.pop();
            }
        }
    }
    Ok(())
}

// Keep table layout logic local; no extra helpers needed yet.
