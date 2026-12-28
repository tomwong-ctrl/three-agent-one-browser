use crate::geom::Color;
use crate::render::{DrawLinearGradientRect, Painter};

/// Intersects a draw rectangle with every active clip-path polygon, in
/// order, and returns the horizontal spans that survive. Returns None when
/// no polygon clip is active (the caller keeps its normal path).
///
/// A polygon is not an intersection of rectangles, so the spans come from
/// the scanline decomposition; runs of rows with identical intervals merge
/// into one rectangle, which keeps a shallow slope cheap to paint.
pub(super) fn polygon_clip_spans(
    clips: &[Vec<(f32, f32)>],
    x_px: i32,
    y_px: i32,
    width_px: i32,
    height_px: i32,
) -> Option<Vec<(i32, i32, i32, i32)>> {
    if clips.is_empty() {
        return None;
    }
    let mut spans = vec![(x_px, y_px, width_px, height_px)];
    for clip in clips {
        let mut next = Vec::new();
        for (sx, sy, sw, sh) in spans {
            next.extend(crate::render::polygon_spans_in_rect(clip, sx, sy, sw, sh));
        }
        spans = next;
        if spans.is_empty() {
            return Some(Vec::new());
        }
    }
    Some(spans)
}

/// True when the rectangle lies inside every active polygon clip. Used for
/// the primitives that cannot be re-issued per span (text, images, rounded
/// and radial fills): they paint only when the clip contains them whole, so
/// a clip never over-paints outside its own shape.
pub(super) fn rect_inside_polygon_clips(
    clips: &[Vec<(f32, f32)>],
    x_px: i32,
    y_px: i32,
    width_px: i32,
    height_px: i32,
) -> bool {
    if clips.is_empty() {
        return true;
    }
    let x0 = x_px as f32;
    let y0 = y_px as f32;
    let x1 = x_px.saturating_add(width_px) as f32;
    let y1 = y_px.saturating_add(height_px) as f32;
    let cx = (x0 + x1) / 2.0;
    let cy = (y0 + y1) / 2.0;
    let probe = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (cx, cy)];
    clips.iter().all(|clip| {
        probe
            .iter()
            .all(|&(px, py)| point_in_polygon(clip, px, py))
    })
}

/// Even-odd point-in-polygon test (ray crossing).
fn point_in_polygon(polygon: &[(f32, f32)], px: f32, py: f32) -> bool {
    let count = polygon.len();
    if count < 3 {
        return false;
    }
    let mut inside = false;
    for index in 0..count {
        let (x1, y1) = polygon[index];
        let (x2, y2) = polygon[(index + 1) % count];
        if (y1 > py) != (y2 > py) {
            let cross = (px - x1) * (y2 - y1) - (x2 - x1) * (py - y1);
            if cross.abs() < f32::EPSILON {
                continue;
            }
            let crosses = if y2 > y1 {
                cross > 0.0
            } else {
                cross < 0.0
            };
            if crosses {
                inside = !inside;
            }
        }
    }
    inside
}

/// Intersects a draw rectangle with every active overflow:hidden clip on the
/// stack. Returns None when the draw falls entirely outside the clips.
pub(super) fn clip_against_stack(
    clip_stack: &[crate::render::DrawRect],
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Option<(i32, i32, i32, i32)> {
    let mut cur = (x, y, w, h);
    for clip in clip_stack {
        let (cx, cy, cw, ch) = cur;
        let x0 = cx.max(clip.x_px);
        let y0 = cy.max(clip.y_px);
        let x1 = cx.saturating_add(cw).min(clip.x_px.saturating_add(clip.width_px));
        let y1 = cy.saturating_add(ch).min(clip.y_px.saturating_add(clip.height_px));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        cur = (x0, y0, x1 - x0, y1 - y0);
    }
    Some(cur)
}

pub(super) fn clip_rect_to_viewport(
    x_px: i32,
    y_px: i32,
    width_px: i32,
    height_px: i32,
    viewport_width_px: i32,
    viewport_height_px: i32,
) -> Option<(i32, i32, i32, i32)> {
    if width_px <= 0 || height_px <= 0 {
        return None;
    }
    if viewport_width_px <= 0 || viewport_height_px <= 0 {
        return None;
    }

    let x0 = x_px as i64;
    let y0 = y_px as i64;
    let x1 = x0.saturating_add(width_px as i64);
    let y1 = y0.saturating_add(height_px as i64);

    let cx0 = x0.max(0);
    let cy0 = y0.max(0);
    let cx1 = x1.min(viewport_width_px as i64);
    let cy1 = y1.min(viewport_height_px as i64);

    let w = cx1.saturating_sub(cx0);
    let h = cy1.saturating_sub(cy0);
    if w <= 0 || h <= 0 {
        return None;
    }

    let x: i32 = cx0.try_into().ok()?;
    let y: i32 = cy0.try_into().ok()?;
    let w: i32 = w.try_into().ok()?;
    let h: i32 = h.try_into().ok()?;
    Some((x, y, w, h))
}

pub(super) fn fill_linear_gradient_rect_clipped(
    painter: &mut dyn Painter,
    rect: &DrawLinearGradientRect,
    clip_x_px: i32,
    clip_y_px: i32,
    clip_width_px: i32,
    clip_height_px: i32,
) -> Result<(), String> {
    if clip_width_px <= 0 || clip_height_px <= 0 {
        return Ok(());
    }

    // Angled gradients (css-images-3 section 3.1) project every pixel onto
    // the gradient line; the strip fast paths below only cover the axes.
    let diagonal_angle = match rect.direction {
        crate::style::GradientDirection::Angle(deg) => Some(deg),
        crate::style::GradientDirection::Corner { x, y } => Some(
            crate::style::corner_gradient_angle(
                x, y, rect.width_px, rect.height_px,
            ),
        ),
        _ => None,
    };
    if let Some(deg) = diagonal_angle {
        return paint_diagonal_gradient(painter, rect, clip_x_px, clip_y_px, clip_width_px, clip_height_px, deg);
    }

    // Both ends stay in declaration order: the reversed axis directions flip
    // the strip sampling inside color_along (the stop path relied on this
    // swap before, which inverted every stop list on `to top` / `to left`).
    let (start, end) = (rect.start_color, rect.end_color);

    let den = match rect.direction {
        crate::style::GradientDirection::TopToBottom | crate::style::GradientDirection::BottomToTop => {
            rect.height_px.saturating_sub(1)
        }
        crate::style::GradientDirection::LeftToRight | crate::style::GradientDirection::RightToLeft => {
            rect.width_px.saturating_sub(1)
        }
        crate::style::GradientDirection::Angle(_) | crate::style::GradientDirection::Corner { .. } => {
            rect.height_px.saturating_sub(1)
        }
    };
    if den <= 0 {
        if rect.radius_px > 0 {
            return painter.fill_rounded_rect(
                clip_x_px,
                clip_y_px,
                clip_width_px,
                clip_height_px,
                rect.radius_px,
                start,
            );
        }
        painter.fill_rect(clip_x_px, clip_y_px, clip_width_px, clip_height_px, start)?;
        return Ok(());
    }

    // Strip colour: explicit stop list when present (with wraparound for the
    // repeating form), otherwise the classic two-colour interpolation.
    let reversed = matches!(
        rect.direction,
        crate::style::GradientDirection::BottomToTop | crate::style::GradientDirection::RightToLeft
    );
    let color_along = |along: i32| -> Color {
        // `to top` / `to left`: the gradient line's start sits at the far end
        // of the paint axis, so the strip positions flip.
        let along = if reversed { den - along } else { along };
        if !rect.stops.is_empty() {
            return color_at_stops(along, &rect.stops, rect.repeating);
        }
        let f = (along.clamp(0, den) as f32) / (den as f32);
        mix_premultiplied(start, end, f)
    };

    // Per-strip inset from the rounded-rect silhouette: rows of a vertical
    // gradient shrink horizontally near the top/bottom corners, columns of a
    // horizontal gradient shrink vertically near the left/right corners.
    let strip_inset = |along: i32| -> i32 {
        if rect.radius_px <= 0 {
            return 0;
        }
        let r = rect.radius_px.min(rect.width_px.min(rect.height_px)) as f32;
        let span = if matches!(
            rect.direction,
            crate::style::GradientDirection::TopToBottom
                | crate::style::GradientDirection::BottomToTop
                | crate::style::GradientDirection::Angle(_)
                | crate::style::GradientDirection::Corner { .. }
        ) {
            rect.height_px
        } else {
            rect.width_px
        };
        let from_start = along as f32;
        let from_end = (span.saturating_sub(along)) as f32;
        let d = (r - from_start.min(from_end)).max(0.0);
        if d <= 0.0 {
            return 0;
        }
        if d >= r {
            return r as i32; // corner square region: full inset
        }
        (r - (r * r - d * d).sqrt()).round() as i32
    };

    match rect.direction {
        crate::style::GradientDirection::Angle(_) | crate::style::GradientDirection::Corner { .. } => {
            unreachable!("handled by the diagonal path above")
        }
        crate::style::GradientDirection::TopToBottom | crate::style::GradientDirection::BottomToTop => {
            let start_y_in_rect = clip_y_px.saturating_sub(rect.y_px);
            // Draw in bands: one fill per band instead of one per row. A
            // smooth gradient over hundreds of rows costs hundreds of D2D
            // calls per frame otherwise (the pelican page repaints every
            // frame, and that alone made the animation crawl).
            const BAND_PX: i32 = 4;
            let mut y = 0;
            while y < clip_height_px {
                let band_h = BAND_PX.min(clip_height_px - y);
                let y_in_rect = start_y_in_rect.saturating_add(y);
                let color = color_along(y_in_rect);
                let inset = strip_inset(y_in_rect).min(clip_width_px / 2);
                painter.fill_rect(
                    clip_x_px + inset,
                    clip_y_px + y,
                    clip_width_px - inset * 2,
                    band_h,
                    color,
                )?;
                y += band_h;
            }
        }
        crate::style::GradientDirection::LeftToRight | crate::style::GradientDirection::RightToLeft => {
            let start_x_in_rect = clip_x_px.saturating_sub(rect.x_px);
            const BAND_PX: i32 = 4;
            let mut x = 0;
            while x < clip_width_px {
                let band_w = BAND_PX.min(clip_width_px - x);
                let x_in_rect = start_x_in_rect.saturating_add(x);
                let color = color_along(x_in_rect);
                let inset = strip_inset(x_in_rect).min(clip_height_px / 2);
                painter.fill_rect(
                    clip_x_px + x,
                    clip_y_px + inset,
                    band_w,
                    clip_height_px - inset * 2,
                    color,
                )?;
                x += band_w;
            }
        }
    }

    Ok(())
}

/// Piecewise colour from a sorted stop list. `repeating` tiles the pattern:
/// positions beyond the last stop wrap by the full stop span.
/// Paints an angled gradient (css-images-3 section 3.1): every pixel of the
/// (clipped) box projects onto the gradient line, whose length is
/// |W*sin A| + |H*cos A|, and samples the stop list there. Rounded-rect
/// silhouettes clip per pixel.
#[allow(clippy::too_many_arguments)]
fn paint_diagonal_gradient(
    painter: &mut dyn Painter,
    rect: &DrawLinearGradientRect,
    clip_x_px: i32,
    clip_y_px: i32,
    clip_width_px: i32,
    clip_height_px: i32,
    deg: f32,
) -> Result<(), String> {
    let w = rect.width_px.max(1) as f32;
    let h = rect.height_px.max(1) as f32;
    let a = deg.to_radians();
    let (sin_a, cos_a) = (a.sin(), a.cos());
    let line_len = (w * sin_a.abs() + h * cos_a.abs()).max(1.0);
    let center_x = w / 2.0;
    let center_y = h / 2.0;
    let radius = rect.radius_px.max(0) as f32;

    let x_end = clip_x_px.saturating_add(clip_width_px);
    let y_end = clip_y_px.saturating_add(clip_height_px);
    for py in clip_y_px..y_end {
        // Rounded-rect membership per row (skip when the radius is 0).
        let mut row_spans: Vec<(i32, i32)> = Vec::new();
        if radius <= 0.0 {
            row_spans.push((clip_x_px, x_end));
        } else {
            let r = radius.min(w.min(h));
            let inner_w = (w - 2.0 * r).max(0.0);
            let inner_h = (h - 2.0 * r).max(0.0);
            let mut run_start: Option<i32> = None;
            for px in clip_x_px..x_end {
                let lx = px as f32 + 0.5;
                let ly = py as f32 + 0.5;
                let dx = (lx - center_x).abs() - inner_w / 2.0;
                let dy = (ly - center_y).abs() - inner_h / 2.0;
                let (dx, dy) = (dx.max(0.0), dy.max(0.0));
                let inside = dx * dx + dy * dy <= r * r;
                match (run_start, inside) {
                    (None, true) => run_start = Some(px),
                    (Some(s), false) => {
                        row_spans.push((s, px));
                        run_start = None;
                    }
                    _ => {}
                }
            }
            if let Some(s) = run_start {
                row_spans.push((s, x_end));
            }
        }
        for (x0, x1) in row_spans {
            for px in x0..x1 {
                let lx = px as f32 + 0.5 - center_x;
                let ly = py as f32 + 0.5 - center_y;
                let along = (lx * sin_a - ly * cos_a) + line_len / 2.0;
                let color = color_at_stops(
                    along.round() as i32,
                    &rect.stops,
                    rect.repeating,
                );
                painter.fill_rect(px, py, 1, 1, color)?;
            }
        }
    }
    Ok(())
}

/// Interpolates two colors with premultiplied alpha (css-color-4 section
/// 13.5): un-premultiply each by its own alpha, interpolate the straight
/// components, then re-premultiply.
fn mix_premultiplied(a: Color, b: Color, f: f32) -> Color {
    // Interpolate the premultiplied components (color * alpha, both in
    // 0..255), then divide by the interpolated alpha to get the straight
    // bytes the display list stores (css-color-4 section 13.5).
    let alpha_a = a.a as f32 / 255.0;
    let alpha_b = b.a as f32 / 255.0;
    let mixc = |x: f32, y: f32| -> f32 { x + (y - x) * f };
    let alpha_out = mixc(alpha_a, alpha_b);
    if alpha_out <= 0.0 {
        return Color { r: 0, g: 0, b: 0, a: 0 };
    }
    let component = |x: u8, y: u8| -> u8 {
        let premultiplied = mixc(x as f32 * alpha_a, y as f32 * alpha_b);
        (premultiplied / alpha_out).round().clamp(0.0, 255.0) as u8
    };
    Color {
        r: component(a.r, b.r),
        g: component(a.g, b.g),
        b: component(a.b, b.b),
        a: (alpha_out * 255.0).round().clamp(0.0, 255.0) as u8,
    }
}

pub(crate) fn color_at_stops(along: i32, stops: &[(i32, Color)], repeating: bool) -> Color {
    if stops.is_empty() {
        return stops.first().map(|s| s.1).unwrap_or(Color::BLACK);
    }
    let span = stops.last().map(|s| s.0).unwrap_or(0);
    let mut t = along;
    if repeating && span > 0 {
        t = along.rem_euclid(span);
    }
    let first = stops.first().expect("non-empty");
    if t <= first.0 {
        return first.1;
    }
    let last = stops.last().expect("non-empty");
    if t >= last.0 {
        return last.1;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t >= a.0 && t <= b.0 {
            if b.0 <= a.0 {
                return b.1;
            }
            let f = ((t - a.0) as f32) / ((b.0 - a.0) as f32);
            // Premultiplied interpolation (css-color-4 section 13.5): the
            // straight form fades a colored stop through gray-black on the
            // way to transparent.
            return mix_premultiplied(a.1, b.1, f);
        }
    }
    last.1
}
