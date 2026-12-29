use crate::geom::Color;
use crate::image::Argb32Image;
use crate::style::{FontFamily, GradientDirection, TextLocale};
use std::rc::Rc;
use std::sync::Arc;

/// The decoration line pattern (css-text-decor-3 section 2.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDecorStyle {
    #[default]
    Solid,
    Double,
    Dotted,
    Dashed,
    Wavy,
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStyle {
    pub color: Color,
    pub bold: bool,
    pub underline: bool,
    /// CSS `text-decoration: line-through`: the strike-through line.
    pub line_through: bool,
    /// CSS `text-decoration-line: overline` (css-text-decor-3 section 2.1).
    pub overline: bool,
    /// The decoration line color (section 2.3); None = the text color.
    pub decoration_color: Option<Color>,
    /// The decoration line pattern (section 2.2).
    pub decoration_style: TextDecorStyle,
    /// css-text-decor-4: the underline's y offset from its default (px).
    pub underline_offset_px: Option<i32>,
    /// css-text-decor-4: the decoration line's thickness (px).
    pub decoration_thickness_px: Option<i32>,
    pub font_family: FontFamily,
    pub font_size_px: i32,
    pub letter_spacing_px: i32,
    /// CSS font-style italic/oblique (css-fonts-3 section 3.4): the backend
    /// selects the italic face when the family has one.
    pub italic: bool,
    /// CSS font-stretch as a percentage (css-fonts-3 section 3.4's keywords
    /// map to 50..200).
    pub font_stretch_pct: u16,
    /// CSS word-spacing (css-text-3 section 7.1): added at each word
    /// separator (the space advance includes it per the spec's table).
    pub word_spacing_px: i32,
    /// CSS tab-size as a px measure (css-text-3 section 4.2): the preserved
    /// tab advances to the next multiple of this.
    pub tab_size_px: i32,
    /// Numeric CSS font-weight (100-900): the backend picks the matching
    /// face, so `800` does not render like `700`.
    pub font_weight: u16,
    /// Document language: selects the font fallback for scripts the family
    /// does not cover (a Chinese page must not fall back as if it were
    /// English — the fallback font has different glyph metrics).
    pub locale: TextLocale,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            color: Color::BLACK,
            bold: false,
            underline: false,
            line_through: false,
            font_family: FontFamily::SansSerif,
            font_size_px: 16,
            letter_spacing_px: 0,
            italic: false,
            font_stretch_pct: 100,
            overline: false,
            decoration_color: None,
            decoration_style: TextDecorStyle::Solid,
            word_spacing_px: 0,
            tab_size_px: 0,
            locale: TextLocale::EnUs,
            font_weight: 400,
            underline_offset_px: None,
            decoration_thickness_px: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FontMetricsPx {
    pub ascent_px: i32,
    pub descent_px: i32,
}

impl FontMetricsPx {
    pub fn line_height_px(self) -> i32 {
        self.ascent_px.saturating_add(self.descent_px).max(1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewport {
    pub width_px: i32,
    pub height_px: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawRect {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub color: Color,
}

/// A `clip-path: polygon()` clip region: the reference box (the element's
/// border box) plus the unresolved vertex list. Paint-time commands resolve
/// the vertices against the box, so the height can be patched after layout.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawPolygonClip {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub points: Vec<crate::style::ClipPathVertex>,
}

impl DrawPolygonClip {
    /// Resolves the vertex list against the reference box, in CSS px.
    /// Percentages take the corresponding box axis; px vertices are
    /// relative to the box origin.
    pub fn resolve_points(&self) -> Vec<(f32, f32)> {
        let mut out = Vec::with_capacity(self.points.len() / 2);
        let mut iter = self.points.iter();
        while let (Some(vx), Some(vy)) = (iter.next(), iter.next()) {
            let x = match vx {
                crate::style::ClipPathVertex::Percent(p) => self.width_px as f32 * p / 100.0,
                crate::style::ClipPathVertex::Px(v) => *v,
            };
            let y = match vy {
                crate::style::ClipPathVertex::Percent(p) => self.height_px as f32 * p / 100.0,
                crate::style::ClipPathVertex::Px(v) => *v,
            };
            out.push((self.x_px as f32 + x, self.y_px as f32 + y));
        }
        out
    }
}

/// The horizontal intervals of a polygon along the scanline `y`, using the
/// even-odd rule. Empty when the line misses the polygon.
pub fn polygon_scanline_spans(points: &[(f32, f32)], y: f32) -> Vec<(f32, f32)> {
    let mut crossings: Vec<f32> = Vec::new();
    let count = points.len();
    if count < 3 {
        return Vec::new();
    }
    for index in 0..count {
        let (x1, y1) = points[index];
        let (x2, y2) = points[(index + 1) % count];
        let (low, high) = if y1 <= y2 { (y1, y2) } else { (y2, y1) };
        if y < low || y >= high {
            continue;
        }
        crossings.push(x1 + (y - y1) * (x2 - x1) / (y2 - y1));
    }
    crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    crossings.chunks(2).map(|pair| (pair[0], pair[1])).collect()
}

/// The rectangles a polygon covers inside a clip rectangle, merged per
/// scanline run so a shallow slope costs one fill per run rather than one
/// per pixel row. Coordinates are integer CSS px.
pub fn polygon_spans_in_rect(
    points: &[(f32, f32)],
    x_px: i32,
    y_px: i32,
    width_px: i32,
    height_px: i32,
) -> Vec<(i32, i32, i32, i32)> {
    if width_px <= 0 || height_px <= 0 || points.len() < 3 {
        return Vec::new();
    }
    let left = x_px as f32;
    let right = (x_px + width_px) as f32;
    let mut spans = Vec::new();
    // The intervals of the current run of identical rows, plus the run's
    // first row and height. A run flushes whenever the intervals change.
    let mut intervals: Option<Vec<(i32, i32)>> = None;
    let mut run_start = 0;
    let mut run_height = 0;
    let flush = |spans: &mut Vec<(i32, i32, i32, i32)>,
                 intervals: &Option<Vec<(i32, i32)>>,
                 start: i32,
                 height: i32| {
        if let Some(list) = intervals {
            for &(xa, xb) in list {
                spans.push((xa, start, xb - xa, height));
            }
        }
    };
    for row in y_px..y_px + height_px {
        let y = row as f32 + 0.5;
        let mut row_intervals: Vec<(i32, i32)> = Vec::new();
        for (xa, xb) in polygon_scanline_spans(points, y) {
            let clamped_xa = xa.max(left);
            let clamped_xb = xb.min(right);
            if clamped_xb <= clamped_xa {
                continue;
            }
            row_intervals.push((clamped_xa.floor() as i32, clamped_xb.ceil() as i32));
        }
        if row_intervals.is_empty() {
            flush(&mut spans, &intervals, run_start, run_height);
            intervals = None;
            continue;
        }
        if intervals.as_ref() == Some(&row_intervals) {
            run_height += 1;
            continue;
        }
        flush(&mut spans, &intervals, run_start, run_height);
        intervals = Some(row_intervals);
        run_start = row;
        run_height = 1;
    }
    flush(&mut spans, &intervals, run_start, run_height);
    spans
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrawLinearGradientRect {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub direction: GradientDirection,
    pub start_color: Color,
    pub end_color: Color,
    /// Rounded-rect silhouette applied while rasterising (border-radius on a
    /// gradient background). 0 = plain rectangle.
    pub radius_px: i32,
    /// Explicit stops in px along the gradient axis (sorted, resolved from
    /// the CSS stops against the box). Empty = plain two-colour falloff.
    pub stops: Vec<(i32, Color)>,
    /// Parsed CSS stops — the source of truth for re-resolving `stops` when
    /// the final box height lands (the background command is created before
    /// the height is known).
    pub stops_css: Vec<crate::style::GradientStop>,
    /// `repeating-linear-gradient`: the stop pattern tiles along the axis.
    pub repeating: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawBackdropBlur {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub radius_px: i32,
}

/// A background image layer (css-images-3 section 2.1): tiled per
/// background-repeat at paint time, when the box height is final.
#[derive(Clone, Debug)]
pub struct DrawBackgroundImage {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    /// 0 = repeat both, 1 = no-repeat, 2 = repeat-x, 3 = repeat-y.
    pub repeat: u8,
    /// background-position as percentages of the leftover space.
    pub position: (f32, f32),
    /// The <length> position components: an exact px offset from the
    /// origin edge (the acid2 checker interleave uses `1px 0`).
    pub position_px: (f32, f32),
    /// The positioning area (css-backgrounds-3 section 2.8): the tiles tile
    /// this rect.
    pub origin: (i32, i32, i32, i32),
    /// The painting area (section 2.7): the tiles clip to this rect.
    pub clip: (i32, i32, i32, i32),
    /// css-backgrounds-3 section 2.5: 0 = scroll (the positioning area is
    /// the element), 1 = fixed (the positioning area is the viewport — the
    /// tiles anchor there and ignore the scroll).
    pub attachment: u8,
    /// background-size: None = the natural size; Cover/Contain scale;
    /// (w, h) explicit px (0 = the natural size for that axis).
    pub size: crate::style::BackgroundSize,
    pub image: std::sync::Arc<Argb32Image>,
}

#[derive(Clone, Debug)]
pub struct DrawRadialGradientRect {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    /// Centre as a percentage of the box, so the paint pass can scale it to the
    /// laid-out rectangle without re-parsing the CSS.
    pub center_x_pct: f32,
    pub center_y_pct: f32,
    /// The resolved ending shape's radii (css-images-3 section 3.2.1).
    pub radius_x_px: i32,
    pub radius_y_px: i32,
    /// The declared size (extent keywords re-resolve against the box).
    pub size: crate::style::RadialSize,
    /// Stops resolved in px along the gradient ray (100% = radius_x).
    pub stops: Vec<(i32, Color)>,
    /// Parsed CSS stops — the source of truth for re-resolving `stops`.
    pub stops_css: Vec<crate::style::GradientStop>,
    /// `repeating-radial-gradient`: the pattern tiles along the ray.
    pub repeating: bool,
    /// Rounded-rect silhouette applied while rasterising (border-radius on a
    /// gradient background). 0 = plain rectangle.
    pub radius_px: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawRoundedRect {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub radius_px: i32,
    pub color: Color,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawRoundedRectBorder {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub radius_px: i32,
    pub border_width_px: i32,
    pub color: Color,
}

/// The `border-top` band of a box whose top corners are rounded and whose
/// other borders are zero: the band between the top outline (corner
/// semi-axes radius_x_px × radius_y_px) and the same curve offset
/// border_width_px downward. Decorative arcs (wings, eyebrows) are exactly
/// this shape.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawArcBorderTop {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub radius_x_px: f32,
    pub radius_y_px: f32,
    pub border_width_px: i32,
    pub color: Color,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawText {
    pub x_px: i32,
    pub y_px: i32,
    pub text: String,
    pub style: TextStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawImage {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub opacity: u8,
    pub image: Arc<Argb32Image>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawSvg {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub opacity: u8,
    pub svg_xml: Rc<str>,
}

#[derive(Clone, Debug)]
pub enum DisplayCommand {
    /// Clips the following commands to this rectangle until PopClip. The
    /// paint pass intersects draw bounds with the active clip
    /// (overflow:hidden). Images/Svg pass through unclipped (v1).
    PushClipRect(DrawRect),
    PopClip,
    /// Clips the following commands to a polygon (clip-path) until
    /// PopPolygonClip. Percentages in `points` resolve against this box, so a
    /// late height patch keeps the shape.
    PushPolygonClip(DrawPolygonClip),
    PopPolygonClip,
    /// Frosted glass: blurs the CURRENT back-buffer content in this region
    /// (everything painted so far), then the element's own background
    /// composites over it (backdrop-filter: blur).
    BackdropBlur(DrawBackdropBlur),
    Rect(DrawRect),
    LinearGradientRect(DrawLinearGradientRect),
    RadialGradientRect(DrawRadialGradientRect),
    RoundedRect(DrawRoundedRect),
    RoundedRectBorder(DrawRoundedRectBorder),
    ArcBorderTop(DrawArcBorderTop),
    Text(DrawText),
    Image(DrawImage),
    BackgroundImage(DrawBackgroundImage),
    Svg(DrawSvg),
    PushOpacity(u8),
    PopOpacity(u8),
    PushFixed,
    PopFixed,
    /// css-position-3 section 6: pins the enclosed commands' y so the
    /// element sticks within its container while scrolling. The fields are
    /// document-space: the element's y/height, the container's y/height,
    /// and the resolved top offset.
    PushSticky {
        element_y: i32,
        element_height: i32,
        container_y: i32,
        container_height: i32,
        top_px: i32,
    },
    PopSticky,
    /// Starts a 2D affine transform for the following commands: [a, b, c, d,
    /// e, f] with x' = a*x + c*y + e, y' = b*x + d*y + f. Pairs with
    /// PopTransform.
    PushTransform([f32; 6]),
    PopTransform,
}

#[derive(Clone, Debug, Default)]
pub struct DisplayList {
    pub commands: Vec<DisplayCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkHitRegion {
    pub href: Rc<str>,
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub is_fixed: bool,
}

impl LinkHitRegion {
    pub fn contains_point(&self, x_px: i32, y_px: i32) -> bool {
        if self.width_px <= 0 || self.height_px <= 0 {
            return false;
        }
        let within_x = x_px >= self.x_px && x_px < self.x_px.saturating_add(self.width_px);
        let within_y = y_px >= self.y_px && y_px < self.y_px.saturating_add(self.height_px);
        within_x && within_y
    }
}

pub trait TextMeasurer {
    fn font_metrics_px(&self, style: TextStyle) -> FontMetricsPx;
    fn text_width_px(&self, text: &str, style: TextStyle) -> Result<i32, String>;
}

/// Zeros every pixel of a premultiplied RGBA raster that falls outside the
/// rounded-rectangle silhouette of a `width_px × height_px` box with the given
/// corner radius. Gradient backgrounds use this so `border-radius` shapes them.
fn mask_rounded_silhouette(
    image: &mut Argb32Image,
    width_px: i32,
    height_px: i32,
    radius_px: i32,
) {
    let w = image.width as f32;
    let h = image.height as f32;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = (radius_px.min(width_px.min(height_px)) as f32).max(0.0);
    if r <= 0.0 {
        return;
    }
    let cx = width_px as f32 / 2.0;
    let cy = height_px as f32 / 2.0;
    let inner_x = cx - r;
    let inner_y = cy - r;
    for py in 0..image.height {
        let by = (py as f32 + 0.5) * (height_px as f32 / h);
        let dy = ((by - cy).abs() - inner_y).max(0.0);
        for px in 0..image.width {
            let bx = (px as f32 + 0.5) * (width_px as f32 / w);
            let dx = ((bx - cx).abs() - inner_x).max(0.0);
            // Signed distance of the point from the rounded box (<0 = inside).
            if (dx * dx + dy * dy).sqrt() > r {
                let idx = (py as usize * image.width as usize + px as usize) * 4;
                image.data[idx] = 0;
                image.data[idx + 1] = 0;
                image.data[idx + 2] = 0;
                image.data[idx + 3] = 0;
            }
        }
    }
}

/// The y offset (from the box top) of a box's top outline at horizontal
/// position `x`: a flat edge between the two corner arcs (semi-axes
/// `radius_x` × `radius_y`, clamped to the width), the outline CSS paints a
/// rounded `border-top` along.
fn top_border_outline_y(x: f32, width: f32, radius_x: f32, radius_y: f32) -> f32 {
    let rx = radius_x.clamp(0.0, width / 2.0);
    if rx <= 0.0 || radius_y <= 0.0 {
        return 0.0;
    }
    let dx = if x < rx {
        (rx - x) / rx
    } else if x > width - rx {
        (x - (width - rx)) / rx
    } else {
        0.0
    };
    let t = (1.0 - dx * dx).clamp(0.0, 1.0);
    radius_y * (1.0 - t.sqrt())
}

pub trait Painter: TextMeasurer {
    /// The CSS→device scale this painter applies (1.0 when unscaled). The
    /// background-tile composer renders fractional-phase patterns (the
    /// acid2's 2px checker at a 1.25 display scale) at device resolution.
    fn device_scale(&self) -> f32 {
        1.0
    }
    fn clear(&mut self) -> Result<(), String>;
    fn push_opacity(&mut self, opacity: u8) -> Result<(), String>;
    fn pop_opacity(&mut self, opacity: u8) -> Result<(), String>;
    /// Composes the given affine transform (see PushTransform) onto the
    /// current transform; every later draw is mapped through it until
    /// pop_transform restores the previous one.
    fn push_transform(&mut self, matrix: &[f32; 6]) -> Result<(), String>;
    fn pop_transform(&mut self) -> Result<(), String>;
    /// Clips subsequent drawing to the rectangle in the painter's current
    /// coordinate space. Backends without layer support keep their existing
    /// display-list intersection behaviour.
    fn push_clip_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
    ) -> Result<(), String> {
        let _ = (x_px, y_px, width_px, height_px);
        Ok(())
    }
    fn pop_clip(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn fill_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        color: Color,
    ) -> Result<(), String>;
    fn fill_rounded_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
        color: Color,
    ) -> Result<(), String>;
    fn stroke_rounded_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
        border_width_px: i32,
        color: Color,
    ) -> Result<(), String>;
    /// Strokes a `border-top` band over a box with rounded top corners (see
    /// DrawArcBorderTop). Default: overlapping discs along the outline, so
    /// every backend renders it through fill_rounded_rect.
    fn stroke_top_border_arc(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        radius_x_px: f32,
        radius_y_px: f32,
        border_width_px: i32,
        color: Color,
    ) -> Result<(), String> {
        if width_px <= 0 || border_width_px <= 0 || radius_x_px <= 0.0 || radius_y_px <= 0.0 {
            return Ok(());
        }
        let band = border_width_px as f32;
        let width = width_px as f32;
        let steps = width_px.max(1);
        for i in 0..=steps {
            let x = (i as f32 / steps as f32) * width;
            let outline_y = top_border_outline_y(x, width, radius_x_px, radius_y_px);
            // Disc centred on the band: the outline is the band's top edge.
            let left = (x_px as f32 + x - band / 2.0).round() as i32;
            let top = (y_px as f32 + outline_y).round() as i32;
            self.fill_rounded_rect(
                left,
                top,
                border_width_px,
                border_width_px,
                (border_width_px / 2).max(1),
                color,
            )?;
        }
        Ok(())
    }
    /// backdrop-filter: blur — blurs the CURRENT back-buffer content in this
    /// region (everything painted so far). Default: no-op (backends without
    /// direct back-buffer access).
    fn draw_backdrop_blur(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
    ) -> Result<(), String> {
        let _ = (x_px, y_px, width_px, height_px, radius_px);
        Ok(())
    }
    fn draw_text(&mut self, x_px: i32, y_px: i32, text: &str, style: TextStyle)
        -> Result<(), String>;
    /// Paints a radial gradient filling the given box.
    ///
    /// No painter backend exposes an elliptical fill, so the gradient is
    /// rasterised into a premultiplied image and drawn once. A single blend per
    /// pixel is what keeps a translucent scrim translucent: stacked primitive
    /// fills would multiply its alpha instead. The default rasterises on every
    /// call; backends with frame-to-frame state (the window painter) override
    /// this to cache the rasterised image — a full-window scrim re-rasterised
    /// every frame measured ~8 ms.
    fn fill_radial_gradient_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
        gradient: &DrawRadialGradientRect,
    ) -> Result<(), String> {
        match rasterize_radial_gradient(gradient) {
            Some(image) => self.draw_image(x_px, y_px, width_px, height_px, &image, 255),
            None => {
                if radius_px > 0 {
                    self.fill_rounded_rect(x_px, y_px, width_px, height_px, radius_px, gradient.stops.first().map(|s| s.1).unwrap_or_default())
                } else {
                    self.fill_rect(x_px, y_px, width_px, height_px, gradient.stops.first().map(|s| s.1).unwrap_or_default())
                }
            }
        }
    }
    fn draw_image(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        image: &Argb32Image,
        opacity: u8,
    ) -> Result<(), String>;    fn draw_svg(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        svg_xml: &str,
        opacity: u8,
    ) -> Result<(), String>;
    fn flush(&mut self) -> Result<(), String>;
}

/// Rasterises a radial gradient box into a premultiplied image — the shared
/// body of `Painter::fill_radial_gradient_rect` and the window painter's
/// cached override. `None` when the gradient is a single flat colour: the
/// caller's plain rect fill is cheaper than an image draw.
pub fn rasterize_radial_gradient(gradient: &DrawRadialGradientRect) -> Option<Argb32Image> {
    const MAX_RASTER_AXIS_PX: u32 = 192;
    let inner_color = gradient.stops.first().map(|s| s.1).unwrap_or_default();
    let outer_color = gradient.stops.last().map(|s| s.1).unwrap_or_default();
    if inner_color == outer_color && gradient.stops.len() < 2 {
        return None;
    }

    // The falloff is smooth, so a fixed working resolution scaled up by the
    // backend filter is indistinguishable from per-pixel evaluation, and a
    // full-window scrim stays cheap.
    let width = gradient.width_px as u32;
    let height = gradient.height_px as u32;
    let scale = (MAX_RASTER_AXIS_PX as f32 / width.max(height) as f32).min(1.0);
    let raster_width = ((width as f32 * scale).round() as u32).max(1);
    let raster_height = ((height as f32 * scale).round() as u32).max(1);
    let mut image = Argb32Image::radial_gradient(
        raster_width,
        raster_height,
        gradient.width_px,
        gradient.height_px,
        gradient,
    );
    if gradient.radius_px > 0 {
        mask_rounded_silhouette(&mut image, gradient.width_px, gradient.height_px, gradient.radius_px);
    }
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(points: Vec<(crate::style::ClipPathVertex, crate::style::ClipPathVertex)>) -> DrawPolygonClip {
        DrawPolygonClip {
            x_px: 0,
            y_px: 0,
            width_px: 100,
            height_px: 100,
            points: points
                .into_iter()
                .flat_map(|(x, y)| vec![x, y])
                .collect(),
        }
    }

    fn percent(value: f32) -> crate::style::ClipPathVertex {
        crate::style::ClipPathVertex::Percent(value)
    }

    fn px(value: f32) -> crate::style::ClipPathVertex {
        crate::style::ClipPathVertex::Px(value)
    }

    #[test]
    fn polygon_clip_resolves_percent_against_the_reference_box() {
        let draw = clip(vec![
            (percent(0.0), percent(0.0)),
            (percent(50.0), percent(100.0)),
            (percent(100.0), percent(0.0)),
        ]);
        let points = draw.resolve_points();
        assert_eq!(points, vec![(0.0, 0.0), (50.0, 100.0), (100.0, 0.0)]);
    }

    #[test]
    fn polygon_clip_resolves_px_from_the_box_origin() {
        let mut draw = clip(vec![
            (px(10.0), px(20.0)),
            (px(30.0), px(40.0)),
        ]);
        draw.x_px = 100;
        draw.y_px = 200;
        draw.width_px = 400;
        draw.height_px = 200;
        let points = draw.resolve_points();
        assert_eq!(points, vec![(110.0, 220.0), (130.0, 240.0)]);
    }

    #[test]
    fn scanline_spans_cover_a_triangle_top_down() {
        let points = vec![(0.0, 100.0), (50.0, 0.0), (100.0, 100.0)];
        let at = |y: f32| polygon_scanline_spans(&points, y);
        // The apex sits at (50, 0): half a pixel into the triangle both
        // edges have already crossed, a quarter pixel each side of the apex.
        assert_eq!(at(0.5), vec![(49.75, 50.25)]);
        assert_eq!(at(50.5), vec![(24.75, 75.25)]);
        assert_eq!(at(99.5), vec![(0.25, 99.75)]);
        assert!(at(100.5).is_empty());
    }

    #[test]
    fn spans_merge_rows_with_identical_intervals() {
        // A rectangle of constant width: every row shares one interval, so
        // the whole band collapses into a single fill rectangle.
        let points = vec![
            (10.0, 10.0),
            (90.0, 10.0),
            (90.0, 20.0),
            (10.0, 20.0),
        ];
        let spans = polygon_spans_in_rect(&points, 0, 0, 100, 30);
        assert_eq!(spans, vec![(10, 10, 80, 10)]);
    }

    #[test]
    fn spans_follow_the_slope_of_a_polygon() {
        // A right triangle widening downward: the spans must widen too.
        let points = vec![(0.0, 0.0), (40.0, 40.0), (0.0, 40.0)];
        let spans = polygon_spans_in_rect(&points, 0, 0, 100, 40);
        assert!(!spans.is_empty());
        let widest = spans.iter().map(|(_, _, w, _)| *w).max().expect("a width");
        let narrowest = spans.iter().map(|(_, _, w, _)| *w).min().expect("a width");
        assert!(narrowest <= 2, "narrowest={narrowest}");
        assert!(widest >= 38, "widest={widest}");
        // Rows below the polygon carry no fill.
        assert!(spans.iter().all(|(_, y, _, _)| *y < 40));
    }

    #[test]
    fn spans_are_clipped_to_the_requested_rectangle() {
        let points = vec![
            (0.0, 0.0),
            (500.0, 0.0),
            (500.0, 500.0),
            (0.0, 500.0),
        ];
        let spans = polygon_spans_in_rect(&points, 20, 20, 30, 30);
        assert_eq!(spans, vec![(20, 20, 30, 30)]);
    }
}
