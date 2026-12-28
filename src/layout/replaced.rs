use crate::dom::Element;
use crate::geom::{Color, Rect};
use crate::image::Argb32Image;
use std::collections::HashMap;
use std::sync::Arc;
use crate::render::{DisplayCommand, DrawImage, DrawRoundedRect, DrawSvg, DrawText};
use crate::style::{ComputedStyle, CustomProperties};
use std::rc::Rc;

use super::{inline, LayoutEngine};

impl LayoutEngine<'_> {
    /// Latest backing store of the document-order canvas with `index`. The
    /// `Arc` flows into the display list untouched: cloning the pixel buffer
    /// out of it per relayout used to be a per-frame 4.9 MB copy.
    fn load_canvas_frame(&self, index: usize) -> Option<Arc<Argb32Image>> {
        self.resources.load_canvas(index)
    }

    pub(super) fn paint_replaced_content(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        ancestors: &[&Element],
        content_box: Rect,
    ) -> Result<(), String> {
        if content_box.width <= 0 || content_box.height <= 0 {
            return Ok(());
        }

        match element.name.as_str() {
            "img" => {
                if let Some(src) = element.attributes.get("src") {
                    if let Some(image) = self.load_image(src)? {
                        // object-fit maps the natural size into the box
                        // (css-images-3 section 4.5); object-position places
                        // the mapped content (section 4.6).
                        let nat_w = image.width.max(1) as f32;
                        let nat_h = image.height.max(1) as f32;
                        let box_w = content_box.width as f32;
                        let box_h = content_box.height as f32;
                        let (pos_x, pos_y) = style.object_position;
                        let (dx, dy, dw, dh, needs_clip) = match style.object_fit {
                            crate::style::ObjectFit::Fill => (
                                content_box.x,
                                content_box.y,
                                content_box.width,
                                content_box.height,
                                false,
                            ),
                            crate::style::ObjectFit::Contain => {
                                let s = (box_w / nat_w).min(box_h / nat_h);
                                let dw = nat_w * s;
                                let dh = nat_h * s;
                                let dx =
                                    content_box.x as f32 + (box_w - dw) * pos_x / 100.0;
                                let dy =
                                    content_box.y as f32 + (box_h - dh) * pos_y / 100.0;
                                (dx.round() as i32, dy.round() as i32, dw.round() as i32, dh.round() as i32, false)
                            }
                            crate::style::ObjectFit::Cover => {
                                let s = (box_w / nat_w).max(box_h / nat_h);
                                let dw = nat_w * s;
                                let dh = nat_h * s;
                                let dx =
                                    content_box.x as f32 + (box_w - dw) * pos_x / 100.0;
                                let dy =
                                    content_box.y as f32 + (box_h - dh) * pos_y / 100.0;
                                (dx.round() as i32, dy.round() as i32, dw.round() as i32, dh.round() as i32, true)
                            }
                            crate::style::ObjectFit::None_ => (
                                (content_box.x as f32
                                    + (box_w - nat_w) * pos_x / 100.0)
                                    .round() as i32,
                                (content_box.y as f32
                                    + (box_h - nat_h) * pos_y / 100.0)
                                    .round() as i32,
                                nat_w.round() as i32,
                                nat_h.round() as i32,
                                nat_w > box_w || nat_h > box_h,
                            ),
                            crate::style::ObjectFit::ScaleDown => {
                                let s_contain = (box_w / nat_w).min(box_h / nat_h);
                                let s_cover = (box_w / nat_w).max(box_h / nat_h);
                                // min(none, contain): the natural size when it
                                // already fits, else the contained size.
                                if nat_w <= box_w && nat_h <= box_h {
                                    let dx = content_box.x as f32
                                        + (box_w - nat_w) * pos_x / 100.0;
                                    let dy = content_box.y as f32
                                        + (box_h - nat_h) * pos_y / 100.0;
                                    (dx.round() as i32, dy.round() as i32, nat_w.round() as i32, nat_h.round() as i32, false)
                                } else {
                                    let dw = nat_w * s_contain;
                                    let dh = nat_h * s_contain;
                                    let _ = s_cover;
                                    let dx = content_box.x as f32
                                        + (box_w - dw) * pos_x / 100.0;
                                    let dy = content_box.y as f32
                                        + (box_h - dh) * pos_y / 100.0;
                                    (dx.round() as i32, dy.round() as i32, dw.round() as i32, dh.round() as i32, false)
                                }
                            }
                        };
                        if needs_clip {
                            // The overflowing mapped content crops to the
                            // content box (a replaced element never paints
                            // outside its box through object-fit).
                            self.list.commands.push(DisplayCommand::PushClipRect(
                                crate::render::DrawRect {
                                    x_px: content_box.x,
                                    y_px: content_box.y,
                                    width_px: content_box.width,
                                    height_px: content_box.height,
                                    color: crate::geom::Color::TRANSPARENT,
                                },
                            ));
                        }
                        self.list.commands.push(DisplayCommand::Image(DrawImage {
                            x_px: dx,
                            y_px: dy,
                            width_px: dw,
                            height_px: dh,
                            opacity: 255,
                            image,
                        }));
                        if needs_clip {
                            self.list
                                .commands
                                .push(DisplayCommand::PopClip);
                        }
                    }
                }
            }
                        "object" => {
                // WHATWG HTML section 4.8.6: an object whose data is an image
                // renders as that image (the data attribute carries the
                // src role; the failing loads fall back to the children).
                if let Some(src) = element.attributes.get("data") {
                    if let Some(image) = self.load_image(src)? {
                        let nat_w = image.width.max(1) as f32;
                        let nat_h = image.height.max(1) as f32;
                        let box_w = content_box.width as f32;
                        let box_h = content_box.height as f32;
                        let (pos_x, pos_y) = style.object_position;
                        let (dx, dy, dw, dh, needs_clip) = match style.object_fit {
                            crate::style::ObjectFit::Fill => (
                                content_box.x,
                                content_box.y,
                                content_box.width,
                                content_box.height,
                                false,
                            ),
                            _ => {
                                let sc = (box_w / nat_w).min(box_h / nat_h);
                                let dw2 = nat_w * sc;
                                let dh2 = nat_h * sc;
                                let dx2 = content_box.x as f32
                                    + (box_w - dw2) * pos_x;
                                let dy2 = content_box.y as f32
                                    + (box_h - dh2) * pos_y;
                                (dx2 as i32, dy2 as i32, dw2 as i32, dh2 as i32, false)
                            }
                        };
                        if needs_clip {
                            self.list.commands.push(DisplayCommand::PushClipRect(
                                crate::render::DrawRect {
                                    x_px: content_box.x,
                                    y_px: content_box.y,
                                    width_px: content_box.width,
                                    height_px: content_box.height,
                                    color: crate::geom::Color::TRANSPARENT,
                                },
                            ));
                        }
                        self.list.commands.push(DisplayCommand::Image(DrawImage {
                            x_px: dx,
                            y_px: dy,
                            width_px: dw,
                            height_px: dh,
                            opacity: 255,
                            image,
                        }));
                        if needs_clip {
                            self.list.commands.push(DisplayCommand::PopClip);
                        }
                    }
                }
            }
"canvas" => {
                // Record the rect for every painted canvas (even when no
                // frame arrived yet) so the index stays aligned with the
                // bridge's document-order canvas numbering.
                let canvas_index = self.canvas_rects.len();
                self.canvas_rects.push(content_box);
                if let Some(image) = self.load_canvas_frame(canvas_index) {
                    self.list.commands.push(DisplayCommand::Image(DrawImage {
                        x_px: content_box.x,
                        y_px: content_box.y,
                        width_px: content_box.width,
                        height_px: content_box.height,
                        opacity: 255,
                        image,
                    }));
                    self.canvas_image_commands.push(self.list.commands.len() - 1);
                } else {
                    // No frame yet: the host must relayout once when the first
                    // frame arrives, since this command does not exist.
                    self.canvas_image_commands.push(usize::MAX);
                }
            }
            "svg" => {
                // CSS animations on the SVG's internal groups (wheels, legs,
                // head...) bake their current phase into transform="matrix()"
                // attributes, which D2D's SVG renderer honours per frame.
                // SVG <text> elements are extracted into engine Text commands
                // (D2D's SVG subset does not render text).
                let (xml, texts) =
                    self.serialize_svg_animated(element, style, ancestors, &style.custom_properties);
                self.list.commands.push(DisplayCommand::Svg(DrawSvg {
                    x_px: content_box.x,
                    y_px: content_box.y,
                    width_px: content_box.width,
                    height_px: content_box.height,
                    opacity: 255,
                    svg_xml: Rc::from(xml),
                }));
                // Overlay the extracted <text> runs, scaled from SVG user
                // units to the element's box.
                if content_box.width > 0 && content_box.height > 0 {
                    let vb = svg_viewbox_dims(element).unwrap_or((0.0, 0.0));
                    if vb.0 > 0.0 && vb.1 > 0.0 {
                        let sx = content_box.width as f32 / vb.0;
                        let sy = content_box.height as f32 / vb.1;
                        for t in &texts {
                            let Some(matrix) = t.matrix else {
                                continue;
                            };
                            // Map the SVG-space anchor through the composed
                            // matrix, then scale to the element box.
                            let ux = matrix[0] * t.x + matrix[2] * t.y + matrix[4];
                            let uy = matrix[1] * t.x + matrix[3] * t.y + matrix[5];
                            let px = content_box.x as f32 + ux * sx;
                            let py = content_box.y as f32 + uy * sy;
                            let mut text_style = self.text_style_for(style);
                            text_style.font_size_px =
                                ((t.font_size * sy) as i32).clamp(6, 200);
                            if let Some(color) = t.color {
                                text_style.color = color;
                            }
                            text_style.color.a =
                                (text_style.color.a as f32 * t.opacity).round() as u8;
                            self.list.commands.push(DisplayCommand::Text(DrawText {
                                x_px: px as i32,
                                y_px: py as i32,
                                text: t.content.clone(),
                                style: text_style,
                            }));
                        }
                    }
                }
            }
            "input" => self.paint_input_control(element, style, content_box)?,
            "progress" => self.paint_progress_bar(element, style, content_box),
            _ => {}
        }

        Ok(())
    }

    /// Serializes the inline SVG with CSS animations baked in: each animated
    /// group's current transform phase becomes a transform="matrix()"
    /// attribute, which D2D's SVG renderer honours per frame. Non-animated
    /// subtrees stay static. Also resolves var() fill colours and extracts
    /// <text> runs (D2D's SVG subset renders no text).
    pub(super) fn serialize_svg_animated(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        ancestors: &[&Element],
        vars: &CustomProperties,
    ) -> (String, Vec<SvgTextRun>) {
        // transform-box defaults to view-box on SVG elements: percent and
        // keyword transform origins resolve against the viewBox dims — this
        // is what makes the page's own logic flaws (wheels orbiting the
        // view-box centre) reproduce exactly as Firefox renders them.
        let view_box_dims = svg_viewbox_dims(element);
        let mut transforms: HashMap<usize, [f32; 6]> = HashMap::new();
        let mut paint: HashMap<usize, crate::layout::svg_xml::SvgPaintOverride> = HashMap::new();
        let mut texts: Vec<SvgTextRun> = Vec::new();
        let mut chain: Vec<&Element> = ancestors.to_vec();
        chain.push(element);
        let parent_style = style.clone();
        self.collect_svg_animation_transforms(
            element,
            &parent_style,
            &mut chain,
            &mut transforms,
            &mut paint,
            &mut [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0],
            view_box_dims,
            &mut texts,
        );
        let xml =
            inline::serialize_element_xml_with_transforms(element, vars, &transforms, &paint);
        if std::env::var("OAB_TRACE").is_ok() {
            eprintln!(
                "[svg-bake] transforms={} xml_len={} matrix_count={}",
                transforms.len(),
                xml.len(),
                xml.matches("transform=\"matrix(").count()
            );
        }
        (xml, texts)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_svg_animation_transforms<'doc>(
        &mut self,
        element: &'doc Element,
        parent_style: &ComputedStyle,
        chain: &mut Vec<&'doc Element>,
        transforms: &mut HashMap<usize, [f32; 6]>,
        paint: &mut HashMap<usize, crate::layout::svg_xml::SvgPaintOverride>,
        ancestor_matrix: &mut [f32; 6],
        view_box: Option<(f32, f32)>,
        texts: &mut Vec<SvgTextRun>,
    ) {
        let style = self.cached_style(element, parent_style, chain);
        // CSS fill/stroke on SVG elements overrides the presentation
        // attributes (SVG cascade): record the resolved paint so the
        // serializer can inline it (a path styled only through a CSS rule
        // would otherwise fall back to the SVG default black).
        if style.svg_fill.is_some() || style.svg_stroke.is_some() || style.svg_stroke_width.is_some()
        {
            paint.insert(
                element as *const Element as usize,
                crate::layout::svg_xml::SvgPaintOverride {
                    fill: style.svg_fill,
                    stroke: style.svg_stroke,
                    stroke_width: style.svg_stroke_width,
                },
            );
        }
        // Compose this element's own animated/static transform with the
        // ancestors' so child coordinates map correctly.
        let mut local = *ancestor_matrix;
        if style.animation.is_some() || !style.transform.is_empty() {
            let transform = self.effective_transform(Some(element), &style);
            // The page declares transform-box: fill-box: transform-origin
            // values are offsets from the REFERENCE BOX's top-left corner
            // (the element's geometry bbox), per CSS. transform-origin:
            // 150px 255px on the wheel group therefore pivots at
            // bbox.topleft + (150, 255) — a point OFF the wheel — which is
            // the page's own logic flaw that Firefox reproduces (the wheels
            // orbit and pass through their correct spot once per revolution).
            // Percent/keyword origins are bbox-relative.
            let bbox = svg_subtree_bbox(element);
            // transform-origin resolves against the transform-box reference
            // box: `fill-box` is the element's own geometry bbox, `view-box`
            // (the SVG default) is the nearest viewport's viewBox. A page
            // declaring `transform-box: view-box` on a wheel group rotates
            // about the viewBox centre; resolving it against the bbox instead
            // throws the rotation far off the wheel. Origin values are
            // offsets from that reference box's top-left corner, per CSS.
            let (ref_size, ref_origin) = match style.transform_box {
                crate::style::TransformBox::ViewBox => (view_box, Some((0.0, 0.0))),
                _ => (bbox.map(|b| (b.2, b.3)), bbox.map(|b| (b.0, b.1))),
            };
            let resolve_origin =
                |len: &crate::style::CssLength, size: Option<f32>, base: f32| -> f32 {
                    match len {
                        crate::style::CssLength::Px(v) => base + *v as f32,
                        crate::style::CssLength::Percent(p) => {
                            base + size.map(|s| s * p / 100.0).unwrap_or(0.0)
                        }
                        _ => base,
                    }
                };
            let (ox_len, oy_len) = style.transform_origin;
            let ox = resolve_origin(
                &ox_len,
                ref_size.map(|s| s.0),
                ref_origin.map(|o| o.0).unwrap_or(0.0),
            );
            let oy = resolve_origin(
                &oy_len,
                ref_size.map(|s| s.1),
                ref_origin.map(|o| o.1).unwrap_or(0.0),
            );
            if let Some(m) =
                LayoutEngine::compose_paint_matrix_pub(&transform, 0, 0, ox, oy)
            {
                local = compose_affine(ancestor_matrix, &m);
                if style.animation.is_some() {
                    // A CSS animation INSIDE the SVG (wheel, wing, cloud...)
                    // means the whole document is animated: the host must
                    // relayout every frame to bake the new phase. Without this
                    // a page whose only animations live on SVG descendants is
                    // treated as static and freezes on the first frame.
                    self.saw_animation = true;
                    if std::env::var("OAB_TRACE").is_ok() {
                        eprintln!(
                            "[svg-anim] {:?} m=[{:.4},{:.4},{:.4},{:.4},{:.2},{:.2}]",
                            element.attributes.classes, m[0], m[1], m[2], m[3], m[4], m[5]
                        );
                    }
                    transforms.insert(element as *const Element as usize, m);
                }
            }
        }
        // SVG <text>: D2D's SVG subset renders no text, so extract the run
        // with its composed transform for the engine's own text pipeline.
        if element.name == "text" {
            let content: String = element
                .children
                .iter()
                .filter_map(|c| match c {
                    crate::dom::Node::Text(s) => Some(s.trim().to_owned()),
                    _ => None,
                })
                .collect();
            if !content.is_empty() {
                let font_size = element
                    .attributes
                    .get("font-size")
                    .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
                    .unwrap_or(14.0);
                let color = element
                    .attributes
                    .get("fill")
                    .and_then(|v| crate::style::parse_css_color(v))
                    .or_else(|| {
                        chain.iter().rev().find_map(|ancestor| {
                            ancestor
                                .attributes
                                .get("fill")
                                .and_then(|v| crate::style::parse_css_color(v))
                        })
                    });
                let has_smil = element.children.iter().any(|child| {
                    matches!(child, crate::dom::Node::Element(animate) if animate.name == "animate")
                });
                if has_smil {
                    self.saw_animation = true;
                }
                let now_ms = if has_smil { super::anim_epoch_ms() } else { 0.0 };
                let x = smil_animated_value(element, "x", now_ms).unwrap_or_else(|| {
                    element
                        .attributes
                        .get("x")
                        .and_then(|v| v.trim().parse::<f32>().ok())
                        .unwrap_or(0.0)
                });
                let y = smil_animated_value(element, "y", now_ms).unwrap_or_else(|| {
                    element
                        .attributes
                        .get("y")
                        .and_then(|v| v.trim().parse::<f32>().ok())
                        .unwrap_or(0.0)
                });
                let opacity = smil_animated_value(element, "opacity", now_ms)
                    .or_else(|| {
                        element
                            .attributes
                            .get("opacity")
                            .and_then(|v| v.trim().parse::<f32>().ok())
                    })
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                texts.push(SvgTextRun {
                    x,
                    y,
                    font_size,
                    color,
                    opacity,
                    content,
                    matrix: Some(local_matrix(ancestor_matrix, &local)),
                });
            }
        }
        for child in &element.children {
            if let crate::dom::Node::Element(child) = child {
                chain.push(child);
                let mut child_matrix = local;
                self.collect_svg_animation_transforms(
                    child,
                    &style,
                    chain,
                    transforms,
                    paint,
                    &mut child_matrix,
                    view_box,
                    texts,
                );
                chain.pop();
            }
        }
    }

    /// `input[type=range]`: track + accent fill + thumb, Chrome-like. The
    /// value/min/max attributes drive the thumb position; interaction is not
    /// wired yet (the bridge has no form-event channel).
    fn paint_range_input(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        content_box: Rect,
    ) -> Result<(), String> {
        if content_box.width <= 0 || content_box.height <= 0 {
            return Ok(());
        }
        let attr_num = |name: &str, default: f32| -> f32 {
            element
                .attributes
                .get(name)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(default)
        };
        let min = attr_num("min", 0.0);
        let max = attr_num("max", 100.0).max(min);
        let value = attr_num("value", min).clamp(min, max);
        let span = (max - min).max(0.001);
        let frac = ((value - min) / span).clamp(0.0, 1.0);

        // Chrome's UA hover state enlarges the thumb a touch; the host
        // mirrors the pointer with a data attribute (the page's own :hover
        // styling on form shadows is not modelled).
        let hovered = element
            .attributes
            .get("data-slider-hover")
            .is_some_and(|v| !v.is_empty());
        let accent = style.accent_color.unwrap_or(crate::geom::Color {
            r: 0x0e,
            g: 0xa5,
            b: 0xe9,
            a: 255,
        });
        let track_color = crate::geom::Color { r: 0xd9, g: 0xd9, b: 0xd9, a: 255 };

        let track_height = 4;
        let track_y = content_box.y + (content_box.height - track_height).max(0) / 2;
        let thumb_d = if hovered { 15 } else { 13 };
        let thumb_r = thumb_d / 2;
        let travel = (content_box.width - thumb_d).max(0);
        let thumb_x = content_box.x + (travel as f32 * frac).round() as i32;
        let thumb_y = content_box.y + (content_box.height - thumb_d).max(0) / 2;

        // Unfilled track: full width, rounded.
        self.list
            .commands
            .push(DisplayCommand::RoundedRect(DrawRoundedRect {
                x_px: content_box.x,
                y_px: track_y,
                width_px: content_box.width,
                height_px: track_height,
                radius_px: track_height / 2,
                color: track_color,
            }));
        // Accent fill from the track start to the thumb centre.
        let fill_w = (thumb_x + thumb_r).saturating_sub(content_box.x).min(content_box.width);
        if fill_w > 0 {
            self.list
                .commands
                .push(DisplayCommand::RoundedRect(DrawRoundedRect {
                    x_px: content_box.x,
                    y_px: track_y,
                    width_px: fill_w,
                    height_px: track_height,
                    radius_px: track_height / 2,
                    color: accent,
                }));
        }
        // Thumb: accent disc.
        self.list
            .commands
            .push(DisplayCommand::RoundedRect(DrawRoundedRect {
                x_px: thumb_x,
                y_px: thumb_y,
                width_px: thumb_d,
                height_px: thumb_d,
                radius_px: thumb_r,
                color: accent,
            }));
        self.range_inputs.push(crate::layout::RangeInputHit {
            key: crate::browser::element_fade_key_pub(element),
            rect: content_box,
            min,
            max,
            value,
        });
        Ok(())
    }

    /// WHATWG HTML <progress>: a UA bar whose fill is value/max. A missing or
    /// malformed value attribute is the indeterminate state (a sliding stripe
    /// per the UA stylesheet); an explicit 0 draws an empty track.
    fn paint_progress_bar(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        content_box: Rect,
    ) {
        if content_box.width <= 0 || content_box.height <= 0 {
            return;
        }
        let parse = |name: &str| -> Option<f32> {
            element
                .attributes
                .get(name)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite())
        };
        let max = parse("max").filter(|m| *m > 0.0).unwrap_or(1.0);
        let value = parse("value");
        let accent = style.accent_color.unwrap_or(crate::geom::Color {
            r: 0x0e,
            g: 0xa5,
            b: 0xe9,
            a: 255,
        });
        let track_color = crate::geom::Color { r: 0xd9, g: 0xd9, b: 0xd9, a: 255 };
        let radius = (content_box.height / 2).max(0);

        self.list.commands.push(DisplayCommand::RoundedRect(DrawRoundedRect {
            x_px: content_box.x,
            y_px: content_box.y,
            width_px: content_box.width,
            height_px: content_box.height,
            radius_px: radius,
            color: track_color,
        }));

        let frac = match value {
            Some(v) => (v / max).clamp(0.0, 1.0),
            None => {
                // Indeterminate: a bounded stripe whose position comes from the
                // global clock, so it animates without any page script.
                let phase = crate::layout::anim_epoch_pub() % 1200.0 / 1200.0;
                (phase * 1.4 - 0.2).clamp(0.0, 1.0)
            }
        };
        let fill_w = ((content_box.width as f32) * frac).round() as i32;
        if fill_w > 0 {
            self.list.commands.push(DisplayCommand::RoundedRect(DrawRoundedRect {
                x_px: content_box.x,
                y_px: content_box.y,
                width_px: fill_w,
                height_px: content_box.height,
                radius_px: radius,
                color: accent,
            }));
        }
    }

    fn paint_input_control(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        content_box: Rect,
    ) -> Result<(), String> {
        let input_type = element
            .attributes
            .get("type")
            .unwrap_or("text")
            .trim()
            .to_ascii_lowercase();

        if input_type == "range" {
            return self.paint_range_input(element, style, content_box);
        }

        let (text, center_text, is_placeholder) = match input_type.as_str() {
            "submit" | "button" | "reset" => {
                let mut label = element.attributes.get("value").unwrap_or("").trim();
                if label.is_empty() {
                    label = match input_type.as_str() {
                        "reset" => "Reset",
                        _ => "Submit",
                    };
                }
                (label, true, false)
            }
            _ => {
                let value = element.attributes.get("value").unwrap_or("").trim();
                if !value.is_empty() {
                    (value, false, false)
                } else {
                    let placeholder = element.attributes.get("placeholder").unwrap_or("").trim();
                    (placeholder, false, true)
                }
            }
        };

        if text.is_empty() {
            return Ok(());
        }

        let transformed = style.text_transform.apply(text);
        let text = transformed.as_ref();

        let mut text_style = self.text_style_for(style);
        text_style.underline = false;
        if is_placeholder {
            text_style.color = placeholder_color(text_style.color);
        }

        let metrics = self.measurer.font_metrics_px(text_style);
        let ascent_px = metrics.ascent_px.max(1);
        let descent_px = metrics.descent_px.max(0);
        let text_height_px = ascent_px.saturating_add(descent_px).max(1);
        let y_offset = content_box
            .height
            .saturating_sub(text_height_px)
            .max(0)
            / 2;
        let baseline_y = content_box.y.saturating_add(y_offset).saturating_add(ascent_px);

        let mut x_px = content_box.x;
        if center_text {
            let text_width_px = self.measurer.text_width_px(text, text_style)?;
            x_px = x_px.saturating_add(
                content_box
                    .width
                    .saturating_sub(text_width_px.max(0))
                    .max(0)
                    / 2,
            );
        }

        self.list.commands.push(DisplayCommand::Text(DrawText {
            x_px,
            y_px: baseline_y,
            text: text.to_owned(),
            style: text_style,
        }));

        Ok(())
    }
}

/// One extracted SVG <text> run, positioned in SVG user units.
pub(crate) struct SvgTextRun {
    pub x: f32,
    pub y: f32,
    pub font_size: f32,
    pub color: Option<Color>,
    pub opacity: f32,
    pub content: String,
    pub matrix: Option<[f32; 6]>,
}

fn smil_animated_value(element: &Element, attribute_name: &str, now_ms: f32) -> Option<f32> {
    for child in &element.children {
        let crate::dom::Node::Element(animate) = child else {
            continue;
        };
        if animate.name != "animate"
            || !animate
                .attributes
                .get("attributename")
                .is_some_and(|name| name == attribute_name)
        {
            continue;
        }
        let values: Vec<f32> = animate
            .attributes
            .get("values")?
            .split(';')
            .filter_map(|value| value.trim().parse::<f32>().ok())
            .collect();
        if values.is_empty() {
            return None;
        }
        let duration_ms = parse_smil_duration_ms(animate.attributes.get("dur")?)?;
        if duration_ms <= 0.0 {
            return None;
        }
        let repeat_count = animate.attributes.get("repeatcount").unwrap_or("1");
        let elapsed_ms = if repeat_count == "indefinite" {
            now_ms % duration_ms
        } else {
            let count = repeat_count.parse::<f32>().unwrap_or(1.0).max(0.0);
            now_ms.min(duration_ms * count)
        };
        if values.len() == 1 {
            return values.first().copied();
        }
        let position = elapsed_ms / duration_ms * (values.len() - 1) as f32;
        let index = position.floor() as usize;
        if index >= values.len() - 1 {
            return values.last().copied();
        }
        let fraction = position - index as f32;
        return Some(values[index] + (values[index + 1] - values[index]) * fraction);
    }
    None
}

fn parse_smil_duration_ms(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some(ms) = value.strip_suffix("ms") {
        return ms.trim().parse::<f32>().ok();
    }
    value
        .strip_suffix('s')
        .unwrap_or(value)
        .trim()
        .parse::<f32>()
        .ok()
        .map(|seconds| seconds * 1000.0)
}

fn local_matrix(_ancestor: &[f32; 6], composed: &[f32; 6]) -> [f32; 6] {
    *composed
}

/// a∘b in affine form (apply b first, then a).
fn compose_affine(a: &[f32; 6], b: &[f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

/// The viewBox dims of an <svg> element: "min-x min-y width height".
fn svg_viewbox_dims(element: &Element) -> Option<(f32, f32)> {
    let vb = element.attributes.get("viewbox")?;
    let nums: Vec<f32> = vb
        .split_whitespace()
        .filter_map(|t| t.parse::<f32>().ok())
        .collect();
    if nums.len() == 4 {
        Some((nums[2], nums[3]))
    } else {
        None
    }
}

fn placeholder_color(base: Color) -> Color {
    fn mix_channel(channel: u8) -> u8 {
        ((channel as u16 + 255) / 2) as u8
    }

    Color {
        r: mix_channel(base.r),
        g: mix_channel(base.g),
        b: mix_channel(base.b),
        a: base.a,
    }
}

/// The element's geometry bbox in SVG user units, unioning the circle,
/// ellipse and rect shapes in the subtree (paths are skipped) — the
/// reference box for transform-box: fill-box origins.
fn svg_subtree_bbox(element: &Element) -> Option<(f32, f32, f32, f32)> {
    fn attr_f32(el: &Element, name: &str) -> Option<f32> {
        el.attributes.get(name)?.trim().parse::<f32>().ok()
    }
    fn union(bbox: &mut Option<(f32, f32, f32, f32)>, x: f32, y: f32, w: f32, h: f32) {
        match bbox {
            Some((bx, by, bw, bh)) => {
                let x1 = bx.min(x);
                let y1 = by.min(y);
                let x2 = (*bx + *bw).max(x + w);
                let y2 = (*by + *bh).max(y + h);
                *bbox = Some((x1, y1, x2 - x1, y2 - y1));
            }
            None => *bbox = Some((x, y, w, h)),
        }
    }
    fn walk(el: &Element, bbox: &mut Option<(f32, f32, f32, f32)>) {
        match el.name.as_str() {
            "circle" => {
                // cx/cy default to 0 per SVG; a wheel group that translates
                // its children often omits them.
                let cx = attr_f32(el, "cx").unwrap_or(0.0);
                let cy = attr_f32(el, "cy").unwrap_or(0.0);
                if let Some(r) = attr_f32(el, "r") {
                    union(bbox, cx - r, cy - r, 2.0 * r, 2.0 * r);
                }
            }
            "ellipse" => {
                let cx = attr_f32(el, "cx").unwrap_or(0.0);
                let cy = attr_f32(el, "cy").unwrap_or(0.0);
                if let (Some(rx), Some(ry)) = (attr_f32(el, "rx"), attr_f32(el, "ry")) {
                    union(bbox, cx - rx, cy - ry, 2.0 * rx, 2.0 * ry);
                }
            }
            "rect" => {
                if let (Some(x), Some(y), Some(w), Some(h)) = (
                    attr_f32(el, "x"),
                    attr_f32(el, "y"),
                    attr_f32(el, "width"),
                    attr_f32(el, "height"),
                ) {
                    union(bbox, x, y, w, h);
                }
            }
            "path" => {
                // Parse numeric coordinates from the `d` attribute: all numbers
                // that are not part of a command letter are treated as x/y
                // pairs. This gives an approximate bbox for fill-box origins —
                // enough for transform-origin on groups of paths (the pelican's
                // wing/scarf/legs are all `<g>` elements containing paths).
                if let Some(d_str) = el.attributes.get("d") {
                    let mut nums: Vec<f32> = Vec::new();
                    let mut num_start: Option<usize> = None;
                    for (idx, ch) in d_str.char_indices() {
                        let is_num_char = ch.is_ascii_digit() || ch == '.' || ch == '-'
                            || ch == 'e' || ch == 'E';
                        if is_num_char {
                            if num_start.is_none() { num_start = Some(idx); }
                        } else if let Some(start) = num_start {
                            if let Ok(v) = d_str[start..idx].parse::<f32>() {
                                nums.push(v);
                            }
                            num_start = None;
                        }
                    }
                    if let Some(start) = num_start {
                        if let Ok(v) = d_str[start..].parse::<f32>() { nums.push(v); }
                    }
                    // Numbers alternate x,y in absolute coords (approximate —
                    // relative commands and arcs make this inexact but the
                    // bbox is still a usable reference for transform-origin).
                    let mut j = 0;
                    while j + 1 < nums.len() {
                        union(bbox, nums[j], nums[j + 1], 0.0, 0.0);
                        j += 2;
                    }
                }
            }
            _ => {}
        }
        for child in &el.children {
            if let crate::dom::Node::Element(child) = child {
                walk(child, bbox);
            }
        }
    }
    let mut bbox = None;
    walk(element, &mut bbox);
    bbox
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_normalized_viewbox_attribute() {
        let doc = crate::html::parse_document("<svg viewBox='0 0 520 360'></svg>");
        let svg = doc.find_first_element_by_name("svg").expect("svg exists");
        assert_eq!(svg_viewbox_dims(svg), Some((520.0, 360.0)));
    }

    #[test]
    fn smil_text_values_advance_with_time() {
        let doc = crate::html::parse_document(
            "<text x='410' y='90' font-size='22'>♪\
               <animate attributeName='x' values='410;425;410' dur='2.4s' repeatCount='indefinite'/>\
               <animate attributeName='opacity' values='0.1;0.8;0.1' dur='2.4s' repeatCount='indefinite'/>\
             </text>",
        );
        let text = doc.find_first_element_by_name("text").expect("text exists");
        let x = smil_animated_value(text, "x", 1200.0).expect("animated x");
        let opacity = smil_animated_value(text, "opacity", 1200.0).expect("animated opacity");
        assert!((x - 425.0).abs() < 0.0001, "x={x}");
        assert!((opacity - 0.8).abs() < 0.0001, "opacity={opacity}");
        assert_eq!(smil_animated_value(text, "x", 2400.0), Some(410.0));
    }
}