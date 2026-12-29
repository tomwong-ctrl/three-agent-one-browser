// layout engine
mod flex;
mod floats;
mod helpers;
mod inline;
mod replaced;
mod svg_xml;
mod table;

use crate::dom::{Document, Element, Node};
use crate::geom::{Color, Edges, Rect};
use crate::image::Argb32Image;
use crate::render::{
    DisplayCommand, DisplayList, DrawArcBorderTop, DrawBackdropBlur, DrawBackgroundImage,
    DrawImage, DrawLinearGradientRect, DrawText,
    DrawPolygonClip, DrawRadialGradientRect, DrawRect, DrawRoundedRect, DrawRoundedRectBorder,
    LinkHitRegion, TextMeasurer, TextStyle, Viewport,
};
use crate::resources::ResourceLoader;
use crate::style::{
    ComputedStyle, Display, Float, Position, StyleComputer, TransformFn, Visibility,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use helpers::*;

/// Cross-layout style cache: the computed cascade is stable while an
/// element's own attributes are unchanged, so animated pages (per-tick
/// relayouts) reuse it instead of re-matching rules for every element every
/// frame. Keyed by (bridge snapshot id, attribute-content hash): the host
/// replaces the whole document tree every snapshot — pointer keys would miss
/// every frame, and the old clear-on-snapshot forced a full cascade (~20 ms
/// per frame). The attribute hash invalidates a node whose class/style
/// writes changed its own cascade.
#[derive(Default)]
pub struct StyleCache {
    entries: HashMap<(u64, u64), ComputedStyle>,
}

impl StyleCache {

    pub fn new() -> Self {
        Self::default()
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// css-transitions-1: a property target snapshot for one element. Used to
/// detect a computed-value change (the previous value is the "before-change"
/// value the transition starts from).
#[derive(Clone, Debug, PartialEq)]
struct TransitionTarget {
    background: Option<Color>,
    color: Color,
    transform: Vec<TransformFn>,
    box_shadows: Vec<crate::style::BoxShadow>,
}

#[derive(Clone, Debug)]
enum TransitionValue {
    Background(Option<Color>),
    Color(Color),
    Transform(Vec<TransformFn>),
    Shadows(Vec<crate::style::BoxShadow>),
}

#[derive(Clone, Debug)]
struct ActiveTransition {
    from: TransitionValue,
    to: TransitionValue,
    start: Instant,
    duration_s: f32,
    delay_s: f32,
    timing: crate::style::TimingFunction,
}

/// Running CSS transitions for the properties this engine can interpolate:
/// background-color, color, transform and box-shadow. Keyed by the element's
/// document seq (unique among the cards/links that share a fade key). The
/// host keeps this in a RefCell so style computations from immutable layout
/// paths (inline measurement) can apply it too.
#[derive(Default)]
pub struct TransitionState {
    targets: HashMap<i32, TransitionTarget>,
    active: HashMap<(i32, u8), ActiveTransition>,
}

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    lerp_f32(a as f32, b as f32, t).round().clamp(0.0, 255.0) as u8
}

fn lerp_color(a: &Color, b: &Color, t: f32) -> Color {
    Color {
        r: lerp_u8(a.r, b.r, t),
        g: lerp_u8(a.g, b.g, t),
        b: lerp_u8(a.b, b.b, t),
        a: lerp_u8(a.a, b.a, t),
    }
}

fn transform_identity_like(value: &TransformFn) -> TransformFn {
    match value {
        TransformFn::Translate { .. } => TransformFn::Translate {
            x: 0.0,
            y: 0.0,
            x_percent: false,
            y_percent: false,
        },
        TransformFn::Scale { .. } => TransformFn::Scale { x: 1.0, y: 1.0 },
        TransformFn::Rotate { .. } => TransformFn::Rotate { radians: 0.0 },
        TransformFn::Matrix { .. } => TransformFn::Matrix {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        },
    }
}

fn lerp_transform_fn(a: &TransformFn, b: &TransformFn, t: f32) -> TransformFn {
    match (a, b) {
        (
            TransformFn::Translate {
                x,
                y,
                x_percent,
                y_percent,
            },
            TransformFn::Translate {
                x: x2,
                y: y2,
                x_percent: xp2,
                y_percent: yp2,
            },
        ) if x_percent == xp2 && y_percent == yp2 => TransformFn::Translate {
            x: lerp_f32(*x, *x2, t),
            y: lerp_f32(*y, *y2, t),
            x_percent: *x_percent,
            y_percent: *y_percent,
        },
        (TransformFn::Scale { x, y }, TransformFn::Scale { x: x2, y: y2 }) => {
            TransformFn::Scale {
                x: lerp_f32(*x, *x2, t),
                y: lerp_f32(*y, *y2, t),
            }
        }
        (TransformFn::Rotate { radians }, TransformFn::Rotate { radians: b }) => {
            TransformFn::Rotate {
                radians: lerp_f32(*radians, *b, t),
            }
        }
        (
            TransformFn::Matrix { a, b, c, d, e, f },
            TransformFn::Matrix {
                a: a2,
                b: b2,
                c: c2,
                d: d2,
                e: e2,
                f: f2,
            },
        ) => TransformFn::Matrix {
            a: lerp_f32(*a, *a2, t),
            b: lerp_f32(*b, *b2, t),
            c: lerp_f32(*c, *c2, t),
            d: lerp_f32(*d, *d2, t),
            e: lerp_f32(*e, *e2, t),
            f: lerp_f32(*f, *f2, t),
        },
        _ => b.clone(),
    }
}

fn lerp_transforms(from: &[TransformFn], to: &[TransformFn], t: f32) -> Vec<TransformFn> {
    let count = from.len().max(to.len());
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        match (from.get(index), to.get(index)) {
            (Some(a), Some(b)) => {
                if std::mem::discriminant(a) == std::mem::discriminant(b) {
                    out.push(lerp_transform_fn(a, b, t));
                } else if t < 0.5 {
                    let identity = transform_identity_like(b);
                    out.push(lerp_transform_fn(a, &identity, t * 2.0));
                } else {
                    let identity = transform_identity_like(b);
                    out.push(lerp_transform_fn(&identity, b, (t - 0.5) * 2.0));
                }
            }
            (Some(a), None) => {
                let identity = transform_identity_like(a);
                out.push(lerp_transform_fn(a, &identity, t));
            }
            (None, Some(b)) => {
                let identity = transform_identity_like(b);
                out.push(lerp_transform_fn(&identity, b, t));
            }
            (None, None) => {}
        }
    }
    out
}

fn lerp_shadows(
    from: &[crate::style::BoxShadow],
    to: &[crate::style::BoxShadow],
    t: f32,
) -> Vec<crate::style::BoxShadow> {
    let count = from.len().max(to.len());
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        match (from.get(index).copied(), to.get(index).copied()) {
            (Some(a), Some(b)) => out.push(crate::style::BoxShadow {
                x_px: lerp_f32(a.x_px, b.x_px, t),
                y_px: lerp_f32(a.y_px, b.y_px, t),
                blur_px: lerp_f32(a.blur_px, b.blur_px, t),
                spread_px: lerp_f32(a.spread_px, b.spread_px, t),
                color: lerp_color(&a.color, &b.color, t),
            }),
            (Some(a), None) => {
                let mut color = a.color;
                color.a = lerp_u8(color.a, 0, t);
                out.push(crate::style::BoxShadow {
                    x_px: a.x_px * (1.0 - t),
                    y_px: a.y_px * (1.0 - t),
                    blur_px: a.blur_px * (1.0 - t),
                    spread_px: a.spread_px * (1.0 - t),
                    color,
                });
            }
            (None, Some(b)) => {
                let mut color = b.color;
                color.a = lerp_u8(0, color.a, t);
                out.push(crate::style::BoxShadow {
                    x_px: b.x_px * t,
                    y_px: b.y_px * t,
                    blur_px: b.blur_px * t,
                    spread_px: b.spread_px * t,
                    color,
                });
            }
            (None, None) => {}
        }
    }
    out
}

fn interpolate_value(from: &TransitionValue, to: &TransitionValue, t: f32) -> TransitionValue {
    match (from, to) {
        (TransitionValue::Background(a), TransitionValue::Background(b)) => {
            let a = a.unwrap_or(Color { r: 0, g: 0, b: 0, a: 0 });
            let b = b.unwrap_or(Color { r: 0, g: 0, b: 0, a: 0 });
            TransitionValue::Background(Some(lerp_color(&a, &b, t)))
        }
        (TransitionValue::Color(a), TransitionValue::Color(b)) => {
            TransitionValue::Color(lerp_color(a, b, t))
        }
        (TransitionValue::Transform(a), TransitionValue::Transform(b)) => {
            TransitionValue::Transform(lerp_transforms(a, b, t))
        }
        (TransitionValue::Shadows(a), TransitionValue::Shadows(b)) => {
            TransitionValue::Shadows(lerp_shadows(a, b, t))
        }
        _ => to.clone(),
    }
}

impl TransitionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_active(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn clear(&mut self) {
        self.targets.clear();
        self.active.clear();
    }

    fn layer(&self, seq: i32, property: u8, now: Instant) -> Option<TransitionValue> {
        let fade = self.active.get(&(seq, property))?;
        let elapsed = now
            .saturating_duration_since(fade.start)
            .as_secs_f32()
            - fade.delay_s;
        let raw = if fade.duration_s <= 0.0 {
            1.0
        } else {
            (elapsed.max(0.0) / fade.duration_s).min(1.0)
        };
        if raw >= 1.0 {
            Some(fade.to.clone())
        } else {
            Some(interpolate_value(
                &fade.from,
                &fade.to,
                fade.timing.clone().ease(raw),
            ))
        }
    }

    fn start(&mut self, seq: i32, property: u8, from: TransitionValue, to: TransitionValue,
             style: &ComputedStyle) {
        let duration = style.transition_opacity_s.max(0.0);
        if duration <= 0.0 {
            self.active.remove(&(seq, property));
            return;
        }
        self.active.insert(
            (seq, property),
            ActiveTransition {
                from,
                to,
                start: Instant::now(),
                duration_s: duration,
                delay_s: style.transition_delay_s.max(0.0),
                timing: style.transition_timing.clone(),
            },
        );
    }

    /// Detects target-value changes for one element and applies running fades.
    fn update(&mut self, seq: i32, style: &mut ComputedStyle) {
        let now = Instant::now();
        let target = TransitionTarget {
            background: style.background_color,
            color: style.color,
            transform: style.transform.clone(),
            box_shadows: style.box_shadows.clone(),
        };
        if let Some(prev) = self.targets.get(&seq).cloned() {
            // background-color
            if style.transition_bg_color {
                if prev.background != target.background {
                    let from = match self.layer(seq, 0, now) {
                        Some(TransitionValue::Background(c)) => c,
                        _ => prev.background,
                    };
                    self.start(seq, 0, TransitionValue::Background(from),
                               TransitionValue::Background(target.background), style);
                }
            } else {
                self.active.remove(&(seq, 0));
            }
            // color
            if style.transition_color {
                if prev.color != target.color {
                    let from = match self.layer(seq, 1, now) {
                        Some(TransitionValue::Color(c)) => c,
                        _ => prev.color,
                    };
                    self.start(seq, 1, TransitionValue::Color(from),
                               TransitionValue::Color(target.color), style);
                }
            } else {
                self.active.remove(&(seq, 1));
            }
            // transform
            if style.transition_transform {
                if prev.transform != target.transform {
                    let from = match self.layer(seq, 2, now) {
                        Some(TransitionValue::Transform(v)) => v,
                        _ => prev.transform.clone(),
                    };
                    self.start(seq, 2, TransitionValue::Transform(from),
                               TransitionValue::Transform(target.transform.clone()), style);
                }
            } else {
                self.active.remove(&(seq, 2));
            }
            // box-shadow
            if style.transition_box_shadow {
                if prev.box_shadows != target.box_shadows {
                    let from = match self.layer(seq, 3, now) {
                        Some(TransitionValue::Shadows(v)) => v,
                        _ => prev.box_shadows.clone(),
                    };
                    self.start(seq, 3, TransitionValue::Shadows(from),
                               TransitionValue::Shadows(target.box_shadows.clone()), style);
                }
            } else {
                self.active.remove(&(seq, 3));
            }
        }
        self.targets.insert(seq, target);

        // Apply the running fades for this element, retiring finished ones.
        let mut finished = Vec::new();
        let mut overrides: Vec<(u8, TransitionValue)> = Vec::new();
        for ((active_seq, property), fade) in self.active.iter() {
            if *active_seq != seq {
                continue;
            }
            let elapsed = now
                .saturating_duration_since(fade.start)
                .as_secs_f32()
                - fade.delay_s;
            let raw = if fade.duration_s <= 0.0 {
                1.0
            } else {
                (elapsed.max(0.0) / fade.duration_s).min(1.0)
            };
            if raw >= 1.0 {
                overrides.push((*property, fade.to.clone()));
                finished.push((*active_seq, *property));
            } else {
                overrides.push((
                    *property,
                    interpolate_value(&fade.from, &fade.to, fade.timing.clone().ease(raw)),
                ));
            }
        }
        for (property, value) in overrides {
            match value {
                TransitionValue::Background(color) => style.background_color = color,
                TransitionValue::Color(color) => style.color = color,
                TransitionValue::Transform(transform) => style.transform = transform,
                TransitionValue::Shadows(shadows) => style.box_shadows = shadows,
            }
            let _ = property;
        }
        for key in finished {
            self.active.remove(&key);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ElementRect {
    pub seq: i32,
    pub rect: Rect,
    pub z_index: i32,
    pub hit_test: bool,
    /// Viewport-positioned (position: fixed) boxes are not shifted by the
    /// document scroll when hit-testing (:hover).
    pub is_fixed: bool,
}

pub struct LayoutOutput {
    pub display_list: DisplayList,
    pub element_rects: Vec<ElementRect>,
    pub link_regions: Vec<LinkHitRegion>,
    /// css-scroll-snap-1: the document-space snap points (px), collected
    /// from the scroll-snap-align elements.
    pub snap_points: Vec<i32>,
    pub snap_points_mandatory: Vec<i32>,
    /// css-scroll-snap-1: the scrollport's snap padding-top (the html
    /// scroller's scroll-padding-top).
    pub scroll_padding_top_px: Option<i32>,
    /// css-scroll-snap-1: scroll-snap-type: none (the container opts out).
    pub scroll_snap_type_none: bool,
    /// css-scroll-anchoring-1: the anchoring exclusion ranges.
    pub scroll_anchor_exclusions: Vec<(i32, i32)>,
    /// css-contain-3: the query containers' registry.
    pub container_registry: Vec<(String, i32, i32)>,
    pub anchor_registry: Vec<(String, i32)>,
    pub document_height_px: i32,
    pub canvas_background_color: Option<crate::geom::Color>,
    /// Page-space (unscrolled, CSS px) rects of the painted `<canvas>`
    /// elements, in document order (same ordering the JS bridge uses).
    pub canvas_rects: Vec<Rect>,
    /// Painted range inputs for the host's pointer handling.
    pub range_inputs: Vec<RangeInputHit>,
    /// For each canvas index, the display-list command that paints its latest
    /// frame, so the host can swap a refreshed frame without a full relayout.
    /// `usize::MAX` when the canvas had no frame at layout time.
    pub canvas_image_commands: Vec<usize>,
    /// True when any painted element carries a CSS animation: the host must
    /// relayout (and repaint) every frame to advance the timeline.
    pub css_animations_active: bool,
    /// Play-state transitions observed during this layout (element key →
    /// event); the host folds them into its clock map.
    pub animation_clock_events: Vec<(String, AnimationClockEvent)>,
}

/// An empty fade map for callers without running fades (tests).
pub fn empty_opacity_fades() -> &'static HashMap<String, crate::browser::OpacityFade> {
    static EMPTY: std::sync::OnceLock<HashMap<String, crate::browser::OpacityFade>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

pub fn empty_bg_color_fades() -> &'static HashMap<String, crate::browser::ColorFade> {
    static EMPTY: std::sync::OnceLock<HashMap<String, crate::browser::ColorFade>> =
        std::sync::OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

/// One element's frozen animation clock. While `paused` the element's
/// animation phase is pinned to `frozen_ms`; `paused_total_ms` accumulates
/// every paused span so a resume continues from the frozen phase instead of
/// jumping to the live clock.
#[derive(Clone, Copy, Debug)]
pub struct ElementClock {
    pub paused: bool,
    pub frozen_ms: f32,
    pub paused_total_ms: f32,
}

impl Default for ElementClock {
    fn default() -> Self {
        ElementClock { paused: false, frozen_ms: 0.0, paused_total_ms: 0.0 }
    }
}

/// An empty clock map for callers without paused animations (tests).
pub fn empty_animation_clocks() -> &'static HashMap<String, ElementClock> {
    static EMPTY: std::sync::OnceLock<HashMap<String, ElementClock>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

/// A play-state transition the engine observed while laying out; the host
/// folds these into its clock map.
#[derive(Clone, Copy, Debug)]
pub enum AnimationClockEvent {
    /// The element entered `animation-play-state: paused`: pin its phase at
    /// this clock value.
    Pause { frozen_ms: f32 },
    /// The element resumed: subsequent phases continue from
    /// `live - paused_total_ms`.
    Resume { paused_total_ms: f32 },
}

/// A painted `input[type=range]`: page-space geometry plus its slider
/// parameters, so the host can hit-test drags and drive the value.
#[derive(Clone, Debug)]
pub struct RangeInputHit {
    /// The element fade key (tag#id.class) — stable across JS snapshots.
    pub key: String,
    /// Content box in page-space CSS px (unscrolled).
    pub rect: Rect,
    pub min: f32,
    pub max: f32,
    pub value: f32,
}


fn element_sequence_map(document: &Document) -> HashMap<usize, i32> {
    fn walk(element: &Element, next: &mut i32, out: &mut HashMap<usize, i32>) {
        // cssom-view-1: the seq space must match the bridge's DOM (the
        // JSON snapshot never carries the layout-internal __pseudo
        // elements), so pseudo elements neither take a number nor walk.
        if element.name == "__pseudo" {
            return;
        }
        out.insert(element as *const Element as usize, *next);
        *next += 1;
        for child in &element.children {
            match child {
                Node::Element(child) => walk(child, next, out),
                Node::Text(_) => *next += 1,
            }
        }
    }
    let mut out = HashMap::new();
    let mut next = 1;
    walk(&document.root, &mut next, &mut out);
    out
}

/// css2.1 Appendix E: the positioned-element runs (fixed/absolute)
/// paint after the in-flow content of their stacking context. The
/// layout emits them in DOM order; this reorders the finished display
/// list once: non-positioned commands keep their order in front, and
/// the positioned spans follow in their original relative order.
fn reorder_positioned_tail(
    list: &mut crate::render::DisplayList,
    spans: Vec<(usize, usize, i32)>,
    canvas_image_commands: &mut Vec<usize>,
) {
    if spans.is_empty() {
        return;
    }
    if std::env::var_os("OAB_CSS_DEBUG").is_some() {
        eprintln!(
            "[reorder] spans={:?}\ntotal={}",
            spans,
            list.commands.len()
        );
    }
    let total = list.commands.len();
    // css2.1 appendix E / css-position-3 section 8: the positioned runs
    // paint in ascending z-index (stable = tree order within a level). A
    // nested run rides inside its ancestor's run (one stacking context) —
    // merge by start first, then order the merged runs by (z, start).
    let mut spans = spans;
    spans.sort_by_key(|&(a, _, _)| a);
    // Only OVERLAPPING runs merge (a nested run rides its ancestor's
    // stacking context). Merely ADJACENT runs stay separate — two
    // siblings at z 0 and z 2 must sort independently (an adjacency
    // merge would paint the z-0 sibling's subtree after the z-2 one).
    let mut merged: Vec<(usize, usize, i32)> = Vec::new();
    for (a, b, z) in spans {
        match merged.last_mut() {
            Some((_, last_end, _)) if a < *last_end => {
                if b > *last_end {
                    *last_end = b;
                }
            }
            _ => merged.push((a, b, z)),
        }
    }
    let mut in_span = vec![false; total];
    let mut span_of = vec![usize::MAX; total];
    for (si, (a, b, _)) in merged.iter().enumerate() {
        for idx in *a..*b {
            in_span[idx] = true;
            span_of[idx] = si;
        }
    }
    let commands = std::mem::take(&mut list.commands);
    // The old->new mapping for the canvas index remapping.
    let mut old_to_new: Vec<usize> = vec![usize::MAX; total];
    let mut head_commands: Vec<crate::render::DisplayCommand> = Vec::with_capacity(total);
    let mut span_commands: Vec<Vec<crate::render::DisplayCommand>> =
        (0..merged.len()).map(|_| Vec::new()).collect();
    for (idx, cmd) in commands.into_iter().enumerate() {
        if in_span[idx] {
            span_commands[span_of[idx]].push(cmd);
        } else {
            old_to_new[idx] = head_commands.len();
            head_commands.push(cmd);
        }
    }
    // The tail assembles in (z, start) order.
    let mut order: Vec<usize> = (0..merged.len()).collect();
    order.sort_by_key(|&si| (merged[si].2, merged[si].0));
    for si in order {
        let (a, _, _) = merged[si];
        for (k, cmd) in span_commands[si].drain(..).enumerate() {
            old_to_new[a + k] = head_commands.len();
            head_commands.push(cmd);
        }
    }
    // Remap the canvas command indices (the sentinel preserved).
    for c in canvas_image_commands.iter_mut() {
        if *c != usize::MAX && *c < old_to_new.len() && old_to_new[*c] != usize::MAX {
            *c = old_to_new[*c];
        }
    }
    list.commands = head_commands;
}

pub fn layout_document(
    document: &Document,
    styles: &StyleComputer,
    measurer: &dyn TextMeasurer,
    viewport: Viewport,
    resources: &dyn ResourceLoader,
    style_cache: &mut StyleCache,
    opacity_fades: &HashMap<String, crate::browser::OpacityFade>,
    bg_color_fades: &HashMap<String, crate::browser::ColorFade>,
    animation_clocks: &HashMap<String, ElementClock>,
    scroll_progress: f32,
    transitions: &RefCell<TransitionState>,
) -> Result<LayoutOutput, String> {
    let mut engine = LayoutEngine {
        styles,
        measurer,
        element_sequence: element_sequence_map(document),
        viewport,
        resources,
        image_cache: HashMap::new(),
        list: DisplayList::default(),
        element_rects: Vec::new(),
        link_regions: Vec::new(),
        positioned_containing_blocks: Vec::new(),
        fixed_depth: 0,
        counter_values: std::collections::HashMap::new(),
        canvas_background_color: None,
        canvas_rects: Vec::new(),
        range_inputs: Vec::new(),
        canvas_image_commands: Vec::new(),
        saw_animation: false,
        style_cache,
        opacity_fades,
        bg_color_fades,
        animation_clocks,
        transitions,
        clock_events: Vec::new(),
            pending_marker: None,
            snap_points: Vec::new(),
        snap_points_mandatory: Vec::new(),
            scroll_padding_top_px: None,
            scroll_snap_type_none: false,
            scroll_anchor_exclusions: Vec::new(),
            container_registry: Vec::new(),
        scroll_progress,
        anchor_registry: Vec::new(),
        view_geometry: std::collections::HashMap::new(),
        shadow_patch_indices: Vec::new(),
        bg_group_patch_indices: Vec::new(),
        root_element_key: 0,
        quote_depth: std::cell::Cell::new(0),
        positioned_spans: Vec::new(),
        inline_layer_pause: 0,
        inline_layer_buffers: Vec::new(),
        border_splices: Vec::new(),
    };
    let document_height_px = engine.layout_document(document)?;
    // css2.1 appendix E: splice each recorded border command range back
    // to before its subtree (the spans and canvas indices are final here).
    // The root boundary: the inline runs that reached here replay above
    // every block background and float of the root stacking context.
    for deferred in std::mem::take(&mut engine.inline_layer_buffers) {
        let replay_offset = engine.list.commands.len();
        for (p, s, e) in engine.border_splices
            [deferred.border_splice_base..deferred.border_splice_end]
            .iter_mut()
        {
            *p += replay_offset;
            *s += replay_offset;
            *e += replay_offset;
        }
        for c in engine.canvas_image_commands
            [deferred.canvas_base..deferred.canvas_end]
            .iter_mut()
        {
            *c += replay_offset;
        }
        engine.list.commands.extend(deferred.commands);
        engine.link_regions.extend(deferred.links);
    }
    apply_border_splices(
        &mut engine.list,
        &mut engine.positioned_spans,
        &mut engine.canvas_image_commands,
        &mut engine.border_splices,
        &mut engine.shadow_patch_indices,
        &mut engine.bg_group_patch_indices,
    );
    // css2.1 Appendix E: the positioned-element runs paint after
    // the in-flow content of their stacking context — reorder the
    // display list once at the end of layout.
    reorder_positioned_tail(
        &mut engine.list,
        std::mem::take(&mut engine.positioned_spans),
        &mut engine.canvas_image_commands,
    );
    Ok(LayoutOutput {
        display_list: engine.list,
        element_rects: engine.element_rects,
        link_regions: engine.link_regions,
        snap_points: engine.snap_points,
        snap_points_mandatory: engine.snap_points_mandatory,
        scroll_padding_top_px: engine.scroll_padding_top_px,
        scroll_snap_type_none: engine.scroll_snap_type_none,
        scroll_anchor_exclusions: engine.scroll_anchor_exclusions,
        container_registry: engine.container_registry,
        anchor_registry: engine.anchor_registry,
        document_height_px,
        canvas_background_color: engine.canvas_background_color,
        canvas_rects: engine.canvas_rects,
        range_inputs: engine.range_inputs,
        canvas_image_commands: engine.canvas_image_commands,
        css_animations_active: engine.saw_animation,
        animation_clock_events: engine.clock_events,
    })
}

/// Monotonic animation clock (ms since the first animated layout).
/// The global animation clock (ms since process start), for UA-drawn
/// animations such as <progress> without a value attribute.
pub(crate) fn anim_epoch_pub() -> f32 {
    anim_epoch_ms()
}

fn anim_epoch_ms() -> f32 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t0 = EPOCH.get_or_init(std::time::Instant::now);
    t0.elapsed().as_secs_f32() * 1000.0
}


pub(crate) struct LayoutEngine<'a> {
    styles: &'a StyleComputer,
    measurer: &'a dyn TextMeasurer,
    viewport: Viewport,
    resources: &'a dyn ResourceLoader,
    image_cache: HashMap<String, Arc<Argb32Image>>,
    list: DisplayList,
    element_rects: Vec<ElementRect>,
    element_sequence: HashMap<usize, i32>,
    link_regions: Vec<LinkHitRegion>,
    positioned_containing_blocks: Vec<Rect>,
    fixed_depth: usize,
    /// css-counter-styles-3: the layout-time counter values (document
    /// order; reset sets, increment adds).
    counter_values: std::collections::HashMap<String, i32>,
    canvas_background_color: Option<crate::geom::Color>,
    canvas_rects: Vec<Rect>,
    range_inputs: Vec<RangeInputHit>,
    canvas_image_commands: Vec<usize>,
    saw_animation: bool,
    /// Borrowed from the host: running opacity fades keyed by the
    /// document-order index (stable across tree revisions).
    opacity_fades: &'a HashMap<String, crate::browser::OpacityFade>,
    /// css-transitions-1: running background-color fades (same keying).
    bg_color_fades: &'a HashMap<String, crate::browser::ColorFade>,
    /// Borrowed from the host; keyed by the element pointer address.
    style_cache: &'a mut StyleCache,
    /// Shadow-layer command indices awaiting the final box height.
    shadow_patch_indices: Vec<usize>,
    /// The background commands (the colour band under an image layer) that
    /// still carry the placeholder height and get patched together with the
    /// main background command.
    bg_group_patch_indices: Vec<usize>,
    /// Host-owned animation clocks, keyed by element (read-only here; the
    /// engine reports transitions via `clock_events`).
    animation_clocks: &'a HashMap<String, ElementClock>,
    /// css-transitions-1: running color/transform/box-shadow transitions,
    /// shared with the host so their progress drives redraws.
    transitions: &'a RefCell<TransitionState>,
    /// Play-state transitions observed during this layout pass.
    clock_events: Vec<(String, AnimationClockEvent)>,
    /// The list marker text staged by the flow loop for the next block box
    /// (css-lists-3 sections 3.2/3.4).
    pending_marker: Option<String>,
    /// css-scroll-snap-1: the document-space snap points (px).
    snap_points: Vec<i32>,
    snap_points_mandatory: Vec<i32>,
    /// css-scroll-anchoring-1: the overflow-anchor: none elements' document
    /// (y, height) ranges (the anchoring exclusions).
    scroll_anchor_exclusions: Vec<(i32, i32)>,
    /// css-contain-3: the query containers' (name, width, height) — the
    /// @container evaluation's registry (the follow-up reads it).
    container_registry: Vec<(String, i32, i32)>,
    /// css-scroll-snap-1: the scrollport's snap padding-top (the html
    /// scroller's scroll-padding-top).
    scroll_padding_top_px: Option<i32>,
    scroll_snap_type_none: bool,
    /// css-scroll-driven-1: the page's scroll progress 0..1 (the scroll()
    /// timeline's driver; set by the browser per relayout).
    pub scroll_progress: f32,
    /// css-anchor-position-1: the anchor registry (the anchor name → the
    /// element's document y, collected at layout).
    pub anchor_registry: Vec<(String, i32)>,
    /// css-scroll-driven-1: the elements' geometry for the view()
    /// timeline (the fade key → the document y/height).
    pub view_geometry: std::collections::HashMap<String, (i32, i32)>,
    /// css2.1 section 8.3.1: the root element's key — its box's margins
    /// never collapse ("margins of the root element's box do not collapse").
    root_element_key: usize,
    /// css2.1 section 12.3: the document-order quote nesting depth for
    /// open-quote/close-quote resolution.
    quote_depth: std::cell::Cell<i32>,
    /// css2.1 Appendix E: the (start, end) command-index spans of
    /// positioned-element runs (fixed/absolute), recorded by
    /// layout_positioned_box and reordered to the DL tail at the
    /// end of layout_document (stacking order: positioned elements
    /// paint after in-flow content).
    positioned_spans: Vec<(usize, usize, i32)>,
    /// Nonzero while laying out a subtree whose commands must NOT join
    /// the container's buffered inline layer (float subtrees paint
    /// atomically with their own run).
    inline_layer_pause: usize,
    /// The inline runs handed up by non-boundary descendants (css2.1
    /// appendix E step 5): they replay at the nearest stacking-context
    /// boundary (positioned run, float, opacity/transform group, relative
    /// span) or at the root, above every block background and float.
    inline_layer_buffers: Vec<DeferredFloatPaint>,
    /// css2.1 appendix E: (insert_pos, border_start, border_end) command
    /// ranges to splice before their subtree at the end of layout.
    border_splices: Vec<(usize, usize, usize)>,
}

/// Applies the recorded border splices (css2.1 appendix E): each border
/// command range moves to its insert position; all recorded indices
/// (spans, canvas images, patch targets) are shifted consistently.
/// One buffered command run (a float subtree or an inline run) laid out
/// against a swapped-out command list: the commands replay after the
/// container's block backgrounds. The border_splices/canvas ranges index
/// the engine-wide vecs and hold BUFFER-relative command indices that
/// shift by the replay offset.
struct DeferredFloatPaint {
    commands: Vec<DisplayCommand>,
    links: Vec<LinkHitRegion>,
    /// The border_splices range recorded against this buffered
    /// list: [base..end) shift by the replay offset.
    border_splice_base: usize,
    border_splice_end: usize,
    /// The canvas_image_commands range recorded against this
    /// buffered list (buffer-relative indices; shifted at replay).
    canvas_base: usize,
    canvas_end: usize,
}

fn apply_border_splices(
    list: &mut crate::render::DisplayList,
    positioned_spans: &mut Vec<(usize, usize, i32)>,
    canvas_image_commands: &mut Vec<usize>,
    border_splices: &mut Vec<(usize, usize, usize)>,
    shadow_patch_indices: &mut Vec<usize>,
    bg_group_patch_indices: &mut Vec<usize>,
) {
    // Later insert positions first: shifting them does not disturb the
    // earlier ranges' indices.
    border_splices.sort_by(|x, y| y.0.cmp(&x.0));
    let diag = std::env::var_os("OAB_CSS_DEBUG").is_some();
    if diag {
        let mut lines = String::new();
        for &(insert_pos, border_start, border_end) in border_splices.iter() {
            lines.push_str(&format!(
                "apply p={} s={} e={} len={}\n",
                insert_pos,
                border_start,
                border_end,
                list.commands.len()
            ));
        }
        let _ = std::fs::write("D:/browser/bsplice_apply.txt", &lines);
    }
    for &(insert_pos, border_start, border_end) in border_splices.iter() {
        let n = border_end - border_start;
        if n == 0 || insert_pos >= border_start {
            continue;
        }
        // A command index inside the moved border range rides along with
        // it: new = insert_pos + (idx - border_start). A range END is
        // exclusive: an end exactly at border_start excludes the border,
        // so it shifts with the pre-border tail instead of riding.
        let shift_start = |idx: &mut usize| {
            if *idx >= border_start && *idx < border_end {
                *idx = insert_pos + (*idx - border_start);
            } else if *idx >= insert_pos && *idx < border_start {
                *idx += n;
            }
        };
        let shift_end = |idx: &mut usize| {
            if *idx > border_start && *idx < border_end {
                *idx = insert_pos + (*idx - border_start);
            } else if *idx >= insert_pos && *idx <= border_start {
                *idx += n;
            }
        };
        for (a, b, _) in positioned_spans.iter_mut() {
            shift_start(a);
            shift_end(b);
        }

        for c in canvas_image_commands.iter_mut() {
            if *c != usize::MAX {
                shift_start(c);
            }
        }
        for c in shadow_patch_indices.iter_mut() {
            shift_start(c);
        }
        for c in bg_group_patch_indices.iter_mut() {
            shift_start(c);
        }
        let cmds = &mut list.commands;
        let border: Vec<_> = cmds.drain(border_start..border_end).collect();
        let tail: Vec<_> = cmds.split_off(insert_pos);
        cmds.extend(border);
        cmds.extend(tail);
    }
}

impl LayoutEngine<'_> {
    fn current_positioned_containing_block(&self) -> Rect {
        self.positioned_containing_blocks
            .last()
            .copied()
            .unwrap_or(Rect {
                x: 0,
                y: 0,
                width: self.viewport.width_px.max(0),
                height: self.viewport.height_px.max(0),
            })
    }

    fn push_positioned_containing_block(&mut self, border_box: Rect, border: Edges) {
        let height = if border_box.height > 0 {
            border_box.height
        } else {
            self.viewport.height_px.max(0)
        };
        let padding_box = Rect {
            height,
            ..border_box
        }
        .inset(border);
        self.positioned_containing_blocks.push(padding_box);
    }

    fn load_image(&mut self, src: &str) -> Result<Option<Arc<Argb32Image>>, String> {
        let src = src.trim();
        if src.is_empty() {
            return Ok(None);
        }
        if let Some(existing) = self.image_cache.get(src) {
            return Ok(Some(existing.clone()));
        }

        let Some(bytes) = self.resources.load_bytes(src)? else {
            if std::env::var_os("OAB_IMG_DIAG").is_some() {
                eprintln!("[imgdiag] load_bytes NONE for {}", &src[..src.len().min(60)]);
            }
            return Ok(None);
        };
        let decoded = match crate::image::decode_image(bytes.as_ref()) {
            Ok(image) => image,
            Err(e) => {
                if std::env::var_os("OAB_IMG_DIAG").is_some() {
                    eprintln!("[imgdiag] decode ERR {:?} bytes={}", e, bytes.len());
                }
                return Ok(None);
            }
        };

        let image = Arc::new(decoded);
        self.image_cache.insert(src.to_owned(), image.clone());
        Ok(Some(image))
    }

    fn layout_document(&mut self, document: &Document) -> Result<i32, String> {
        let root = document.render_root();
        let mut root_style = ComputedStyle::root_defaults();
        // The document language drives the text backend's font fallback: a
        // Chinese page must not resolve its CJK glyphs through an English
        // fallback (different font, different metrics, different baseline).
        root_style.locale = document
            .find_first_element_by_name("html")
            .and_then(|html| html.attributes.get("lang"))
            .map(crate::style::TextLocale::from_lang)
            .unwrap_or(crate::style::TextLocale::EnUs);
        let mut ancestors = Vec::new();

        let style = self.styles.compute_style_in_viewport(
            root,
            &root_style,
            &ancestors,
            self.viewport.width_px,
            self.viewport.height_px,
        );
        let body_style = if root.name == "html" {
            document
                .find_first_element_by_name("body")
                .map(|body| {
                    let body_ancestors = vec![root];
                    self.styles.compute_style_in_viewport(
                        body,
                        &style,
                        &body_ancestors,
                        self.viewport.width_px,
                        self.viewport.height_px,
                    )
                })
                .unwrap_or_else(|| style.clone())
        } else {
            style.clone()
        };

        let rect = Rect {
            x: 0,
            y: 0,
            width: self.viewport.width_px.max(0),
            height: self.viewport.height_px.max(0),
        };
        self.positioned_containing_blocks.clear();
        self.positioned_containing_blocks.push(rect);
        self.canvas_background_color = resolve_canvas_background(
            document,
            self.styles,
            &root_style,
            &body_style,
            self.viewport.width_px,
            self.viewport.height_px,
        );
        self.root_element_key = root as *const Element as usize;
        let mut cursor_y = rect.y;
        let mut root_bottom_margin = 0i32;
        self.layout_block_box(
            root,
            &style,
            &root_style,
            &mut ancestors,
            rect,
            &mut cursor_y,
            true,
            None,
            &mut root_bottom_margin,
        )?;
        // css-overflow-3 section 2.2: the scrollable overflow region
        // includes the last box's margin edge — the bottom margin that
        // collapsed through the body/html boundary extends the scrollable
        // area (the acid2's 100em bottom margin keeps the #top anchor
        // reachable).
        Ok(cursor_y
            .saturating_add(root_bottom_margin)
            .max(self.viewport.height_px)
            .max(0))
    }

    fn record_element_rect(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        rect: Rect,
        hit_test: bool,
    ) {
        let key = element as *const Element as usize;
        let Some(&seq) = self.element_sequence.get(&key) else {
            return;
        };
        self.element_rects.push(ElementRect {
            seq,
            rect,
            z_index: style.z_index,
            hit_test: hit_test && !style.pointer_events_none,
            is_fixed: self.fixed_depth > 0
                || style.position == crate::style::Position::Fixed,
        });
    }

    fn layout_block_box<'doc>(
        &mut self,
        element: &'doc Element,
        style: &ComputedStyle,
        parent_style: &ComputedStyle,
        ancestors: &mut Vec<&'doc Element>,
        containing: Rect,
        cursor_y: &mut i32,
        paint: bool,
        flow_override: Option<Rect>,
        bottom_margin_out: &mut i32,
    ) -> Result<(), String> {
        if std::env::var_os("OAB_CSS_DEBUG").is_some()
            && element.attributes.classes.iter().any(|c| c == "scene-wrap")
        {
            std::eprintln!(
                "[scene-wrap] ovf={:?} w_px={:?} aspect={:?} pos={:?} disp={:?}",
                style.overflow_hidden,
                style.width_px,
                style.aspect_ratio,
                style.position,
                style.display
            );
        }
        if style.display == Display::None {
            return Ok(());
        }

        let mut paint = paint && style.visibility == Visibility::Visible;
        if paint && style.opacity == 0 {
            paint = false;
        }
        // css-position-3 section 8 / css2.1 appendix E: a relatively
        // positioned box paints in the positioned-descendants layer, after
        // the in-flow content of its stacking context. The box is laid out
        // in flow (its siblings never move), so its command span is
        // recorded here for the end-of-layout stacking reorder — the same
        // treatment layout_positioned_box gives absolute/fixed boxes.
        // The z-index itself sorts inside each parent's deferred-positioned
        // pass; relative siblings join the tail in tree order.
        let relative_span_start = if paint && style.position == Position::Relative {
            Some(self.list.commands.len())
        } else {
            None
        };
        let opacity = style.opacity;
        let needs_opacity_group = paint && opacity < 255;
        if needs_opacity_group {
            self.list
                .commands
                .push(DisplayCommand::PushOpacity(opacity));
        }
        let margin = style.resolved_margin(containing.width);
        let margin_auto = style.margin_auto;
        // css2.1 section 8.5.4: a side whose border-style is none/hidden has
        // zero USED width — the layout reserves no space for it (the acid2's
        // `span { border: solid 1em transparent; border-style: none solid }`
        // must not reserve the phantom top/bottom bands).
        let border = style.effective_border_width();
        let padding = style.resolve_edges_with_font(&style.padding, containing.width);

        let replaced_size = if inline::is_replaced_element(element) {
            Some(inline::measure_replaced_element_outer_size(
                element,
                style,
                containing.width,
            )?)
        } else {
            None
        };

        let margin_left_px = if margin_auto.left { 0 } else { margin.left };
        let margin_right_px = if margin_auto.right { 0 } else { margin.right };

        let available_width = containing
            .width
            .saturating_sub(margin_left_px.saturating_add(margin_right_px))
            .max(0);
        let used_width = if let Some(size) = replaced_size {
            size.width
                .saturating_sub(margin.left.saturating_add(margin.right))
                .max(0)
        } else {
            let mut width =
                self.resolve_used_width(element, style, available_width, ancestors)?;

            if let Some(min_width) = style
                .min_width_px
                .map(|width| width.resolve_px(available_width))
            {
                width = width.max(min_width);
            }
            if let Some(max_width) = style
                .max_width_px
                .map(|width| style.resolve_with_font(width, containing.width))
            {
                width = width.min(max_width);
            }
            width.max(0)
        };

        let mut x = containing.x.saturating_add(margin_left_px);
        let y = cursor_y.saturating_add(margin.top);

        if margin_auto.left || margin_auto.right {
            x = apply_auto_margin_alignment(margin_auto, containing, x, used_width, margin);
        } else {
            x = apply_block_alignment(parent_style.text_align, containing, x, used_width, margin);
        }

        // CSS transform translate(): shifts the paint origin without affecting
        // the flow position of siblings. Y percentages resolve against this
        // element's own measured height when present.
        let needs_own_height = style.animation.is_some()
            || Self::translate_y_percent(style)
            || Self::has_paint_transform(style);
        let (paint_dx, paint_dy, height_hint) = {
            let height_hint = if needs_own_height {
                flex::measure_element_border_height(
                    self,
                    style,
                    ancestors,
                    element,
                    used_width,
                    containing.height,
                    containing.width,
                )
                .unwrap_or(containing.height)
            } else {
                containing.height
            };
            // An animated element resolves its CURRENT frame's translate at
            // layout: the shift is baked into the box (and every child,
            // SVG content included, follows it), while only the paint-time
            // functions compose into the matrix. Baking nothing while the
            // matrix carries the same translate double-applies it (the
            // rider's SVG painted a full -50% off), and the reverse drops
            // the frame's translateY (no bob at all).
            let (dx, dy) = if style.animation.is_some() {
                let transform = self.effective_transform(Some(element), style);
                Self::resolve_translate_offset(&transform, used_width, height_hint)
            } else if Self::has_paint_transform(style) {
                // With paint-time functions the whole list (translate
                // included) composes into the paint matrix; a layout shift
                // here would double-apply the leading translate.
                (0, 0)
            } else {
                Self::resolve_translate_offset(&style.transform, used_width, height_hint)
            };
            (dx, dy, height_hint)
        };

        // css2.1 section 9.4.3: a relatively positioned box keeps its
        // normal-flow place (the siblings never move) and then shifts by the
        // specified offsets. 'top' moves the box down; a negative 'bottom'
        // moves it down too ('bottom: -1em' = 'top: 1em'). When both are set
        // 'top' wins and 'left' wins over 'right'. The shift rides the same
        // paint-origin offsets the transform translate uses: the cursor below
        // still advances from the unshifted flow y, so the box keeps its
        // in-flow footprint.
        let (rel_dx, rel_dy) = if style.position == Position::Relative {
            let dy = if let Some(top) = style.top_px {
                style.resolve_with_font(top, containing.height)
            } else {
                style
                    .bottom_px
                    .map(|b| 0i32.saturating_sub(style.resolve_with_font(b, containing.height)))
                    .unwrap_or(0)
            };
            let dx = if let Some(left) = style.left_px {
                style.resolve_with_font(left, containing.width)
            } else {
                style
                    .right_px
                    .map(|r| 0i32.saturating_sub(style.resolve_with_font(r, containing.width)))
                    .unwrap_or(0)
            };
            (dx, dy)
        } else {
            (0, 0)
        };

                if std::env::var_os("OAB_CSS_DEBUG").is_some()
            && !element.attributes.classes.is_empty()
        {
            std::eprintln!(
                "[block-el] classes={:?} ovf={} disp={:?} pos={:?}",
                element.attributes.classes,
                style.overflow_hidden,
                style.display,
                style.position
            );
        }
let border_box = Rect {
            x: x.saturating_add(paint_dx).saturating_add(rel_dx),
            y: y.saturating_add(paint_dy).saturating_add(rel_dy),
            width: used_width,
            height: 0,
        };
        let mut content_box = border_box.inset(add_edges(border, padding));
        // A definite height makes the content box definite too; percentage
        // heights of children resolve against this value.
        if let Some(h) = style.height_px {
            // css-sizing-3 section 4.2: with box-sizing:border-box the
            // definite height covers padding + border too - the content
            // box subtracts them (the width path at resolve_used_width
            // already does this).
            if style.box_sizing == crate::style::BoxSizing::BorderBox {
                let insets = add_edges(border, padding);
                content_box.height = h
                    .saturating_sub(insets.top)
                    .saturating_sub(insets.bottom)
                    .max(0);
            } else {
                content_box.height = h.max(0);
            }
        } else if style.height_keyword == Some(crate::style::SizeKeyword::Stretch) {
            // css-sizing-3 section 4.2: the margin box fills the containing
            // block; the inner height subtracts the own margins, borders and
            // padding (auto margins resolve to zero).
            let insets = add_edges(border, padding);
            let inner = containing
                .height
                .saturating_sub(margin.top)
                .saturating_sub(margin.bottom)
                .saturating_sub(insets.top)
                .saturating_sub(insets.bottom)
                .max(0);
            content_box.height = inner;
        }
        // A definite min-height stretches the content box for the children:
        // a flex container with min-height must centre its items in the
        // stretched height (the border_height max() below runs too late for
        // the child layout, which happens here).
        if let Some(min_height) = style.min_height_px {
            let min_border = style.resolve_with_font(min_height, containing.height).max(0);
            let insets = add_edges(border, padding);
            let min_content = min_border
                .saturating_sub(insets.top.saturating_add(insets.bottom))
                .max(0);
            content_box.height = content_box.height.max(min_content);
        }
        // A definite percentage height (of a definite containing chain)
        // makes the content box definite too: the children's own percent
        // heights resolve against it, and the flow below only grows it.
        if let Some(pct) = style.height_percent {
            let resolved = ((containing.height.max(0) as f32) * (pct / 100.0)).round() as i32;
            let insets = add_edges(border, padding);
            let resolved_content = resolved
                .saturating_sub(insets.top.saturating_add(insets.bottom))
                .max(0);
            content_box.height = content_box.height.max(resolved_content);
        }
        let mut child_content_box = flow_override
            .map(|flow| constrain_flow_content_box(content_box, flow))
            .unwrap_or(content_box);

        // Paint-time transform (rotate/scale/matrix) about the
        // transform-origin point (default: border-box centre), wrapping the
        // whole subtree's commands. An active CSS animation replaces the
        // static transform list with its current interpolated frame.
        let animated = style.animation.is_some();
        let paint_matrix = if paint {
            let (ox_rel, oy_rel) = style.transform_origin;
            // The reference box for transform-origin: `content-box` (and
            // `fill-box`, which css-box-3 maps to the content box in a CSS
            // box context) offsets from the content box's top-left corner
            // with percentages against its dimensions; the default
            // `border-box` (and stroke-box/view-box) uses the border box.
            let (ref_box_x, ref_box_y, ref_box_w, ref_box_h) =
                match style.transform_box {
                    crate::style::TransformBox::ContentBox
                    | crate::style::TransformBox::FillBox => (
                        content_box.x,
                        content_box.y,
                        content_box.width,
                        content_box.height,
                    ),
                    // The default keeps the historical basis: in the
                    // absolute/fixed path the border box's height is resolved
                    // later, and height_hint carries it here.
                    _ => (border_box.x, border_box.y, used_width, height_hint),
                };
            let ox = ref_box_x as f32 + ox_rel.resolve_px(ref_box_w) as f32;
            let oy = ref_box_y as f32 + oy_rel.resolve_px(ref_box_h) as f32;
            let transform = self.effective_transform(Some(element), style);
            // The animated translate is already baked into the box above:
            // the matrix must not repeat it (double application) --?keep only
            // the paint-time functions.
            let matrix_source: Vec<TransformFn> = if animated {
                transform
                    .iter()
                    .filter(|f| !matches!(f, TransformFn::Translate { .. }))
                    .cloned()
                    .collect()
            } else {
                transform
            };
            Self::compose_paint_matrix(&matrix_source, used_width, height_hint, ox, oy)
        } else {
            None
        };
        // overflow:hidden clips only the element's SUBTREE (children and
        // positioned descendants) to its padding box. The element's own
        // background and borders paint outside the clip --?pushing the clip
        // before them would erase the border bands (the road's top border
        // was exactly what vanished). The clip therefore opens after the
        // background and closes before the border.
        if animated {
            self.saw_animation = true;
        }
        if let Some(m) = paint_matrix {
            self.list
                .commands
                .push(DisplayCommand::PushTransform(m));
        }

        // css2.1 section 11.1.2: 'clip: rect(...)' clips an absolutely
        // positioned element and its content to the given rect (offsets
        // from the border box edges; auto = the respective edge).
        let css_clip_index = if paint && style.clip_rect.is_some() {
            let [top, _right, _bottom, left] = style.clip_rect.unwrap();
            let clip_y = border_box.y + top.unwrap_or(0);
            let clip_x = border_box.x + left.unwrap_or(0);
            // The bottom offset resolves against the border box's bottom,
            // whose height is only known at the end: push a placeholder
            // that spans to the containing block's bottom, patched later.
            let placeholder_height = containing.bottom().saturating_sub(clip_y).max(0);
            self.list
                .commands
                .push(DisplayCommand::PushClipRect(DrawRect {
                    x_px: clip_x,
                    y_px: clip_y,
                    width_px: containing.right().saturating_sub(clip_x).max(0),
                    height_px: placeholder_height,
                    color: crate::geom::Color::BLACK,
                }));
            Some(self.list.commands.len() - 1)
        } else {
            None
        };


        let mut sticky_active = false;
        let mut clip_path_index: Option<usize> = None;
        // css-scroll-snap-1: an element with scroll-snap-align is a snap
        // point (the document-space start edge).
        // css-scroll-anchoring-1: the overflow-anchor: none elements'
        // exclusion ranges (the bottom-follow's gate reads them).
        if style.overflow_anchor_none {
            self.scroll_anchor_exclusions
                .push((border_box.y, border_box.height));
        }
        // css-contain-3: the query containers register their (name, width,
        // height) (the paint-time box; the follow-up's query reads it).
        if let Some(_ct) = style.container_type {
            self.container_registry.push((
                style.container_name.clone().unwrap_or_default(),
                border_box.width,
                border_box.height,
            ));
        }
        if let Some(align) = style.scroll_snap_align {
            // css-scroll-snap-1 section 5: the alignment position — start =
            // the box's start edge (the document y), center = the box's
            // center, end = the box's end edge.
            let align_y = match align {
                crate::style::ScrollSnapAlign::Center => {
                    border_box.y + border_box.height / 2
                }
                crate::style::ScrollSnapAlign::End => {
                    border_box.y + border_box.height
                }
                _ => border_box.y,
            };
            let margin_top = style.scroll_margin_top_px;
            self.snap_points.push(align_y.saturating_add(margin_top));
            // css-scroll-snap-1: the mandatory stop flag rides along.
            if style.scroll_snap_stop_always {
                self.snap_points_mandatory.push(align_y.saturating_add(margin_top));
            }
        }

        // css-anchor-position-1: the anchor-name elements register their
        // border-box origin (the position-anchor consumers resolve against
        // this registry at the follow-up pass).
        if paint && style.position == Position::Static && let Some(name) = &style.anchor_name {
            self.anchor_registry.push((name.clone(), border_box.y));
        }
        // css-scroll-driven-1: the view() timeline reads the element's
        // geometry — record it (the fade key → the document y/height).
        if paint && let Some(anim) = &style.animation {
            if anim.timeline == Some(crate::style::ScrollTimelineKind::View) {
                let key = crate::browser::element_fade_key_pub(element);
                self.view_geometry
                    .insert(key, (border_box.y, border_box.height));
            }
        }

        // css-position-3 section 6: the sticky pinning bracket.
        if paint && style.position == Position::Sticky {
            self.list.commands.push(DisplayCommand::PushSticky {
                element_y: border_box.y,
                element_height: border_box.height.max(1),
                container_y: containing.y,
                container_height: containing.height.max(1),
                top_px: style
                    .top_px
                    .as_ref()
                    .map(|t| t.resolve_px(containing.width))
                    .unwrap_or(0),
            });
            sticky_active = true;
        }
        let background_index = if paint {
            // clip-path clips the element's OWN background and border
            // together with its whole subtree, so it opens before the
            // background and closes after the children --?the mirror image
            // of the overflow clip, which leaves the background and border
            // untouched.
            clip_path_index = self.push_clip_path(border_box, style);
            self.push_background(border_box, style, 0)
        } else {
            None
        };
        // css2.1 appendix E: the box's border paints BEFORE its
        // descendants. The auto-height path resolves the border geometry
        // only after the children, so the border commands are spliced to
        // this position afterwards (the .nose's yellow child must cover
        // its border-bottom band).
        let border_insert_pos = self.list.commands.len();

        // css-overflow-3 section 3: scroll/auto clip just like hidden
        // (the scrollable overflow still clips the painted content).
        let clips_all = style.overflow_hidden || style.overflow_scroll;
        let clip_x = clips_all || style.overflow_x_hidden == Some(true);
        let clip_y = clips_all || style.overflow_y_hidden == Some(true);
        let clip_x = clip_x || style.contain_paint;
        let clip_y = clip_y || style.contain_paint;
        let clip_index = if paint && (clip_x || clip_y) {
            if std::env::var("OAB_TRACE").is_ok() {
                std::eprintln!(
                    "[clipx] name={} clH={} clS={} clP={} clSz={} oH={} oXH={:?} oYH={:?} content={}x{} @ {},{}",
                    element.name,
                    style.contain_layout,
                    style.contain_style,
                    style.contain_paint,
                    style.contain_size,
                    style.overflow_hidden,
                    style.overflow_x_hidden,
                    style.overflow_y_hidden,
                    content_box.width,
                    content_box.height,
                    content_box.x,
                    content_box.y
                );
            }
            self.list
                .commands
                .push(DisplayCommand::PushClipRect(DrawRect {
                    x_px: content_box.x,
                    y_px: content_box.y,
                    width_px: if clip_x {
                        content_box.width
                    } else {
                        1_000_000
                    },
                    height_px: if clip_y {
                        content_box.height
                    } else {
                        1_000_000
                    },
                    color: crate::geom::Color::BLACK,
                }));
            // The clip carries the placeholder height (the element height
            // resolves later): register it for the set_background_height
            Some(self.list.commands.len() - 1)
        } else {
            None
        };

        // The list marker (css-lists-3 sections 3.2/3.4/3.5): measured now so
        // the inside position shifts the content box before the children; the
        // draw happens after them.
        let mut marker_draw: Option<(String, i32, i32)> = None;
        if paint && element.name == "li" {
            if let Some(marker) = self.pending_marker.take() {
                let text_style = self.text_style_for(style);
                let marker_w =
                    self.measurer.text_width_px(&marker, text_style).unwrap_or(0);
                let gap = 8i32;
                if style.list_style_position == crate::style::ListStylePosition::Inside {
                    marker_draw = Some((marker, child_content_box.x, child_content_box.y));
                    child_content_box.x += marker_w + gap;
                    child_content_box.width =
                        child_content_box.width.saturating_sub(marker_w + gap);
                } else {
                    let marker_x = (child_content_box.x - gap - marker_w).max(0);
                    marker_draw = Some((marker, marker_x, child_content_box.y));
                }
            }
        }
        let mut deferred_positioned: Vec<(&Element, ComputedStyle)> = Vec::new();
        let mut flow_trailing = 0i32;
        let content_height = if let Some(size) = replaced_size {
            let border_height = size
                .height
                .saturating_sub(margin.top.saturating_add(margin.bottom))
                .max(0);
            border_height
                .saturating_sub(
                    border
                        .top
                        .saturating_add(padding.top)
                        .saturating_add(padding.bottom)
                        .saturating_add(border.bottom),
                )
                .max(0)
        } else {
            let mut pushed_positioning = false;
            if style.position != Position::Static {
                self.push_positioned_containing_block(border_box, border);
                pushed_positioning = true;
            }
            // css-will-change-1 section 2: will-change: transform makes the
            // element a containing block for absolutely positioned (and
            // fixed) descendants, exactly like a non-static position.
            if !pushed_positioning
                && style
                    .will_change
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case("transform"))
            {
                self.push_positioned_containing_block(border_box, border);
                pushed_positioning = true;
            }
            ancestors.push(element);
            let content_height = match style.display {
                Display::Table => {
                    table::layout_table(self, element, style, ancestors, content_box, paint)?.height
                }
                Display::Flex => {
                    flex::layout_flex_row(self, element, style, ancestors, content_box, paint)?
                }
                Display::Grid => {
                    flex::layout_grid(self, element, style, ancestors, content_box, paint)?
                }
                _ => {
                    // css2.1 section 8.3.1: the root element's own margins
                    // never collapse — its children still collapse between
                    // themselves, but nothing escapes the root's edges.
                    let edge_collapse =
                        element as *const Element as usize != self.root_element_key;
                    let (height, trailing) = self.layout_flow_children(
                        &element.children,
                        style,
                        ancestors,
                        child_content_box,
                        paint,
                        Some(&mut deferred_positioned),
                        edge_collapse,
                        // An opacity/transform group or a relative span
                        // captures its subtree atomically: its inline runs
                        // replay here, not at an ancestor.
                        needs_opacity_group
                            || paint_matrix.is_some()
                            || relative_span_start.is_some(),
                    )?;
                    flow_trailing = trailing;
                    height
                }
            };
            ancestors.pop();
            if pushed_positioning {
                let _ = self.positioned_containing_blocks.pop();
            }
            content_height
        };

        // The marker draw (css-lists-3 sections 3.2/3.4/3.5).
        if let Some((marker, mx, my)) = marker_draw {
            let text_style = self.text_style_for(style);
            self.list.commands.push(DisplayCommand::Text(DrawText {
                x_px: mx,
                y_px: my,
                text: marker,
                style: text_style,
            }));
        }
        let mut border_height = border
            .top
            .saturating_add(padding.top)
            .saturating_add(content_height)
            .saturating_add(padding.bottom)
            .saturating_add(border.bottom);
        // css-contain-1 section 3: size containment makes the box's
        // size independent of its contents (the content contributes
        // nothing).
        if style.contain_size {
            border_height = border
                .top
                .saturating_add(padding.top)
                .saturating_add(padding.bottom)
                .saturating_add(border.bottom);
        }
        if let Some(height) = style.height_px {
            // css2.1 section 10.6.2: a definite height REPLACES the content
            // height (the content overflows when visible; it never grows
            // the box) — 'height: 0' must yield a 0-height box.
            // css-sizing-3 section 4.2: with box-sizing:border-box the
            // height IS the border box (the content = the height - the
            // vertical insets) — the box does not grow by the insets.
            if style.box_sizing == crate::style::BoxSizing::BorderBox {
                border_height = height.max(0);
            } else {
                border_height = height
                    .saturating_add(border.top)
                    .saturating_add(padding.top)
                    .saturating_add(padding.bottom)
                    .saturating_add(border.bottom);
            }
        }
        if let Some(pct) = style.height_percent {
            let resolved = ((containing.height.max(0) as f32) * (pct / 100.0)).round() as i32;
            if std::env::var_os("OAB_CSS_DEBUG").is_some() {
                std::eprintln!(
                    "[hpct] pct={} containing={}x{} resolved={} border_before={}",
                    pct, containing.width, containing.height, resolved, border_height
                );
            }
            border_height = border_height.max(resolved.max(0));
        }
        if style.height_keyword == Some(crate::style::SizeKeyword::Stretch) {
            let insets = add_edges(border, padding);
            let inner = containing
                .height
                .saturating_sub(margin.top)
                .saturating_sub(margin.bottom)
                .saturating_sub(insets.top)
                .saturating_sub(insets.bottom)
                .max(0);
            let stretch_border = inner
                .saturating_add(insets.top)
                .saturating_add(insets.bottom);
            border_height = border_height.max(stretch_border);
        }
        // CSS aspect-ratio: with a definite width and an auto height, the
        // border height becomes width / ratio (content can only grow it).
        if let Some(ratio) = style.aspect_ratio {
            if used_width > 0 && ratio > 0.0 {
                let derived = ((used_width as f32) / ratio).round() as i32;
                border_height = border_height.max(derived.max(0));
            }
        }
        if let Some(min_height) = style.min_height_px {
            border_height = border_height.max(style.resolve_with_font(min_height, containing.height));
        }
        // css-sizing-3 section 5.2 (CSS2.1 section 10.7): the max-height
        // clamp (min-height wins conflicts). max-height applies to the
        // CONTENT box: clamp the border height so the content part does
        // not exceed the limit (the nose's max-height:3em must not seal
        // its own bottom border into the height).
        if let Some(max_height) = style.max_height_px {
            let insets_v = border.top.max(0)
                .saturating_add(border.bottom.max(0))
                .saturating_add(padding.top.max(0))
                .saturating_add(padding.bottom.max(0));
            let content_height = border_height.saturating_sub(insets_v).max(0);
            let clamped_content = content_height
                .min(style.resolve_with_font(max_height, containing.height).max(0));
            border_height = clamped_content.saturating_add(insets_v);
            if let Some(min_height) = style.min_height_px {
                border_height = border_height.max(style.resolve_with_font(min_height, containing.height));
            }
        }

        if let Some(index) = background_index {
            self.set_background_height(
                index,
                border_height,
                style,
                clip_index,
                clip_path_index,
            );
        } else if let Some(ci) = clip_index {
            // No background to patch the height for us: the clip was pushed
            // with the placeholder (0) height, and an unpached zero-height
            // clip intersects everything away --?a subtree with
            // `overflow: hidden` and no background painted nothing at all.
            let clip_height = border_height
                .saturating_sub(style.border_width.top)
                .saturating_sub(style.border_width.bottom)
                .max(0);
            if let Some(DisplayCommand::PushClipRect(r)) = self.list.commands.get_mut(ci) {
                r.height_px = clip_height;
            }
        }
        self.patch_clip_path_height(clip_path_index, border_height);
        self.record_element_rect(
            element,
            style,
            Rect { height: border_height, ..border_box },
            paint,
        );

        // Absolutely positioned children are out of flow: lay them out now that
        // this box's real border height is known, against its padding box —
        // but ONLY when this box is itself positioned (css-position-3 §3:
        // the containing block is the nearest ancestor with position !=
        // static; a static box is transparent to the CB chain and the
        // children resolve against the next outer positioned ancestor or
        // the initial containing block).
        if !deferred_positioned.is_empty() {
            let is_positioned = style.position != Position::Static;
            if is_positioned {
                self.push_positioned_containing_block(
                    Rect {
                        height: border_height,
                        ..border_box
                    },
                    border,
                );
            }
            ancestors.push(element);
            // z-index: positioned siblings paint in ascending z order (a
            // stable sort keeps document order within the same z level).
            deferred_positioned.sort_by_key(|(_, style)| style.z_index);
            for (el, style) in &deferred_positioned {
                let containing = self.current_positioned_containing_block();
                self.layout_positioned_box(el, &style, ancestors, containing, paint)?;
            }
            ancestors.pop();
            if is_positioned {
                self.positioned_containing_blocks.pop();
            }
        }

        // Close the overflow clip before the border: the border paints in
        // the box's own space, not the clipped subtree space.
        if clip_index.is_some() {
            self.list.commands.push(DisplayCommand::PopClip);
        }
        self.pop_clip_path(clip_path_index);

        if paint {
            let border_start = self.list.commands.len();
            self.paint_border(
                Rect {
                    x: border_box.x,
                    y: border_box.y,
                    width: border_box.width,
                    height: border_height,
                },
                style,
            );
            // css2.1 appendix E: the border must paint BEFORE the subtree.
            // The geometry resolves only now (auto height), so the border
            // command range is recorded for the end-of-layout splice pass
            // (all span/canvas indices are final by then).
            let border_end = self.list.commands.len();
            if border_start > border_insert_pos {
                if std::env::var_os("OAB_CSS_DEBUG").is_some() {
                    let name = element
                        .attributes
                        .classes
                        .first()
                        .map(|c| c.as_str())
                        .unwrap_or(element.name.as_str());
                    std::eprintln!(
                        "[bsplice] {} insert={} start={} end={}",
                        name, border_insert_pos, border_start, border_end
                    );
                }
                self.border_splices
                    .push((border_insert_pos, border_start, border_end));
            }

            // The outline (css-ui-3 section 4): a stroke outside the border
            // edge, offset outward; it never affects layout.
            if style.outline_style != crate::style::OutlineStyle::None_
                && style.outline_width_px > 0
            {
                let offset = style.outline_offset_px;
                let x = border_box.x - style.outline_width_px - offset;
                let y = border_box.y - style.outline_width_px - offset;
                let w = border_box.width + 2 * (style.outline_width_px + offset);
                let h = border_height + 2 * (style.outline_width_px + offset);
                let radius = Self::effective_border_radius_px(style, w, h);
                let _ = self.list.commands.push(DisplayCommand::RoundedRectBorder(
                    DrawRoundedRectBorder {
                        x_px: x,
                        y_px: y,
                        width_px: w,
                        height_px: h,
                        radius_px: radius,
                        border_width_px: style.outline_width_px,
                        color: style.outline_color,
                    },
                ));
            }

            if replaced_size.is_some() {
                let content_box = Rect {
                    x: border_box.x,
                    y: border_box.y,
                    width: border_box.width,
                    height: border_height,
                }
                .inset(add_edges(border, padding));
                self.paint_replaced_content(element, style, ancestors, content_box)?;
            }
        }

        if needs_opacity_group {
            self.list.commands.push(DisplayCommand::PopOpacity(opacity));
        }
        if sticky_active {
            self.list.commands.push(DisplayCommand::PopSticky);
        }
        if paint_matrix.is_some() {
            self.list.commands.push(DisplayCommand::PopTransform);
        }

        if let Some(span_start) = relative_span_start {
            let span_end = self.list.commands.len();
            if span_end > span_start {
                self.positioned_spans
                    .push((span_start, span_end, style.z_index));
                if std::env::var_os("OAB_CSS_DEBUG").is_some() {
                    let name = element
                        .attributes
                        .classes
                        .first()
                        .map(|c| c.as_str())
                        .unwrap_or(element.name.as_str());
                    std::eprintln!(
                        "[relspan] {} {}..{} z={}",
                        name, span_start, span_end, style.z_index
                    );
                }
            }
        }

        // css2.1 section 8.3.1: the box's bottom margin collapses with its
        // last in-flow child's bottom margin when the box has auto height,
        // zero min-height and no bottom border/padding — the escaped chain
        // then does not count into this box's height and joins the parent's
        // sibling collapsing as this box's effective bottom margin.
        let bottom_through = !helpers::blocks_edge_margin_collapse(style)
            && border.bottom == 0
            && padding.bottom == 0
            && style.height_px.is_none()
            && style.height_keyword != Some(crate::style::SizeKeyword::Stretch)
            && style.height_percent.is_none()
            && style.min_height_px.as_ref().map_or(true, |m| m.resolve_px(style.font_size_px.max(0)) <= 0)
            && flow_trailing != 0;
        let escaped = if bottom_through
            && border_height
                == border
                    .top
                    .saturating_add(padding.top)
                    .saturating_add(content_height)
                    .saturating_add(padding.bottom)
                    .saturating_add(border.bottom)
        {
            flow_trailing
        } else {
            0
        };
        if std::env::var_os("OAB_BOX_DIAG").is_some() {
            let id = element.attributes.get("id").unwrap_or(element.name.as_str());
            println!("BD {} y={} bh={} bw={} mt={} mb={} trail={}", id, y, border_height, border_box.width, margin.top, margin.bottom, flow_trailing);
        }
        *bottom_margin_out = helpers::collapse_vertical_margins(&[margin.bottom, escaped]);

        *cursor_y = y
            .saturating_add(border_height)
            .saturating_add(margin.bottom);

        Ok(())
    }

    fn layout_positioned_box<'doc>(
        &mut self,
        element: &'doc Element,
        style: &ComputedStyle,
        ancestors: &mut Vec<&'doc Element>,
        containing: Rect,
        paint: bool,
    ) -> Result<(), String> {
        if style.display == Display::None {
            return Ok(());
        }

        let mut paint = paint && style.visibility == Visibility::Visible;
        if paint && style.opacity == 0 {

        // css-contain-2: content-visibility: hidden skips the subtree's
        // layout entirely (the contents are not rendered nor laid out).
        if style.content_visibility == Some(crate::style::ContentVisibility::Hidden) {
            return Ok(());
        }
            paint = false;
        }
        // css2.1 Appendix E: record the command span of this
        // positioned run for the end-of-layout stacking reorder.
        let positioned_span_start = self.list.commands.len();
        let is_fixed = paint && style.position == Position::Fixed;
        if is_fixed {
            self.fixed_depth = self.fixed_depth.saturating_add(1);
            self.list.commands.push(DisplayCommand::PushFixed);
        }

        let opacity = style.opacity;
        let needs_opacity_group = paint && opacity < 255;
        if needs_opacity_group {
            self.list
                .commands
                .push(DisplayCommand::PushOpacity(opacity));
        }

        let containing = match style.position {
            Position::Fixed => Rect {
                x: 0,
                y: 0,
                width: self.viewport.width_px.max(0),
                height: self.viewport.height_px.max(0),
            },
            _ => containing,
        };

        let margin = style.resolved_margin(containing.width);
        let margin_auto = style.margin_auto;
let border = style.effective_border_width();
        let padding = style.resolve_edges_with_font(&style.padding, containing.width);

        let replaced_size = if inline::is_replaced_element(element) {
            Some(inline::measure_replaced_element_outer_size(
                element,
                style,
                containing.width,
            )?)
        } else {
            None
        };

        let mut used_width = if let Some(width) = style
            .width_px
            .map(|width| style.resolve_with_font(width, containing.width))
        {
            width
        } else if let (Some(left), Some(right)) = (style.left_px, style.right_px) {
            let left = style.resolve_with_font(left, containing.width);
            let right = style.resolve_with_font(right, containing.width);
            containing.width.saturating_sub(left.saturating_add(right))
        } else if let Some(size) = replaced_size {
            size.width
                .saturating_sub(margin.left.saturating_add(margin.right))
                .max(0)
        } else {
            flex::measure_element_max_content_width(
                self,
                element,
                style,
                ancestors,
                containing.width,
            )?
        };
        if let Some(min_width) = style
            .min_width_px
            .map(|width| width.resolve_px(containing.width))
        {
            used_width = used_width.max(min_width);
        }
        if let Some(max_width) = style
            .max_width_px
            .map(|width| style.resolve_with_font(width, containing.width))
        {
            used_width = used_width.min(max_width);
        }
        used_width = used_width.max(0);
        // css-sizing-3 section 3.1 (box-sizing: content-box, the initial):
        // the specified width is the CONTENT width — the border box adds
        // the padding and the border. The background painting (the border
        // box) and the float placement need the border-box width.
        if let Some(width) = style.width_px {
            if matches!(
                width,
                crate::style::CssLength::Px(_) | crate::style::CssLength::Em(_)
            ) {
                let insets = add_edges(border, padding);
                used_width = used_width
                    .saturating_add(insets.left)
                    .saturating_add(insets.right);
            }
        }

        // A `left`/`top` keyframe animation REPLACES that axis' static offset:
        // the interpolated frame carries the absolute position, so the static
        // left/top must not apply on the same axis. The other axis keeps its
        // static offset (a left-only animation never moves the box vertically).
        let anim = style.animation.as_ref();
        let animates_left = anim.is_some_and(|a| a.animates_left);
        let animates_top = anim.is_some_and(|a| a.animates_top);
        let mut x = if animates_left {
            containing.x
        } else if let Some(left) = style.left_px {
            containing
                .x
                .saturating_add(style.resolve_with_font(left, containing.width))
        } else if let Some(right) = style.right_px {
            containing
                .right()
                .saturating_sub(used_width)
                .saturating_sub(style.resolve_with_font(right, containing.width))
        } else {
            containing.x
        };
        // Vertical placement (CSS 10.6.4): `top` anchors the top edge, `bottom`
        // anchors the bottom edge to the used border height. With only `bottom`
        // present the height must be known before the children are laid out, so
        // it is measured with a dry-run (paint-free) layout, the same way flex
        // measures column items.
        // css-anchor-position-1: the anchor() sentinel resolves against
        // the anchor registry (the named anchor's document y, offset into
        // the containing block's space).
        let top_offset = style.top_px.map(|t| {
            if matches!(t, crate::style::CssLength::Px(px) if px == i32::MIN) {
                let anchor_name = style
                    .position_anchor
                    .clone()
                    .unwrap_or_default();
                self.anchor_registry
                    .iter()
                    .find(|(name, _)| *name == anchor_name)
                    .map(|(_, y)| y.saturating_sub(containing.y))
                    .unwrap_or(0)
            } else {
                style.resolve_with_font(t, containing.height)
            }
        });
        let bottom_offset = style.bottom_px.map(|b| style.resolve_with_font(b, containing.height));
        let y = if animates_top {
            containing.y
        } else if let Some(top) = top_offset {
            containing.y.saturating_add(top)
        } else if let Some(bottom) = bottom_offset {
            let used_border_height = self.measure_positioned_border_height(
                element,
                style,
                ancestors,
                used_width,
                replaced_size,
                margin,
                containing.width,
                containing.height,
            )?;

            containing
                .bottom()
                .saturating_sub(bottom)
                .saturating_sub(used_border_height)
                .saturating_sub(margin.bottom)
        } else {
            containing.y
        };

        if !margin_auto.left {
            x = x.saturating_add(margin.left);
        }
        // css-position-3 section 4.2: with both horizontal insets and auto
        // margins, the auto margins split the leftover space — the box
        // centers.
        if margin_auto.left
            && margin_auto.right
            && style.left_px.is_some()
            && style.right_px.is_some()
        {
            let leftover = containing
                .width
                .saturating_sub(used_width)
                .saturating_sub(margin.left.saturating_add(margin.right));
            x = containing.x + leftover / 2;
        }
        // A bottom-anchored box already accounted for its bottom margin above;
        // adding the top margin too would push it off its anchor.
        let y = if top_offset.is_none() && bottom_offset.is_some() {
            y
        } else {
            y.saturating_add(margin.top)
        };

        // CSS transform translate(): composes after top/left/bottom/right
        // positioning and shifts paint only. Y percentages resolve against the
        // element's own used border height (the same dry-run the bottom anchor
        // uses), falling back to the containing block height.
        let needs_own_height = style.animation.is_some()
            || Self::translate_y_percent(style)
            || Self::has_paint_transform(style);
        let (paint_dx, paint_dy, height_hint) = {
            let height_hint = if needs_own_height {
                self.measure_positioned_border_height(
                    element,
                    style,
                    ancestors,
                    used_width,
                    replaced_size,
                    margin,
                    containing.width,
                    containing.height,
                )
                .unwrap_or(containing.height)
            } else {
                containing.height
            };
            // Same rule as the block path: an animated element's current
            // translate is baked at layout; the matrix carries only the
            // paint-time functions.
            let (dx, dy) = if style.animation.is_some() {
                let transform = self.effective_transform(Some(element), style);
                Self::resolve_translate_offset(&transform, used_width, height_hint)
            } else if Self::has_paint_transform(style) {
                (0, 0)
            } else {
                Self::resolve_translate_offset(&style.transform, used_width, height_hint)
            };
            (dx, dy, height_hint)
        };

        let border_box = Rect {
            x: x.saturating_add(paint_dx),
            y: y.saturating_add(paint_dy),
            width: used_width,
            height: 0,
        };
        if std::env::var("OAB_TRACE").is_ok()
            && (element.name == "__pseudo"
                || element.attributes.has_class("bird")
                || element.attributes.has_class("ground")
                || element.attributes.has_class("road")
                || element.attributes.has_class("hills")
                || element.attributes.has_class("hill")
                || element.attributes.has_class("sun")
                || element.attributes.has_class("stage")
                || element.attributes.has_class("controls"))
        {
            eprintln!(
                "[pos] {} el={:p} cls={:?} containing={}x{}@{},{} left={:?} top={:?} bottom_px={:?} box={}x{}@{},{}",
                element.name,
                element as *const Element,
                element.attributes.classes,
                containing.width,
                containing.height,
                containing.x,
                containing.y,
                style.left_px,
                style.top_px,
                style.bottom_px,
                border_box.width,
                border_box.height,
                border_box.x,
                border_box.y
            );
        }
        let mut content_box = border_box.inset(add_edges(border, padding));
        // A definite height (px or a percent of the definite containing)
        // makes the content box definite: the children's own percent heights
        // resolve against it --?without this the box lays out 0 tall and its
        // children collapse (the mirrors the block-path preparation).
        if let Some(h) = style.height_px {
            // css-sizing-3 section 4.2: with box-sizing:border-box the
            // definite height covers padding + border too - the content
            // box subtracts them (the width path at resolve_used_width
            // already does this).
            if style.box_sizing == crate::style::BoxSizing::BorderBox {
                let insets = add_edges(border, padding);
                content_box.height = h
                    .saturating_sub(insets.top)
                    .saturating_sub(insets.bottom)
                    .max(0);
            } else {
                content_box.height = h.max(0);
            }
        } else if style.height_keyword == Some(crate::style::SizeKeyword::Stretch) {
            let insets = add_edges(border, padding);
            content_box.height = containing
                .height
                .saturating_sub(margin.top)
                .saturating_sub(margin.bottom)
                .saturating_sub(insets.top)
                .saturating_sub(insets.bottom)
                .max(0);
        } else if let Some(pct) = style.height_percent {
            let resolved = ((containing.height.max(0) as f32) * (pct / 100.0)).round() as i32;
            let insets = add_edges(border, padding);
            content_box.height = resolved
                .saturating_sub(insets.top.saturating_add(insets.bottom))
                .max(0);
        }

        // Paint-time transform (rotate/scale/matrix) about the
        // transform-origin point (default: border-box centre), wrapping the
        // whole subtree's commands. An active CSS animation replaces the
        // static transform list with its current interpolated frame.
        let animated = style.animation.is_some();
        let paint_matrix = if paint {
            let (ox_rel, oy_rel) = style.transform_origin;
            // The reference box for transform-origin: `content-box` (and
            // `fill-box`, which css-box-3 maps to the content box in a CSS
            // box context) offsets from the content box's top-left corner
            // with percentages against its dimensions; the default
            // `border-box` (and stroke-box/view-box) uses the border box.
            let (ref_box_x, ref_box_y, ref_box_w, ref_box_h) =
                match style.transform_box {
                    crate::style::TransformBox::ContentBox
                    | crate::style::TransformBox::FillBox => (
                        content_box.x,
                        content_box.y,
                        content_box.width,
                        content_box.height,
                    ),
                    // The default keeps the historical basis: in the
                    // absolute/fixed path the border box's height is resolved
                    // later, and height_hint carries it here.
                    _ => (border_box.x, border_box.y, used_width, height_hint),
                };
            let ox = ref_box_x as f32 + ox_rel.resolve_px(ref_box_w) as f32;
            let oy = ref_box_y as f32 + oy_rel.resolve_px(ref_box_h) as f32;
            let transform = self.effective_transform(Some(element), style);
            // The animated translate is already baked into the box above:
            // the matrix must not repeat it (double application) --?keep only
            // the paint-time functions.
            let matrix_source: Vec<TransformFn> = if animated {
                transform
                    .iter()
                    .filter(|f| !matches!(f, TransformFn::Translate { .. }))
                    .cloned()
                    .collect()
            } else {
                transform
            };
            Self::compose_paint_matrix(&matrix_source, used_width, height_hint, ox, oy)
        } else {
            None
        };
        // overflow:hidden clips only the element's SUBTREE (children and
        // positioned descendants) to its padding box. The element's own
        // background and borders paint outside the clip --?pushing the clip
        // before them would erase the border bands (the road's top border
        // was exactly what vanished). The clip therefore opens after the
        // background and closes before the border.
        if animated {
            self.saw_animation = true;
        }
        if let Some(m) = paint_matrix {
            self.list
                .commands
                .push(DisplayCommand::PushTransform(m));
        }

        // css2.1 section 11.1.2: 'clip: rect(...)' clips an absolutely
        // positioned element and its content to the given rect (offsets
        // from the border box edges; auto = the respective edge).
        let css_clip_index = if paint && style.clip_rect.is_some() {
            let [top, _right, _bottom, left] = style.clip_rect.unwrap();
            let clip_y = border_box.y + top.unwrap_or(0);
            let clip_x = border_box.x + left.unwrap_or(0);
            // The bottom offset resolves against the border box's bottom,
            // whose height is only known at the end: push a placeholder
            // that spans to the containing block's bottom, patched later.
            let placeholder_height = containing.bottom().saturating_sub(clip_y).max(0);
            self.list
                .commands
                .push(DisplayCommand::PushClipRect(DrawRect {
                    x_px: clip_x,
                    y_px: clip_y,
                    width_px: containing.right().saturating_sub(clip_x).max(0),
                    height_px: placeholder_height,
                    color: crate::geom::Color::BLACK,
                }));
            Some(self.list.commands.len() - 1)
        } else {
            None
        };

        let mut clip_path_index: Option<usize> = None;
        let background_index = if paint {
            // clip-path clips the element's OWN background and border
            // together with its whole subtree, so it opens before the
            // background and closes after the children --?the mirror image
            // of the overflow clip, which leaves the background and border
            // untouched.
            clip_path_index = self.push_clip_path(border_box, style);
            self.push_background(border_box, style, 0)
        } else {
            None
        };

        // css2.1 appendix E: the box's border paints BEFORE its descendants.
        // With a definite height (height_px) the border geometry is fully
        // known before the children (the height clamps resolve from the
        // style alone), so the border is pushed right after the background —
        // the acid2's mouth abs-pos box has floats overlapping its border
        // bands, and a late-painted border would erase the teeth.
        let mut border_painted_early = false;
        let early_height_definite =
            style.height_px.is_some() || style.height_percent.is_some();
        if paint && early_height_definite {
            let eb = style.effective_border_width();
            if eb.top > 0 || eb.right > 0 || eb.bottom > 0 || eb.left > 0 {
                let insets_v = eb.top.max(0)
                    + padding.top.max(0)
                    + padding.bottom.max(0)
                    + eb.bottom.max(0);
                let mut early_height = match style.height_px {
                    Some(h) => h.max(0).saturating_add(insets_v),
                    None => {
                        // css2.1 section 10.5: a percentage height resolves
                        // against the containing block's height, which is
                        // already known here — the acid2's .nose (height:
                        // 60% + min/max clamps) gets its border painted
                        // before its children (appendix E).
                        let pct = style.height_percent.unwrap_or(0.0);
                        (((containing.height.max(0) as f32) * (pct / 100.0)).round()
                            as i32)
                            .max(0)
                            .saturating_add(insets_v)
                    }
                };
                if let Some(min_height) = style.min_height_px {
                    early_height =
                        early_height.max(style.resolve_with_font(min_height, containing.height));
                }
                if let Some(max_height) = style.max_height_px {
                    let clamped_content = early_height
                        .saturating_sub(insets_v)
                        .max(0)
                        .min(style.resolve_with_font(max_height, containing.height).max(0));
                    early_height = clamped_content.saturating_add(insets_v);
                    if let Some(min_height) = style.min_height_px {
                        early_height = early_height
                            .max(style.resolve_with_font(min_height, containing.height));
                    }
                }
                self.paint_border(
                    Rect {
                        x: border_box.x,
                        y: border_box.y,
                        width: border_box.width,
                        height: early_height,
                    },
                    style,
                );
                border_painted_early = true;
            }
        }

        let clip_index = if paint
            && (style.overflow_hidden || style.overflow_scroll || style.contain_paint)
        {
            if std::env::var("OAB_TRACE").is_ok() && !element.attributes.classes.is_empty() {
                std::eprintln!(
                    "[clipx] classes={:?} content={}x{} @ {},{}",
                    element.attributes.classes,
                    content_box.width,
                    content_box.height,
                    content_box.x,
                    content_box.y
                );
            }
            self.list
                .commands
                .push(DisplayCommand::PushClipRect(DrawRect {
                    x_px: content_box.x,
                    y_px: content_box.y,
                    width_px: content_box.width,
                    height_px: content_box.height,
                    color: crate::geom::Color::BLACK,
                }));
            // The clip carries the placeholder height (the element height
            // resolves later): register it for the set_background_height
            Some(self.list.commands.len() - 1)
        } else {
            None
        };

        let mut deferred_positioned: Vec<(&Element, ComputedStyle)> = Vec::new();
        let content_height = if let Some(size) = replaced_size {
            let border_height = size
                .height
                .saturating_sub(margin.top.saturating_add(margin.bottom))
                .max(0);
            border_height
                .saturating_sub(
                    border
                        .top
                        .saturating_add(padding.top)
                        .saturating_add(padding.bottom)
                        .saturating_add(border.bottom),
                )
                .max(0)
        } else {
            let mut pushed_positioning = false;
            if style.position != Position::Static {
                self.push_positioned_containing_block(border_box, border);
                pushed_positioning = true;
            }
            // css-will-change-1 section 2: will-change: transform makes the
            // element a containing block for absolutely positioned (and
            // fixed) descendants, exactly like a non-static position.
            if !pushed_positioning
                && style
                    .will_change
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case("transform"))
            {
                self.push_positioned_containing_block(border_box, border);
                pushed_positioning = true;
            }
            ancestors.push(element);
            let content_height = match style.display {
                Display::Table => {
                    table::layout_table(self, element, style, ancestors, content_box, paint)?.height
                }
                Display::Flex => {
                    flex::layout_flex_row(self, element, style, ancestors, content_box, paint)?
                }
                Display::Grid => {
                    flex::layout_grid(self, element, style, ancestors, content_box, paint)?
                }
            _ => {
                let mut h = self.layout_flow_children(
                    &element.children,
                    style,
                    ancestors,
                    content_box,
                    paint,
                    Some(&mut deferred_positioned),
                    false,
                    // A positioned run paints atomically: its subtree's
                    // inline runs replay at its end.
                    true,
                )
                .map(|(h, _)| h)?;
                // css2.1 section 9.5.1: a BFC contains its floats.
                if style.position == crate::style::Position::Absolute
                    || style.position == crate::style::Position::Fixed
                {
                    let mut fb_max = h;
                    for child in &element.children {
                        if let crate::dom::Node::Element(el) = child {
                            let cs2 = self.cached_style(el, style, ancestors);
                            if matches!(cs2.float, crate::style::Float::Left | crate::style::Float::Right) {
                                if let Some(ch) = cs2.height_px {
                                    let cm = cs2.resolved_margin(content_box.width);
                                    let fb = ch.max(0) + cm.top + cm.bottom;
                                    if fb > fb_max { fb_max = fb; }
                                }
                            }
                        }
                    }
                    h = fb_max;
                }
                h
            }
        };
            ancestors.pop();
            if pushed_positioning {
                let _ = self.positioned_containing_blocks.pop();
            }
            content_height
        };

        let mut border_height = border
            .top
            .saturating_add(padding.top)
            .saturating_add(content_height)
            .saturating_add(padding.bottom)
            .saturating_add(border.bottom);
        // css-contain-1 section 3: size containment makes the box's
        // size independent of its contents (the content contributes
        // nothing).
        if style.contain_size {
            border_height = border
                .top
                .saturating_add(padding.top)
                .saturating_add(padding.bottom)
                .saturating_add(border.bottom);
        }
        if let Some(height) = style.height_px {
            // CSS2.1 section 10.6.2/10.7: a definite height REPLACES the
            // content height (the content overflows when visible; it never
            // grows the box) — the acid2's mouth abs-pos box is height:0
            // with overflowing floats and must stay 24px tall.
            border_height = height
                .max(0)
                .saturating_add(border.top)
                .saturating_add(padding.top)
                .saturating_add(padding.bottom)
                .saturating_add(border.bottom);
        }
        // Percentage heights on positioned boxes resolve against the containing
        // block (the viewport for fixed elements) --?the game's pause overlay is
        // exactly this shape: position:fixed + inset:0 + height:100% + all
        // children absolutely positioned (content height 0). Without this the
        // box lays out 0 tall and its background never paints.
        if let Some(pct) = style.height_percent {
            let resolved = ((containing.height.max(0) as f32) * (pct / 100.0)).round() as i32;
            border_height = border_height.max(resolved.max(0));
        }
        if let Some(min_height) = style.min_height_px {
            border_height = border_height.max(style.resolve_with_font(min_height, containing.height));
        }
        // css-sizing-3 section 5.2 (CSS2.1 section 10.7): the max-height
        // clamp; min-height wins conflicts. max-height applies to the
        // CONTENT box (the same content-level clamp as the flow path).
        if let Some(max_height) = style.max_height_px {
            let insets_v = border.top.max(0)
                .saturating_add(border.bottom.max(0))
                .saturating_add(padding.top.max(0))
                .saturating_add(padding.bottom.max(0));
            let content_height = border_height.saturating_sub(insets_v).max(0);
            let clamped_content = content_height
                .min(style.resolve_with_font(max_height, containing.height).max(0));
            border_height = clamped_content.saturating_add(insets_v);
            if let Some(min_height) = style.min_height_px {
                border_height = border_height.max(style.resolve_with_font(min_height, containing.height));
            }
        }
        // `top` + `bottom` with no explicit height: CSS 10.6.4 resolves the
        // over-constrained pair by stretching the box between the two offsets.
        if style.height_px.is_none() && style.height_percent.is_none() {
            if let (Some(top), Some(bottom)) = (top_offset, bottom_offset) {
                border_height = border_height.max(
                    containing
                        .height
                        .saturating_sub(top.saturating_add(bottom))
                        .max(0),
                );
            }
        }

        if let Some(index) = background_index {
            self.set_background_height(
                index,
                border_height,
                style,
                clip_index,
                clip_path_index,
            );
        } else if let Some(ci) = clip_index {
            // No background to patch the height for us: the clip was pushed
            // with the placeholder (0) height, and an unpached zero-height
            // clip intersects everything away --?a subtree with
            // `overflow: hidden` and no background painted nothing at all.
            let clip_height = border_height
                .saturating_sub(style.border_width.top)
                .saturating_sub(style.border_width.bottom)
                .max(0);
            if let Some(DisplayCommand::PushClipRect(r)) = self.list.commands.get_mut(ci) {
                r.height_px = clip_height;
            }
        }
        self.patch_clip_path_height(clip_path_index, border_height);
        self.record_element_rect(
            element,
            style,
            Rect { height: border_height, ..border_box },
            paint,
        );

        // Same out-of-flow rule as block boxes: lay positioned children against
        // the final padding box — but ONLY when this box is itself
        // positioned (css-position-3 §3; the same R118 rule as the block
        // path: a static box is transparent to the CB chain).
        if !deferred_positioned.is_empty() {
            let is_positioned = style.position != Position::Static;
            if is_positioned {
                self.push_positioned_containing_block(
                    Rect {
                        height: border_height,
                        ..border_box
                    },
                    border,
                );
            }
            ancestors.push(element);
            // z-index: positioned siblings paint in ascending z order (a
            // stable sort keeps document order within the same z level).
            deferred_positioned.sort_by_key(|(_, style)| style.z_index);
            for (el, style) in &deferred_positioned {
                let containing = self.current_positioned_containing_block();
                self.layout_positioned_box(el, &style, ancestors, containing, paint)?;
            }
            ancestors.pop();
            if is_positioned {
                self.positioned_containing_blocks.pop();
            }
        }

        // Patch the css2.1 clip's bottom edge now that the height is known,
        // then close it before the border.
        if let Some(index) = css_clip_index {
            let [top, right, bottom, left] = style.clip_rect.unwrap();
            let clip_y = border_box.y + top.unwrap_or(0);
            let clip_bottom = border_box.y + border_height - bottom.unwrap_or(0);
            let clip_x = border_box.x + left.unwrap_or(0);
            let clip_right = border_box.x + border_box.width - right.unwrap_or(0);
            if let Some(DisplayCommand::PushClipRect(r)) = self.list.commands.get_mut(index) {
                r.y_px = clip_y;
                r.x_px = clip_x;
                r.width_px = clip_right.saturating_sub(clip_x).max(0);
                r.height_px = clip_bottom.saturating_sub(clip_y).max(0);
            }
            self.list.commands.push(DisplayCommand::PopClip);
        }
        // Close the overflow clip before the border: the border paints in
        // the box's own space, not the clipped subtree space.
        if clip_index.is_some() {
            self.list.commands.push(DisplayCommand::PopClip);
        }
        self.pop_clip_path(clip_path_index);

        if paint {
            // With a definite height the border was painted early (before
            // the subtree, css2.1 appendix E); the auto-height path paints
            // it here, after the geometry resolves.
            if !border_painted_early {
                self.paint_border(
                    Rect {
                        x: border_box.x,
                        y: border_box.y,
                        width: border_box.width,
                        height: border_height,
                    },
                    style,
                );
            }

            if replaced_size.is_some() {
                let content_box = Rect {
                    x: border_box.x,
                    y: border_box.y,
                    width: border_box.width,
                    height: border_height,
                }
                .inset(add_edges(border, padding));
                self.paint_replaced_content(element, style, ancestors, content_box)?;
            }
        }

        if needs_opacity_group {
            self.list.commands.push(DisplayCommand::PopOpacity(opacity));
        }
        if paint_matrix.is_some() {
            self.list.commands.push(DisplayCommand::PopTransform);
        }

        if is_fixed {
            self.list.commands.push(DisplayCommand::PopFixed);
            self.fixed_depth = self.fixed_depth.saturating_sub(1);
        }

        // css2.1 Appendix E: record this positioned run's span for the
        // end-of-layout stacking reorder.
        if self.list.commands.len() > positioned_span_start {
            self.positioned_spans.push((
                positioned_span_start,
                self.list.commands.len(),
                style.z_index,
            ));
        }

        Ok(())
    }

    /// The border height a `bottom`-anchored positioned box will use: the
    /// replaced size for replaced elements, otherwise a dry-run (paint-free)
    /// layout at the box's final width, exactly how a flex column item is
    /// measured.
    fn measure_positioned_border_height<'doc>(
        &mut self,
        element: &'doc Element,
        style: &ComputedStyle,
        ancestors: &mut Vec<&'doc Element>,
        used_width: i32,
        replaced_size: Option<crate::geom::Size>,
        margin: crate::geom::Edges,
        padding_reference_width_px: i32,
        containing_height: i32,
    ) -> Result<i32, String> {
        if let Some(size) = replaced_size {
            return Ok(size
                .height
                .saturating_sub(margin.top.saturating_add(margin.bottom))
                .max(0));
        }
        let base_height = flex::measure_element_border_height_opt(
            self,
            style,
            ancestors,
            element,
            used_width,
            containing_height,
            padding_reference_width_px,
            true,
        )?;
        // css2.1 section 9.5.1: a BFC (position:absolute/fixed) contains
        if style.position == crate::style::Position::Absolute
            || style.position == crate::style::Position::Fixed
        {
            let mut float_bottom = 0i32;
            for child in &element.children {
                if let crate::dom::Node::Element(el) = child {
                    let child_style = self.cached_style(el, style, ancestors);
                    if matches!(
                        child_style.float,
                        crate::style::Float::Left | crate::style::Float::Right
                    ) {
                        let child_height = flex::measure_element_border_height_opt(
                            self,
                            &child_style,
                            ancestors,
                            el,
                            used_width,
                            containing_height,
                            padding_reference_width_px,
                            true,
                        )
                        .unwrap_or(0);
                        let child_margin = child_style.resolved_margin(used_width);
                        let bottom = child_height
                            .saturating_add(child_margin.top)
                            .saturating_add(child_margin.bottom);
                        float_bottom = float_bottom.max(bottom);
                    }
                }
            }
            if float_bottom > base_height {
                return Ok(float_bottom);
            }
        }
        Ok(base_height)
    }

    /// Resolves a CSS transform's translate() components to pixels. X
    /// percentages resolve against the element's border-box width; Y
    /// percentages against `height_hint` (the element's used border height
    /// when the caller measured it, else the containing block height as an
    /// approximation for auto-height elements). Accepts either the computed
    /// style or an explicit list (the animation's interpolated frame).
    fn resolve_translate_offset(
        transform: &[TransformFn],
        used_width: i32,
        height_hint: i32,
    ) -> (i32, i32) {
        let mut dx = 0.0f32;
        let mut dy = 0.0f32;
        for f in transform {
            if let TransformFn::Translate {
                x,
                y,
                x_percent,
                y_percent,
            } = f
            {
                dx += if *x_percent {
                    *x * used_width.max(0) as f32 / 100.0
                } else {
                    *x
                };
                dy += if *y_percent {
                    *y * height_hint.max(0) as f32 / 100.0
                } else {
                    *y
                };
            }
        }
        (dx.round() as i32, dy.round() as i32)
    }

    /// True when the transform list contains a percentage Y translate, which
    /// needs the element's own height to resolve exactly.
    fn translate_y_percent(style: &ComputedStyle) -> bool {
        style.transform.iter().any(|f| matches!(
            f,
            TransformFn::Translate { y_percent: true, .. }
        ))
    }

    /// Composes the paint-time part of a CSS transform: the product of every
    /// scale/rotate/matrix function (translate is applied at layout) about the
    /// border-box centre `(ox, oy)`. Returns None when the list has no
    /// paint-time functions.
    pub(crate) fn compose_paint_matrix_pub(
        transform: &[TransformFn],
        width: i32,
        height: i32,
        ox: f32,
        oy: f32,
    ) -> Option<[f32; 6]> {
        Self::compose_paint_matrix(transform, width, height, ox, oy)
    }

    fn compose_paint_matrix(
        transform: &[TransformFn],
        width: i32,
        height: i32,
        ox: f32,
        oy: f32,
    ) -> Option<[f32; 6]> {
        let mut m = [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
        let mut any = false;
        for f in transform {
            let local = match f {
                TransformFn::Scale { x, y } => Some([*x, 0.0, 0.0, *y, 0.0, 0.0]),
                TransformFn::Rotate { radians } => {
                    let s = radians.sin();
                    let c = radians.cos();
                    // y-down screen space: positive angles rotate clockwise,
                    // matching CSS.
                    Some([c, s, -s, c, 0.0, 0.0])
                }
                TransformFn::Matrix { a, b, c, d, e, f } => Some([*a, *b, *c, *d, *e, *f]),
                TransformFn::Translate {
                    x,
                    y,
                    x_percent,
                    y_percent,
                } => {
                    // Percentages resolve against the border box, matching the
                    // layout-time path for pure-translate lists.
                    let tx = if *x_percent {
                        *x * width.max(0) as f32 / 100.0
                    } else {
                        *x
                    };
                    let ty = if *y_percent {
                        *y * height.max(0) as f32 / 100.0
                    } else {
                        *y
                    };
                    Some([1.0, 0.0, 0.0, 1.0, tx, ty])
                }
            };
            if let Some(l) = local {
                // affine compose: outer x inner
                m = [
                    m[0] * l[0] + m[2] * l[1],
                    m[1] * l[0] + m[3] * l[1],
                    m[0] * l[2] + m[2] * l[3],
                    m[1] * l[2] + m[3] * l[3],
                    m[0] * l[4] + m[2] * l[5] + m[4],
                    m[1] * l[4] + m[3] * l[5] + m[5],
                ];
                any = true;
            }
        }
        if !any {
            return None;
        }
        // About the origin: T(O) x m x T(-O), where m composes the whole
        // transform list (translate included, so trailing translates act in
        // the rotated frame exactly as CSS left-to-right composition wants).
        let (a, b, c, d, e, f) = (m[0], m[1], m[2], m[3], m[4], m[5]);
        let e2 = e + ox - (a * ox + c * oy);
        let f2 = f + oy - (b * ox + d * oy);
        Some([a, b, c, d, e2, f2])
    }

    /// True when the transform list has any paint-time (non-translate)
    /// function.
    fn has_paint_transform(style: &ComputedStyle) -> bool {
        style.transform.iter().any(|f| !matches!(f, TransformFn::Translate { .. }))
    }

    /// css2.1 section 8.3.1: whether the box is self-collapsing — its own
    /// top and bottom margins are adjoining (no top/bottom border or
    /// padding, zero or auto height with zero min-height, no line box and
    /// no in-flow children whose margins fail to collapse).
    fn element_self_collapsing<'a>(
        &mut self,
        element: &'a Element,
        style: &ComputedStyle,
        ancestors: &mut Vec<&'a Element>,
        max_width: i32,
    ) -> bool {
        if helpers::blocks_edge_margin_collapse(style) {
            return false;
        }
        if style.border_width.top != 0 || style.border_width.bottom != 0 {
            return false;
        }
        let padding = style.padding.resolve_px(max_width);
        if padding.top != 0 || padding.bottom != 0 {
            return false;
        }
        if let Some(height) = style.height_px {
            if height != 0 {
                return false;
            }
        }
        if let Some(min_height) = style.min_height_px {
            if style.resolve_with_font(min_height, max_width) != 0 {
                return false;
            }
        }
        // No in-flow children (a line box would block the collapse).
        // The children's cached_style calls need the full ancestor chain
        // (element included) — a short chain would cache a wrong style.
        ancestors.push(element);
        for child in &element.children {
            match child {
                Node::Text(text) => {
                    if !text.trim().is_empty() {
                        ancestors.pop();
                        return false;
                    }
                }
                Node::Element(el) => {
                    let child_style = self.cached_style(el, style, ancestors);
                    if child_style.display == Display::None {
                        continue;
                    }
                    if matches!(
                        child_style.float,
                        crate::style::Float::Left | crate::style::Float::Right
                    ) || matches!(
                        child_style.position,
                        Position::Absolute | Position::Fixed
                    ) {
                        continue;
                    }
                    ancestors.pop();
                    return false;
                }
            }
        }
        ancestors.pop();
        true
    }

    /// css2.1 section 8.3.1: the margin chain that collapses through the
    /// element's TOP edge — Some(merged) when the element has no top
    /// border/padding, does not establish a block formatting context, and
    /// its first in-flow child is a block-level box (recursively). None
    /// when the top edge does not collapse with the first child.
    fn top_collapse_chain<'doc>(
        &mut self,
        children: &'doc [Node],
        style: &ComputedStyle,
        ancestors: &mut Vec<&'doc Element>,
        max_width: i32,
    ) -> Option<i32> {
        if helpers::blocks_edge_margin_collapse(style) {
            return None;
        }
        if style.border_width.top != 0 {
            return None;
        }
        if style.padding.resolve_px(max_width).top != 0 {
            return None;
        }
        let mut chain: Vec<i32> = Vec::new();
        for child in children {
            match child {
                Node::Text(text) => {
                    if text.trim().is_empty() {
                        continue;
                    }
                    // A line box at the top edge blocks the collapse.
                    return None;
                }
                Node::Element(el) => {
                    let child_style = self.cached_style(el, style, ancestors);
                    if child_style.display == Display::None {
                        continue;
                    }
                    if matches!(
                        child_style.float,
                        crate::style::Float::Left | crate::style::Float::Right
                    ) || matches!(
                        child_style.position,
                        Position::Absolute | Position::Fixed
                    ) {
                        continue;
                    }
                    if child_style.display == Display::Contents {
                        ancestors.push(el);
                        let inner =
                            self.top_collapse_chain(&el.children, style, ancestors, max_width);
                        ancestors.pop();
                        if let Some(value) = inner {
                            chain.push(value);
                            return Some(helpers::collapse_vertical_margins(&chain));
                        }
                        return None;
                    }
                    if !is_flow_block(&child_style, el) {
                        // Inline/replaced/inline-block first child: a line
                        // box or a non-collapsing box sits at the edge.
                        return None;
                    }
                    let margin = child_style.resolved_margin(max_width);
                    chain.push(margin.top);
                    if self.element_self_collapsing(el, &child_style, ancestors, max_width) {
                        // The child's own top and bottom margins collapse
                        // together: the chain continues with both.
                        chain.push(margin.bottom);
                        return Some(helpers::collapse_vertical_margins(&chain));
                    }
                    if let Some(sub) = {
                        // The recursion's cached_style calls must see the full
                        // ancestor chain (el included) — a short chain would
                        // cache a wrong style for the deeper elements.
                        ancestors.push(el);
                        let sub = self.top_collapse_chain(
                            &el.children,
                            &child_style,
                            ancestors,
                            max_width,
                        );
                        ancestors.pop();
                        sub
                    } {
                        chain.push(sub);
                    }
                    return Some(helpers::collapse_vertical_margins(&chain));
                }
            }
        }
        None
    }

    /// css2.1 sections 9.2.1.1/16.6: white space that collapses away
    /// generates no line box — an inline run of only collapsible white
    /// space is skipped entirely (it neither advances the flow nor blocks
    /// the adjoining-margin collapse, per the section 8.3.1 note that
    /// zero-height line boxes are ignored).
    fn inline_run_is_collapsible_whitespace(nodes: &[&Node]) -> bool {
        nodes.iter().all(|node| match node {
            // css-text-3 section 4: only the collapsible whitespace set
            // collapses — U+00A0 renders (the acid2's forehead is an nbsp
            // run; Rust's char::is_whitespace would drop the whole line).
            Node::Text(text) => text
                .chars()
                .all(crate::layout::inline::is_collapsible_whitespace_pub),
            _ => false,
        })
    }

    fn layout_flow_children<'doc>(
        &mut self,
        children: &'doc [Node],
        parent_style: &ComputedStyle,
        ancestors: &mut Vec<&'doc Element>,
        content_box: Rect,
        paint: bool,
        mut positioned_out: Option<&mut Vec<(&'doc Element, ComputedStyle)>>,
        edge_collapse_allowed: bool,
        boundary: bool,
    ) -> Result<(i32, i32), String> {
        let inherited_link_href = ancestors.iter().rev().find_map(|ancestor| {
            if ancestor.name != "a" {
                return None;
            }
            let href = ancestor.attributes.get("href")?.trim();
            if href.is_empty() {
                return None;
            }
            Some(Rc::<str>::from(href))
        });

        let mut cursor_y = content_box.y;
        let mut inline_nodes: Vec<&'doc Node> = Vec::new();
        let mut floats: Vec<floats::FloatPlacement> = Vec::new();
        let mut max_float_bottom = cursor_y;
        let mut deferred_floats: Vec<DeferredFloatPaint> = Vec::new();
        // css2.1 appendix E step 5: the inline runs buffer and replay
        // after the floats, above every block background of the container
        // (the runs were laid out in flow order for the cursor/float
        // bookkeeping; only their command emission defers).
        let mut deferred_inlines: Vec<DeferredFloatPaint> = Vec::new();

        // css2.1 section 8.3.1: the adjoining-margin state. `pending_bottom`
        // carries the collapsed bottom-margin chain of the in-flow content
        // laid so far (0 after a line box, which blocks collapsing);
        // `first_in_flow` tracks whether the container's top edge still
        // adjoins the next block's top margin. The container collapses
        // through its top edge when it has no top border/padding and does
        // not establish a block formatting context.
        let mut pending_bottom = 0i32;
        // css2.1 section 8.3.1: the collapsed margin chain that
        // escaped above the container's top edge stays ADJACENT to
        // subsequent siblings through self-collapsing boxes — its
        // collapsed value caps the gap the next child's top margin
        // can add (the mc1 audit: the target's own margin-top must
        // not be consumed twice).
        let mut escaped_chain = 0i32;
        let mut first_in_flow = true;
        let container_padding = parent_style.padding.resolve_px(content_box.width);
        let container_through_top = edge_collapse_allowed
            && !helpers::blocks_edge_margin_collapse(parent_style)
            && parent_style.border_width.top == 0
            && container_padding.top == 0;

        // `display: contents` elements generate no box (css-display-3
        // section 2.5): their children splice into this flow, preserving the
        // inline continuity across the boundary.
        fn splice_contents<'doc>(
            engine: &mut LayoutEngine,
            children: &'doc [Node],
            parent_style: &ComputedStyle,
            ancestors: &mut Vec<&'doc Element>,
            out: &mut Vec<&'doc Node>,
        ) {
            for child in children {
                let Node::Element(el) = child else {
                    out.push(child);
                    continue;
                };
                let style = engine.cached_style(el, parent_style, ancestors);
                if style.display == Display::Contents {
                    ancestors.push(el);
                    splice_contents(engine, &el.children, parent_style, ancestors, out);
                    ancestors.pop();
                    continue;
                }
                out.push(child);
            }
        }
        let spliced = {
            let mut out = Vec::new();
            splice_contents(self, children, parent_style, ancestors, &mut out);
            out
        };

        for child in spliced.iter().copied() {
            match child {
                Node::Text(_) => inline_nodes.push(child),
                Node::Element(el) => {
                    let style = self.cached_style(el, parent_style, ancestors);
                    // css-counter-styles-3: the reset sets the value, the
                    // increment adds (document order).
                    for (name, value) in &style.counter_reset {
                        self.counter_values.insert(name.clone(), *value);
                    }
                    for (name, amount) in &style.counter_increment {
                        let v = self.counter_values.entry(name.clone()).or_insert(0);
                        *v += amount;
                    }
                    // css-anchor-position-1: the anchor-name elements
                    // register (the name → the document y at this pass; the
                    // exact y resolves with the element's box).
                    if style.display == Display::None {
                        continue;
                    }

                    if matches!(style.float, Float::Left | Float::Right)
                        && !matches!(style.position, Position::Absolute | Position::Fixed)
                    {
                        if !inline_nodes.is_empty()
                            && !Self::inline_run_is_collapsible_whitespace(&inline_nodes)
                        {
                            let (flow_box, new_y) =
                                floats::flow_area_at_y(&floats, content_box, cursor_y);
                            cursor_y = new_y;
                            // The run's commands buffer and replay after the
                            // floats (appendix E step 5). Paused subtrees
                            // (floats/positioned) paint with their own run.
                            let buffer_inline = self.inline_layer_pause == 0;
                            let mut saved_commands = Vec::new();
                            let mut saved_links = Vec::new();
                            let canvas_base = self.canvas_image_commands.len();
                            let border_splice_base = self.border_splices.len();
                            if buffer_inline {
                                std::mem::swap(
                                    &mut self.list.commands,
                                    &mut saved_commands,
                                );
                                std::mem::swap(&mut self.link_regions, &mut saved_links);
                            }
                            let height = inline::layout_inline_nodes_with_link(
                                self,
                                &inline_nodes,
                                parent_style,
                                ancestors,
                                flow_box,
                                cursor_y,
                                paint,
                                inherited_link_href.clone(),
                            )?;
                            if buffer_inline {
                                deferred_inlines.push(DeferredFloatPaint {
                                    commands: std::mem::take(&mut self.list.commands),
                                    links: std::mem::take(&mut self.link_regions),
                                    border_splice_base,
                                    border_splice_end: self.border_splices.len(),
                                    canvas_base,
                                    canvas_end: self.canvas_image_commands.len(),
                                });
                                std::mem::swap(
                                    &mut self.list.commands,
                                    &mut saved_commands,
                                );
                                std::mem::swap(&mut self.link_regions, &mut saved_links);
                            }
                            cursor_y = cursor_y.saturating_add(height);
                            inline_nodes.clear();
                            // A line box blocks margin collapsing.
                            pending_bottom = 0;
                            first_in_flow = false;
                        }

                        let mut saved_commands = Vec::new();
                        let mut saved_links = Vec::new();
                        std::mem::swap(&mut self.list.commands, &mut saved_commands);
                        std::mem::swap(&mut self.link_regions, &mut saved_links);
                        // The splices appended AFTER this point belong to
                        // the float's buffered list and shift at replay.
                        let border_splice_base = self.border_splices.len();
                        let canvas_base = self.canvas_image_commands.len();
                        // The float's subtree paints atomically with the
                        // float run: inline runs inside it must not join
                        // the container's hoisted inline layer.
                        self.inline_layer_pause += 1;

                        // css2.1 section 8.3.1: floats do not collapse with
                        // anything — the float sits at the flow position
                        // including the pending margin chain.
                        let float_y = cursor_y.saturating_add(pending_bottom);
                        let placement = floats::layout_float(
                            self,
                            el,
                            &style,
                            parent_style,
                            ancestors,
                            content_box,
                            float_y,
                            &floats,
                            paint,
                        )?;
                        deferred_floats.push(DeferredFloatPaint {
                            commands: std::mem::take(&mut self.list.commands),
                            links: std::mem::take(&mut self.link_regions),
                            border_splice_base,
                            border_splice_end: self.border_splices.len(),
                            canvas_base,
                            canvas_end: self.canvas_image_commands.len(),
                        });

                        self.inline_layer_pause -= 1;
                        std::mem::swap(&mut self.list.commands, &mut saved_commands);
                        std::mem::swap(&mut self.link_regions, &mut saved_links);
                        max_float_bottom = max_float_bottom.max(placement.rect.bottom());
                        floats.push(placement);
                        continue;
                    }

                    if matches!(style.position, Position::Absolute | Position::Fixed) {
                        // Out of flow: they never advance the cursor and must not
                        // affect the parent's height, so callers that know the
                        // final box collect them and lay them out afterwards
                        // against the real padding box. Callers without a final
                        // box keep the legacy inline placement.
                        if let Some(out) = &mut positioned_out {
                            out.push((el, style));
                            continue;
                        }
                        if !inline_nodes.is_empty()
                            && !Self::inline_run_is_collapsible_whitespace(&inline_nodes)
                        {
                            let (flow_box, new_y) =
                                floats::flow_area_at_y(&floats, content_box, cursor_y);
                            cursor_y = new_y;
                            // The run's commands buffer and replay after the
                            // floats (appendix E step 5). Paused subtrees
                            // (floats/positioned) paint with their own run.
                            let buffer_inline = self.inline_layer_pause == 0;
                            let mut saved_commands = Vec::new();
                            let mut saved_links = Vec::new();
                            let canvas_base = self.canvas_image_commands.len();
                            let border_splice_base = self.border_splices.len();
                            if buffer_inline {
                                std::mem::swap(
                                    &mut self.list.commands,
                                    &mut saved_commands,
                                );
                                std::mem::swap(&mut self.link_regions, &mut saved_links);
                            }
                            let height = inline::layout_inline_nodes_with_link(
                                self,
                                &inline_nodes,
                                parent_style,
                                ancestors,
                                flow_box,
                                cursor_y,
                                paint,
                                inherited_link_href.clone(),
                            )?;
                            if buffer_inline {
                                deferred_inlines.push(DeferredFloatPaint {
                                    commands: std::mem::take(&mut self.list.commands),
                                    links: std::mem::take(&mut self.link_regions),
                                    border_splice_base,
                                    border_splice_end: self.border_splices.len(),
                                    canvas_base,
                                    canvas_end: self.canvas_image_commands.len(),
                                });
                                std::mem::swap(
                                    &mut self.list.commands,
                                    &mut saved_commands,
                                );
                                std::mem::swap(&mut self.link_regions, &mut saved_links);
                            }
                            cursor_y = cursor_y.saturating_add(height);
                            inline_nodes.clear();
                        }

                        let containing = self.current_positioned_containing_block();
                        self.layout_positioned_box(el, &style, ancestors, containing, paint)?;
                        continue;
                    }

                    // css-lists-3 sections 3.2/3.4: stage the marker for
                    // this li (the decimal index counts the preceding li
                    // siblings).
                    self.pending_marker = None;
                    if el.name == "li"
                        && style.list_style_type != crate::style::ListStyleType::None_
                    {
                        let child_addr = child as *const Node as *const u8;
                        let index = children
                            .iter()
                            .position(|c| std::ptr::from_ref(c as &Node) as *const u8
                                == child_addr)
                            .map(|p| p + 1)
                            .unwrap_or(1);

                        let marker = match &style.list_style_type {
                            crate::style::ListStyleType::Disc => {
                                Some("\u{2022}".to_owned())
                            }
                            crate::style::ListStyleType::Circle => {
                                Some("\u{25e6}".to_owned())
                            }
                            crate::style::ListStyleType::Square => {
                                Some("\u{25aa}".to_owned())
                            }
                            crate::style::ListStyleType::Decimal => {
                                let child_addr = child as *const Node as *const u8;
                            let index = children
                                .iter()
                                .position(|c| std::ptr::from_ref(c as &Node) as *const u8
                                    == child_addr)
                                .map(|p| p + 1)
                                .unwrap_or(1);
                                Some(format!("{index}."))
                            }
                            crate::style::ListStyleType::LowerAlpha => {
                                Some(format!(
                                    "{}.",
                                    crate::style::render_counter_value(index as i32, "lower-alpha")
                                ))
                            }
                            crate::style::ListStyleType::UpperAlpha => {
                                Some(format!(
                                    "{}.",
                                    crate::style::render_counter_value(index as i32, "upper-alpha")
                                ))
                            }
                            crate::style::ListStyleType::LowerRoman => {
                                Some(format!(
                                    "{}.",
                                    crate::style::render_counter_value(index as i32, "lower-roman")
                                ))
                            }
                            crate::style::ListStyleType::UpperRoman => {
                                Some(format!(
                                    "{}.",
                                    crate::style::render_counter_value(index as i32, "upper-roman")
                                ))
                            }
                            crate::style::ListStyleType::Named(name) => {
                                // css-counter-styles-3: the custom style
                                // resolves through the registry.
                                let registry = self.styles.counter_style(&name);
                                let rendered = match &registry {
                                    Some(style) => {
                                        crate::style::render_custom_counter(
                                            index as i32,
                                            &style.system,
                                            &style.symbols,
                                        )
                                    }
                                    None => index.to_string(),
                                };
                                let suffix = registry
                                    .as_ref()
                                    .map(|s| s.suffix.clone())
                                    .unwrap_or_else(|| ".".to_owned());
                                Some(format!("{}{}", rendered, suffix))
                            }
                            crate::style::ListStyleType::None_ => None,
                        };
                        self.pending_marker = marker;
                    }
                    if is_flow_block(&style, el) {
                        if !inline_nodes.is_empty()
                            && !Self::inline_run_is_collapsible_whitespace(&inline_nodes)
                        {
                            let (flow_box, new_y) =
                                floats::flow_area_at_y(&floats, content_box, cursor_y);
                            cursor_y = new_y;
                            // The run's commands buffer and replay after the
                            // floats (appendix E step 5). Paused subtrees
                            // (floats/positioned) paint with their own run.
                            let buffer_inline = self.inline_layer_pause == 0;
                            let mut saved_commands = Vec::new();
                            let mut saved_links = Vec::new();
                            let canvas_base = self.canvas_image_commands.len();
                            let border_splice_base = self.border_splices.len();
                            if buffer_inline {
                                std::mem::swap(
                                    &mut self.list.commands,
                                    &mut saved_commands,
                                );
                                std::mem::swap(&mut self.link_regions, &mut saved_links);
                            }
                            let height = inline::layout_inline_nodes_with_link(
                                self,
                                &inline_nodes,
                                parent_style,
                                ancestors,
                                flow_box,
                                cursor_y,
                                paint,
                                inherited_link_href.clone(),
                            )?;
                            if buffer_inline {
                                deferred_inlines.push(DeferredFloatPaint {
                                    commands: std::mem::take(&mut self.list.commands),
                                    links: std::mem::take(&mut self.link_regions),
                                    border_splice_base,
                                    border_splice_end: self.border_splices.len(),
                                    canvas_base,
                                    canvas_end: self.canvas_image_commands.len(),
                                });
                                std::mem::swap(
                                    &mut self.list.commands,
                                    &mut saved_commands,
                                );
                                std::mem::swap(&mut self.link_regions, &mut saved_links);
                            }
                            cursor_y = cursor_y.saturating_add(height);
                            inline_nodes.clear();
                            // A line box blocks margin collapsing.
                            pending_bottom = 0;
                            first_in_flow = false;
                        }

                        // css2.1 section 8.3.1: collapse the child's top
                        // margin chain (its own first-child chain merges
                        // through its top edge) with the pending bottom
                        // chain of the previous in-flow content. When the
                        // container's top edge adjoins the child's top
                        // margin, the whole chain escapes above the
                        // container (merged into the container's own
                        // placement by its parent's loop) and the child
                        // sits at the container's top border edge.
                        let child_margin = style.resolved_margin(content_box.width);
                        let child_top = child_margin.top;
                        let child_bottom = child_margin.bottom;
                        let pending_before = pending_bottom;
                        let self_collapsing = self.element_self_collapsing(
                            el,
                            &style,
                            ancestors,
                            content_box.width,
                        );
                        // css2.1 section 9.5.2: a child with 'clear' has
                        // clearance — its top margin no longer collapses
                        // with the container's top edge.
                        let child_clear = style.clear;
                        if child_clear != crate::style::Clear::None_ {
                            // Clearance (css2.1 section 9.5.2) inhibits
                            // the top-margin adjacency: the escaped
                            // chain closes for this child.
                            escaped_chain = 0;
                        }
                        let through_top = ((first_in_flow
                            && container_through_top)
                            || escaped_chain > 0)
                            && child_clear == crate::style::Clear::None_;
                        // placement_y is the value layout_block_box reads as
                        // its cursor entry: the box lands at
                        // placement_y + margin.top.
                        let mut placement_y: i32 = if through_top {
                            cursor_y.saturating_sub(child_top)
                        } else {
                            let chain_top = {
                                // The probe's cached_style calls need the
                                // full ancestor chain (el included) — a
                                // short chain would cache a wrong style
                                // for the deeper elements.
                                ancestors.push(el);
                                let chain = self.top_collapse_chain(
                                    &el.children,
                                    &style,
                                    ancestors,
                                    content_box.width,
                                );
                                ancestors.pop();
                                match chain {
                                    Some(chain) => helpers::collapse_vertical_margins(&[
                                        child_top, chain,
                                    ]),
                                    None => child_top,
                                }
                            };
                            let gap =
                                helpers::collapse_vertical_margins(&[pending_before, chain_top]);
                            cursor_y.saturating_add(gap).saturating_sub(child_top)
                        };
                        // css2.1 section 9.5.2: 'clear' — the top border
                        // edge must sit below the bottom outer edge of the
                        // relevant earlier floats. The clearance inhibits
                        // the margin collapsing that formed the
                        // hypothetical position: the border edge is the
                        // float bottom when that is past the hypothetical.
                        if child_clear != crate::style::Clear::None_ {
                            let relevant_bottom = floats
                                .iter()
                                .filter(|placement| match child_clear {
                                    crate::style::Clear::Left => {
                                        placement.side == crate::style::Float::Left
                                    }
                                    crate::style::Clear::Right => {
                                        placement.side == crate::style::Float::Right
                                    }
                                    _ => true,
                                })
                                .map(|placement| placement.rect.bottom())
                                .max();
                            let hypothetical = placement_y.saturating_add(child_top);
                            if let Some(float_bottom) = relevant_bottom {
                                // Chrome ground truth (clr1.html: T=36
                                // = the float bottom): with 'clear', the
                                // margin-top is consumed by the clearance —
                                // the border edge sits AT the float bottom
                                // regardless of the hypothetical position.
                                let _ = hypothetical;
                                placement_y = float_bottom.saturating_sub(child_top);
                            }
                        }

                        let establishes_bfc = establishes_block_formatting_context(&style);
                        let mut child_cursor_y = placement_y;
                        let mut child_bottom_out = 0i32;
                        if establishes_bfc {
                            let required_outer_width = required_outer_width_for_float_clearance(
                                &style,
                                content_box.width,
                            );
                            let (flow_box, _new_y) = floats::flow_area_for_width(
                                &floats,
                                content_box,
                                placement_y.saturating_add(child_top),
                                required_outer_width,
                            );
                            self.layout_block_box(
                                el,
                                &style,
                                parent_style,
                                ancestors,
                                Rect {
                                    x: flow_box.x,
                                    y: placement_y,
                                    width: flow_box.width,
                                    height: content_box.height,
                                },
                                &mut child_cursor_y,
                                paint,
                                None,
                                &mut child_bottom_out,
                            )?;
                        } else {
                            let flow_box = floats::flow_area_at_exact_y(
                                &floats,
                                content_box,
                                placement_y.saturating_add(child_top),
                            );
                            self.layout_block_box(
                                el,
                                &style,
                                parent_style,
                                ancestors,
                                Rect {
                                    x: content_box.x,
                                    y: placement_y,
                                    width: content_box.width,
                                    height: content_box.height,
                                },
                                &mut child_cursor_y,
                                paint,
                                Some(flow_box),
                                &mut child_bottom_out,
                            )?;
                        }
                        // layout_block_box returns the child's bottom margin
                        // edge; the flow cursor tracks the border edge (the
                        // margin chain lives in pending_bottom).
                        cursor_y = child_cursor_y.saturating_sub(child_bottom);
                        // The chain after this child. A self-collapsing box
                        // collapses through: its own top and bottom margins
                        // join the adjoining chains into ONE collapsed
                        // margin; the box's border edge sits at the end of
                        // it (as if it had a non-zero bottom border) and its
                        // position does not constrain the following content
                        // — the leftover of the merged margin continues the
                        // chain. A box collapsed through the container's top
                        // edge leaves nothing below: the whole merged margin
                        // escaped above the container.
                        if std::env::var_os("OAB_BOX_DIAG").is_some() {
                            let id = el.attributes.get("id").unwrap_or(el.name.as_str());
                            println!("FL {} placement={} cursor={} pend={} first={} thru={}", id, placement_y, cursor_y, pending_bottom, first_in_flow, through_top);
                        }
                        pending_bottom = if self_collapsing {
                            if through_top {
                                // The box collapsed through the container's
                                // top edge (or through the escaped chain):
                                // its margins join the chain, which stays
                                // open for subsequent adjacent siblings
                                // (css2.1 section 8.3.1).
                                escaped_chain = helpers::collapse_vertical_margins(&[
                                    escaped_chain,
                                    pending_before,
                                    child_top,
                                    child_bottom,
                                ]);
                                0
                            } else {
                                // The box's border edge consumed the merged
                                // chain up to its own top margin; the rest of
                                // the collapsed margin continues below it.
                                // Clearance inhibits the collapse with the
                                // previous chain (section 9.5.2): the box's
                                // own margins alone continue below it.
                                let merged_total = if cursor_y.saturating_add(
                                    helpers::collapse_vertical_margins(&[
                                        pending_before,
                                        child_top,
                                    ]),
                                ) < placement_y.saturating_add(child_top)
                                {
                                    helpers::collapse_vertical_margins(&[child_top, child_bottom])
                                } else {
                                    helpers::collapse_vertical_margins(&[
                                        pending_before,
                                        child_top,
                                        child_bottom,
                                    ])
                                };
                                let consumed = helpers::collapse_vertical_margins(&[
                                    pending_before,
                                    child_top,
                                ]);
                                merged_total - consumed
                            }
                        } else {
                            // The first content-bearing box closes the
                            // escaped chain (its content interrupts the
                            // margin adjacency).
                            escaped_chain = 0;
                            child_bottom_out
                        };
                        first_in_flow = false;
                    } else {
                        inline_nodes.push(child);
                    }
                }
            }

        }

        if !inline_nodes.is_empty()
                            && !Self::inline_run_is_collapsible_whitespace(&inline_nodes)
                        {
            let (flow_box, new_y) = floats::flow_area_at_y(&floats, content_box, cursor_y);
            cursor_y = new_y;
            let buffer_inline = self.inline_layer_pause == 0;
            let mut saved_commands = Vec::new();
            let mut saved_links = Vec::new();
            let canvas_base = self.canvas_image_commands.len();
            let border_splice_base = self.border_splices.len();
            if buffer_inline {
                std::mem::swap(&mut self.list.commands, &mut saved_commands);
                std::mem::swap(&mut self.link_regions, &mut saved_links);
            }
            let height = inline::layout_inline_nodes_with_link(
                self,
                &inline_nodes,
                parent_style,
                ancestors,
                flow_box,
                cursor_y,
                paint,
                inherited_link_href,
            )?;
            if buffer_inline {
                deferred_inlines.push(DeferredFloatPaint {
                    commands: std::mem::take(&mut self.list.commands),
                    links: std::mem::take(&mut self.link_regions),
                    border_splice_base,
                    border_splice_end: self.border_splices.len(),
                    canvas_base,
                    canvas_end: self.canvas_image_commands.len(),
                });
                std::mem::swap(&mut self.list.commands, &mut saved_commands);
                std::mem::swap(&mut self.link_regions, &mut saved_links);
            }
            cursor_y = cursor_y.saturating_add(height);
            // A line box blocks margin collapsing: nothing escapes past it.
            pending_bottom = 0;
        }

        for deferred in deferred_floats {
            // The splices recorded during this buffered phase ([base..end)
            // hold buffered-list indices: shift them by the replay offset.
            // Later floats' splices hold main-list indices and must not move.
            let replay_offset = self.list.commands.len();
            for (p, s, e) in self.border_splices.iter_mut().skip(deferred.border_splice_base)
            {
                if *p >= deferred.border_splice_end {
                    break;
                }
                *p += replay_offset;
                *s += replay_offset;
                *e += replay_offset;
            }
            for c in self.canvas_image_commands
                [deferred.canvas_base..deferred.canvas_end]
                .iter_mut()
            {
                *c += replay_offset;
            }
            self.list.commands.extend(deferred.commands);
            self.link_regions.extend(deferred.links);
        }
        // The inline runs replay after the floats: appendix E paints the
        // block backgrounds (step 3), then the floats (step 4), then the
        // inline content (step 5). A non-boundary container hands its runs
        // (plus the runs its children handed up) to the parent instead —
        // the inline layer spans the whole stacking context.
        let mut handed_up = std::mem::take(&mut self.inline_layer_buffers);
        handed_up.extend(deferred_inlines);
        if boundary || self.inline_layer_pause > 0 {
            for deferred in handed_up {
                let replay_offset = self.list.commands.len();
                for (p, s, e) in self.border_splices
                    [deferred.border_splice_base..deferred.border_splice_end]
                    .iter_mut()
                {
                    *p += replay_offset;
                    *s += replay_offset;
                    *e += replay_offset;
                }
                for c in self.canvas_image_commands
                    [deferred.canvas_base..deferred.canvas_end]
                    .iter_mut()
                {
                    *c += replay_offset;
                }
                self.list.commands.extend(deferred.commands);
                self.link_regions.extend(deferred.links);
            }
        } else {
            self.inline_layer_buffers = handed_up;
        }

        // css2.1 section 10.6.3: an auto-height block container with
        // visible overflow ignores its floats — only in-flow content and
        // line boxes count. Section 10.6.7: block formatting context roots
        // (and the root element, for the document's scrollable area) DO
        // include their floating descendants.
        let container_includes_floats = !edge_collapse_allowed
            || helpers::blocks_edge_margin_collapse(parent_style);
        let flow_bottom = if container_includes_floats {
            cursor_y.max(max_float_bottom)
        } else {
            cursor_y
        };
        // css2.1 section 10.6.3: when the last in-flow child's bottom
        // margin does NOT collapse with this box's bottom margin (a BFC
        // container, e.g. the acid2's html with overflow:hidden), the
        // margin extends the box's height instead of escaping (where it
        // would otherwise vanish entirely).
        let height = flow_bottom
            .saturating_sub(content_box.y)
            .saturating_add(if container_includes_floats {
                pending_bottom
            } else {
                0
            })
            .max(0);
        Ok((height, if container_includes_floats { 0 } else { pending_bottom }))
    }

    fn resolve_used_width<'doc>(
        &self,
        element: &'doc Element,
        style: &ComputedStyle,
        available_width: i32,
        ancestors: &mut Vec<&'doc Element>,
    ) -> Result<i32, String> {
        // The keyword sizing values (css-sizing-3 section 3.2).
        if let Some(keyword) = style.width_keyword {
            let max_content = crate::layout::flex::measure_element_max_content_width(
                self, element, style, ancestors, available_width,
            )?
            .max(0);
            let min_content = crate::layout::flex::measure_element_min_content_width(
                self, element, style, ancestors, available_width,
            )?
            .max(0);
            let used = match keyword {
                crate::style::SizeKeyword::Stretch => available_width,
                crate::style::SizeKeyword::MaxContent => max_content,
                crate::style::SizeKeyword::MinContent => min_content,
                crate::style::SizeKeyword::FitContent => {
                    max_content.min(min_content.max(available_width))
                }
            };
            return Ok(used);
        }

        if let Some(width) = style.width_px {
            let resolved = style.resolve_with_font(width, available_width).max(0);
            // The returned value is the BORDER BOX width (the caller uses
            // it directly for border_box). `content-box` (the default)
            // adds the insets to the specified content width; `border-box`
            // IS the border box already (css-sizing-3 section 4.2) — the
            // content box is derived later by insetting it (the ACID2
            // box test: width:100 + padding 10 + border 5 → rect 100x50).
            if style.box_sizing == crate::style::BoxSizing::BorderBox {
                return Ok(resolved);
            }
            let insets = add_edges(
                style.border_width,
                style.resolve_edges_with_font(&style.padding, resolved),
            );
            return Ok(resolved
                .saturating_add(insets.left)
                .saturating_add(insets.right));
        }

        if style.display == Display::Table {
            if let Some(percent) = element.attributes.get("width").and_then(parse_percentage) {
                let pct_width = (available_width as f32 * (percent / 100.0)).round() as i32;
                return Ok(pct_width.max(0));
            }
            // css2.1 section 17.5.2: an auto-width table shrink-to-fits to
            // its columns — the ul's red background must end at the last
            // cell instead of filling the line.
            if style.width_px.is_none() {
                let w = table::measure_auto_table_border_width(
                    self,
                    element,
                    style,
                    ancestors,
                    available_width,
                )?;
                if w > 0 {
                    return Ok(w);
                }
                // css-tables section 3: a CSS display:table without row/cell
                // structure generates an anonymous cell — the shrink-to-fit
                // falls back to the content's max width.
                return Ok(crate::layout::flex::measure_element_max_content_width(
                    self,
                    element,
                    style,
                    ancestors,
                    available_width,
                )?
                .max(0));
            }
        }

        Ok(available_width)
    }

    /// Paints a dashed or dotted border: equal segments along the four edges.
    /// `dash`/`gap` are in multiples of the border width.
    fn paint_dashed_border(
        &mut self,
        border_box: Rect,
        border: Edges,
        color: crate::geom::Color,
        dash: i32,
        gap: i32,
        radius_px: i32,
    ) {
        // One edge: the segment run starts at `from` and alternates dash/gap
        // for `length` pixels, crossing the corners only on the segments the
        // perpendicular edge also claims (its own run covers it).
        let run = |from: i32, length: i32, dash: i32, gap: i32| -> Vec<(i32, i32)> {
            let mut out = Vec::new();
            let mut x = from;
            let end = from.saturating_add(length);
            let mut on = true;
            while x < end {
                let span = if on { dash } else { gap }.max(1);
                let stop = (x + span).min(end);
                if on && stop > x {
                    out.push((x, stop - x));
                }
                x = stop;
                on = !on;
            }
            out
        };

        // The straight runs live between the corner tangents, so they are
        // inset by the radius on both ends.
        let inset = (radius_px * 2).min(border_box.width).min(border_box.height);
        let straight_width = border_box.width.saturating_sub(inset).max(0);
        let inner_height = border_box
            .height
            .saturating_sub(border.top.saturating_add(border.bottom))
            .max(0);
        let straight_height = inner_height.saturating_sub(inset).max(0);
        if border.top > 0 {
            for (x, w) in run(border_box.x + inset / 2, straight_width,
                              border.top * dash, border.top * gap) {
                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                    x_px: x,
                    y_px: border_box.y,
                    width_px: w,
                    height_px: border.top,
                    color,
                }));
            }
        }
        if border.bottom > 0 {
            let y = border_box.bottom().saturating_sub(border.bottom);
            for (x, w) in run(border_box.x + inset / 2, straight_width,
                              border.bottom * dash, border.bottom * gap) {
                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                    x_px: x,
                    y_px: y,
                    width_px: w,
                    height_px: border.bottom,
                    color,
                }));
            }
        }
        let inner_top = border_box.y.saturating_add(border.top);
        if inner_height <= 0 {
            return;
        }
        if border.left > 0 {
            for (y, h) in run(inner_top + inset / 2, straight_height,
                              border.left * dash, border.left * gap) {
                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                    x_px: border_box.x,
                    y_px: y,
                    width_px: border.left,
                    height_px: h,
                    color,
                }));
            }
        }
        if border.right > 0 {
            let x = border_box.right().saturating_sub(border.right);
            for (y, h) in run(inner_top + inset / 2, straight_height,
                              border.right * dash, border.right * gap) {
                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                    x_px: x,
                    y_px: y,
                    width_px: border.right,
                    height_px: h,
                    color,
                }));
            }
        }

        // The four corner arcs stay solid: a rounded box's dashed border keeps
        // continuous corners, and the engine has no arc-dash primitive.
        if radius_px > 0 {
            let w = border_box.width.min(border_box.height).max(0);
            let r = radius_px.min(w / 2);
            for &(cx, cy) in &[
                (border_box.x, border_box.y),
                (border_box.right() - r, border_box.y),
                (border_box.x, border_box.bottom() - r),
                (border_box.right() - r, border_box.bottom() - r),
            ] {
                self.list.commands.push(DisplayCommand::RoundedRectBorder(
                    DrawRoundedRectBorder {
                        x_px: cx,
                        y_px: cy,
                        width_px: r,
                        height_px: r,
                        radius_px: r,
                        border_width_px: border.top.max(border.right)
                            .max(border.bottom)
                            .max(border.left)
                            .max(1),
                        color,
                    },
                ));
            }
        }
    }

    fn text_style_for(&self, style: &ComputedStyle) -> TextStyle {
        // The space advance resolves the tab-size number form (css-text-3
        // section 4.2: a multiple of the space advance).
        let space_advance_px = {
            let measuring = TextStyle {
                color: style.color,
                bold: style.bold,
                overline: false,
                decoration_color: None,
                decoration_style: crate::style::TextDecorStyle::Solid,
                underline_offset_px: style.text_underline_offset,
                decoration_thickness_px: style.text_decoration_thickness,
                italic: false,
                font_stretch_pct: 100,
                underline: style.underline,
                line_through: style.line_through,
                font_family: style.font_family,
                font_size_px: style.font_size_px,
                letter_spacing_px: style.letter_spacing_px,
                word_spacing_px: 0,
                tab_size_px: 0,
                locale: style.locale,
                font_weight: style.font_weight,
            };
            self.measurer.text_width_px(" ", measuring).unwrap_or(6).max(1)
        };
        if std::env::var_os("OAB_TAB_DEBUG").is_some() {
            eprintln!(
                "TSFOR count={:?} px={} space={}",
                style.tab_size_count, style.tab_size_px, space_advance_px
            );
        }
        TextStyle {
            color: style.color,
            bold: style.bold,
            underline: style.underline,
            overline: style.overline,
            decoration_color: style.decoration_color,
            decoration_style: style.decoration_style,
            underline_offset_px: style.text_underline_offset,
            decoration_thickness_px: style.text_decoration_thickness,
            line_through: style.line_through,
            font_family: style.font_family,
            font_size_px: style.font_size_px,
            letter_spacing_px: style.letter_spacing_px,
            italic: matches!(
                style.font_style,
                crate::style::FontStyle::Italic | crate::style::FontStyle::Oblique
            ),
            font_stretch_pct: style.font_stretch_pct,
            word_spacing_px: style.word_spacing_px,
            // The initial tab-size is 8 space advances (css-text-3 section
            // 4.2); an explicit count or px length overrides it.
            tab_size_px: match style.tab_size_count {
                Some(count) => count * space_advance_px,
                None if style.tab_size_px != 0 => style.tab_size_px,
                None => 8 * space_advance_px,
            },
            locale: style.locale,
            font_weight: style.font_weight,
        }
    }

    fn paint_border(&mut self, border_box: Rect, style: &ComputedStyle) {
        let border = style.effective_border_width();
        let color = style.border_color;



        // css-backgrounds-3 section 3.1: the per-side colours fall back to
        // the shared border_color when a side is None.
        let side_color =
            |side: usize| -> crate::geom::Color { style.border_side_colors[side].unwrap_or(color) };
        if border.top <= 0 && border.right <= 0 && border.bottom <= 0 && border.left <= 0 {
            return;
        }
        let colors_vary = style.border_side_colors.iter().any(|c| c.is_some())
            && !(style.border_side_colors[0].map(|c| c == color).unwrap_or(true)
                && style.border_side_colors[1].map(|c| c == color).unwrap_or(true)
                && style.border_side_colors[2].map(|c| c == color).unwrap_or(true)
                && style.border_side_colors[3].map(|c| c == color).unwrap_or(true));

        // css-backgrounds-3 section 5.6: the border image replaces the
        // plain border painting (the nine-slice of the source).
        if let Some(state) = &style.border_image {
            if self.paint_border_image(border_box, border, state) {
                return;
            }
        }

        // dashed and dotted have no path/dash primitive, so they are painted as
        // equal segments along the four edges. A radius would need the rounded
        // path; such a border keeps the solid rendering.
        let pattern = match style.border_style {
            crate::style::BorderStyle::Dashed => Some((3, 2)),
            crate::style::BorderStyle::Dotted => Some((1, 1)),
            _ => None,
        };
        if let Some((dash, gap)) = pattern {
            let radius = Self::effective_border_radius_px(
                style,
                border_box.width,
                border_box.height,
            )
            .min(border_box.width.min(border_box.height) / 2)
            .max(0);
            self.paint_dashed_border(border_box, border, color, dash, gap, radius);
            return;
        } else {
            // css-backgrounds-3 section 3.2: the per-side styles — a side
            // paints solid only when its style is solid (the none/hidden
            // sides already have zero width via effective_border_width).
            // groove/ridge/inset/outset are the 3D variants: the engine has
            // no bevel primitive, so they paint solid (visible beats
            // invisible; the 3D shading is the follow-up).
            let side_styles = [
                style.border_side_styles[0].unwrap_or(style.border_style),
                style.border_side_styles[1].unwrap_or(style.border_style),
                style.border_side_styles[2].unwrap_or(style.border_style),
                style.border_side_styles[3].unwrap_or(style.border_style),
            ];
            let widths = [border.top, border.right, border.bottom, border.left];
            let any_double = side_styles
                .iter()
                .zip(widths.iter())
                .any(|(st, w)| *w > 0 && *st == crate::style::BorderStyle::Double);
            if any_double {
                // §3.2: the double style — two solid lines with the gap
                // between them; each line is a third of the border width.
                let third = |w: i32| (w / 3).max(1);
                let thirds = crate::geom::Edges {
                    top: third(border.top),
                    right: third(border.right),
                    bottom: third(border.bottom),
                    left: third(border.left),
                };
                let radius = Self::effective_border_radius_px(
                    style,
                    border_box.width,
                    border_box.height,
                );
                // The outer line: a solid frame with the third widths.
                if radius > 0
                    && thirds.top == thirds.right
                    && thirds.top == thirds.bottom
                    && thirds.top == thirds.left
                {
                    self.list
                        .commands
                        .push(DisplayCommand::RoundedRectBorder(DrawRoundedRectBorder {
                            x_px: border_box.x,
                            y_px: border_box.y,
                            width_px: border_box.width,
                            height_px: border_box.height,
                            radius_px: radius,
                            border_width_px: thirds.top,
                            color,
                        }));
                } else {
                    if border.top > 0 {
                        self.list.commands.push(DisplayCommand::Rect(DrawRect {
                            x_px: border_box.x,
                            y_px: border_box.y,
                            width_px: border_box.width,
                            height_px: thirds.top,
                            color,
                        }));
                    }
                    if border.bottom > 0 {
                        self.list.commands.push(DisplayCommand::Rect(DrawRect {
                            x_px: border_box.x,
                            y_px: border_box.bottom().saturating_sub(thirds.bottom),
                            width_px: border_box.width,
                            height_px: thirds.bottom,
                            color,
                        }));
                    }
                    let mid_h = border_box
                        .height
                        .saturating_sub(thirds.top.saturating_add(thirds.bottom))
                        .max(0);
                    if mid_h > 0 {
                        if border.left > 0 {
                            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                                x_px: border_box.x,
                                y_px: border_box.y.saturating_add(thirds.top),
                                width_px: thirds.left,
                                height_px: mid_h,
                                color,
                            }));
                        }
                        if border.right > 0 {
                            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                                x_px: border_box.right().saturating_sub(thirds.right),
                                y_px: border_box.y.saturating_add(thirds.top),
                                width_px: thirds.right,
                                height_px: mid_h,
                                color,
                            }));
                        }
                    }
                }
                // The inner line: the same thirds inset by two thirds.
                let inner = crate::geom::Rect {
                    x: border_box.x.saturating_add(2 * thirds.left),
                    y: border_box.y.saturating_add(2 * thirds.top),
                    width: border_box
                        .width
                        .saturating_sub(2 * thirds.left.saturating_add(thirds.right))
                        .max(0),
                    height: border_box
                        .height
                        .saturating_sub(2 * thirds.top.saturating_add(thirds.bottom))
                        .max(0),
                };
                if inner.width > 0 && inner.height > 0 {
                    if radius > 0
                        && thirds.top == thirds.right
                        && thirds.top == thirds.bottom
                        && thirds.top == thirds.left
                    {
                        self.list
                            .commands
                            .push(DisplayCommand::RoundedRectBorder(DrawRoundedRectBorder {
                                x_px: inner.x,
                                y_px: inner.y,
                                width_px: inner.width,
                                height_px: inner.height,
                                radius_px: (radius - 2 * thirds.top).max(0),
                                border_width_px: thirds.top,
                                color,
                            }));
                    } else {
                        if border.top > 0 {
                            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                                x_px: inner.x,
                                y_px: inner.y,
                                width_px: inner.width,
                                height_px: thirds.top,
                                color,
                            }));
                        }
                        if border.bottom > 0 && inner.height > thirds.top {
                            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                                x_px: inner.x,
                                y_px: inner.bottom().saturating_sub(thirds.bottom),
                                width_px: inner.width,
                                height_px: thirds.bottom,
                                color,
                            }));
                        }
                        let imid = inner
                            .height
                            .saturating_sub(thirds.top.saturating_add(thirds.bottom))
                            .max(0);
                        if imid > 0 {
                            if border.left > 0 {
                                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                                    x_px: inner.x,
                                    y_px: inner.y.saturating_add(thirds.top),
                                    width_px: thirds.left,
                                    height_px: imid,
                                    color,
                                }));
                            }
                            if border.right > 0 {
                                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                                    x_px: inner.right().saturating_sub(thirds.right),
                                    y_px: inner.y.saturating_add(thirds.top),
                                    width_px: thirds.right,
                                    height_px: imid,
                                    color,
                                }));
                            }
                        }
                    }
                }
                return;
            }
            let all_solid_or_zero = side_styles
                .iter()
                .zip(widths.iter())
                .all(|(st, w)| {
                    *w <= 0
                        || matches!(
                            st,
                            crate::style::BorderStyle::Solid
                                | crate::style::BorderStyle::Groove
                                | crate::style::BorderStyle::Ridge
                                | crate::style::BorderStyle::Inset
                                | crate::style::BorderStyle::Outset
                        )
                });
            if !all_solid_or_zero {
                return;
            }
        }

        if colors_vary {
            // css-backgrounds-3 section 3.1: the per-side colours — the four
            // bands (the corners approximate the diagonal split; the exact
            // trapezoids are the follow-up). The acid2's nose triangles get
            // their four colours this way.
            let bw_top = border.top.max(0);
            let bw_bottom = border.bottom.max(0);
            let bw_left = border.left.max(0);
            let bw_right = border.right.max(0);
            // css-backgrounds-3 section 3.1: the four-colour border —
            // per-pixel nearest-edge band assignment rasterises the CSS
            // trapezoids/triangles (the diagonal corner split) into one
            // image drawn once.
            let rw = border_box.width.max(1).min(2048) as usize;
            let rh = border_box.height.max(1).min(2048) as usize;
            let bws = [
                border.top.max(0),
                border.right.max(0),
                border.bottom.max(0),
                border.left.max(0),
            ];
            let colors = [
                side_color(0),
                side_color(1),
                side_color(2),
                side_color(3),
            ];



            let mut data = vec![0u8; rw * rh * 4];
            for py in 0..rh {
                for px in 0..rw {
                    let dt = py as i32;
                    let dr = rw as i32 - 1 - px as i32;
                    let db = rh as i32 - 1 - py as i32;
                    let dl = px as i32;
                    // Only sides with a width claim their corner: a
                    // zero-width side would win the nearest-edge contest
                    // and paint nothing, erasing the neighbouring band
                    // near the corners (the acid2 teeth: the em's
                    // left/right borders are 0 — the yellow top band must
                    // span the full width). The claim ALSO requires the
                    // pixel to be INSIDE the side's band (d < bws): the
                    // boundary pixels (d == bws) belong to no border and
                    // stay transparent — the nose triangles' hollow centre
                    // must show the box behind them (the red square).
                    let mut side = usize::MAX;
                    let mut dist = i32::MAX;
                    for (s, d) in [(0usize, dt), (1usize, dr), (2usize, db), (3usize, dl)] {
                        if bws[s] > 0 && d < bws[s] && d < dist {
                            side = s;
                            dist = d;
                        }
                    }
                    if side != usize::MAX && dist < bws[side] {
                        let c = colors[side];
                        let off = (py * rw + px) * 4;
                        data[off] = crate::image::premultiply(c.b, 255);
                        data[off + 1] = crate::image::premultiply(c.g, 255);
                        data[off + 2] = crate::image::premultiply(c.r, 255);
                        data[off + 3] = 255;
                    }
                }
            }
            if let Ok(image) =
                crate::image::Argb32Image::new(rw as u32, rh as u32, data)
            {
                self.list
                    .commands
                    .push(DisplayCommand::Image(DrawImage {
                        x_px: border_box.x,
                        y_px: border_box.y,
                        width_px: border_box.width,
                        height_px: border_box.height,
                        opacity: 255,
                        image: std::sync::Arc::new(image),
                    }));
            }
            return;
        }

        if border.top == border.right
            && border.top == border.bottom
            && border.top == border.left
            && border.top > 0
        {
            self.list
                .commands
                .push(DisplayCommand::RoundedRectBorder(DrawRoundedRectBorder {
                    x_px: border_box.x,
                    y_px: border_box.y,
                    width_px: border_box.width,
                    height_px: border_box.height,
                    radius_px: Self::effective_border_radius_px(
                        style,
                        border_box.width,
                        border_box.height,
                    ),
                    border_width_px: border.top,
                    color,
                }));
            return;
        }

        if border.top > 0 {
            // A lone top border on a box with rounded top corners is a
            // decorative arc (wings, eyebrows): the band follows the corner
            // curves. Radii resolve per CSS: px value or a percentage of the
            // box's own width (horizontal) / height (vertical), then clamped
            // so adjacent corners fit.
            let arc_radii = if border.left == 0
                && border.right == 0
                && border.bottom == 0
                && (style.border_radius_px > 0 || style.border_radius_percent.is_some())
            {
                let w = border_box.width.max(0) as f32;
                let h = border_box.height.max(0) as f32;
                let px = style.border_radius_px as f32;
                let mut rx = px.max(
                    style
                        .border_radius_percent
                        .map(|p| p * w / 100.0)
                        .unwrap_or(0.0),
                );
                let mut ry = px.max(
                    style
                        .border_radius_percent
                        .map(|p| p * h / 100.0)
                        .unwrap_or(0.0),
                );
                let fit = (w / (2.0 * rx)).min(1.0).min(h / (2.0 * ry)).min(1.0);
                rx = (rx * fit).min(w / 2.0);
                ry = (ry * fit).min(h);
                Some((rx, ry))
            } else {
                None
            };
            if let Some((rx, ry)) = arc_radii.filter(|(rx, ry)| *rx > 0.0 && *ry > 0.0) {
                self.list
                    .commands
                    .push(DisplayCommand::ArcBorderTop(DrawArcBorderTop {
                        x_px: border_box.x,
                        y_px: border_box.y,
                        width_px: border_box.width,
                        radius_x_px: rx,
                        radius_y_px: ry,
                        border_width_px: border.top,
                        color,
                    }));
            } else {
                self.list.commands.push(DisplayCommand::Rect(DrawRect {
                    x_px: border_box.x,
                    y_px: border_box.y,
                    width_px: border_box.width,
                    height_px: border.top,
                    color,
                }));
            }
        }
        if border.bottom > 0 {
            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                x_px: border_box.x,
                y_px: border_box.bottom().saturating_sub(border.bottom),
                width_px: border_box.width,
                height_px: border.bottom,
                color,
            }));
        }

        let middle_height = border_box
            .height
            .saturating_sub(border.top.saturating_add(border.bottom))
            .max(0);
        if middle_height <= 0 {
            return;
        }

        if border.left > 0 {
            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                x_px: border_box.x,
                y_px: border_box.y.saturating_add(border.top),
                width_px: border.left,
                height_px: middle_height,
                color,
            }));
        }
        if border.right > 0 {
            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                x_px: border_box.right().saturating_sub(border.right),
                y_px: border_box.y.saturating_add(border.top),
                width_px: border.right,
                height_px: middle_height,
                color,
            }));
        }
    }

    /// Opens the element's `clip-path` polygon clip (if any) over the
    /// border box and remembers the command index, so the height patch can
    /// grow the box once the element's height resolves. clip-path shapes the
    /// element's own background too, hence the call before push_background.
    /// css-backgrounds-3 section 5.6: the nine-slice border image. The
    /// slice edges: numbers are pixels, negatives are percentages (x 1/100
    /// of the image dimension). Corners map 1:1; the edges stretch (the
    /// repeat/round/space tiling is the recorded follow-up). Returns false
    /// when the source is unavailable (the plain border paints).
    fn paint_border_image(
        &mut self,
        border_box: Rect,
        border: crate::geom::Edges,
        state: &crate::style::BorderImageState,
    ) -> bool {
        let Some(url) = &state.source_url else {
            return false;
        };
        let Some(image) = self.load_image(url).ok().flatten() else {
            return false;
        };
        let (t, r, b, l, fill) = state.slice;
        let resolve = |v: f32, dimension: u32| -> i32 {
            if v < 0.0 {
                (-v / 100.0 * dimension as f32).round() as i32
            } else {
                v.round() as i32
            }
        };
        let iw = image.width.max(1) as i32;
        let ih = image.height.max(1) as i32;
        let st = resolve(t, image.height.max(1)).clamp(0, ih / 2);
        let sr = resolve(r, image.width.max(1)).clamp(0, iw / 2);
        let sb = resolve(b, image.height.max(1)).clamp(0, ih / 2);
        let sl = resolve(l, image.width.max(1)).clamp(0, iw / 2);
        // The nine source regions (x, y, w, h).
        let src = [
            (0, 0, sl, st),
            (iw - sr, 0, sr, st),
            (0, ih - sb, sl, sb),
            (iw - sr, ih - sb, sr, sb),
            (sl, 0, iw - sl - sr, st),
            (sl, ih - sb, iw - sl - sr, sb),
            (0, st, sl, ih - st - sb),
            (iw - sr, st, sr, ih - st - sb),
            (sl, st, iw - sl - sr, ih - st - sb),
        ];
        let bt = border.top.max(0);
        let br = border.right.max(0);
        let bb = border.bottom.max(0);
        let bl = border.left.max(0);
        // The nine target regions.
        let mid_w = border_box.width - bl - br;
        let mid_h = border_box.height - bt - bb;
        let dst = [
            (border_box.x, border_box.y, bl, bt),
            (border_box.x + border_box.width - br, border_box.y, br, bt),
            (border_box.x, border_box.y + border_box.height - bb, bl, bb),
            (
                border_box.x + border_box.width - br,
                border_box.y + border_box.height - bb,
                br,
                bb,
            ),
            (border_box.x + bl, border_box.y, mid_w, bt),
            (border_box.x + bl, border_box.y + border_box.height - bb, mid_w, bb),
            (border_box.x, border_box.y + bt, bl, mid_h),
            (
                border_box.x + border_box.width - br,
                border_box.y + bt,
                br,
                mid_h,
            ),
            (border_box.x + bl, border_box.y + bt, mid_w, mid_h),
        ];
        for (index, (sx, sy, sw, sh)) in src.iter().enumerate() {
            if *sw <= 0 || *sh <= 0 {
                continue;
            }
            let (dx, dy, dw, dh) = dst[index];
            if dw <= 0 || dh <= 0 {
                continue;
            }
            // The centre slice paints only with `fill`.
            if index == 8 && !fill {
                continue;
            }
            if let Some(sub) = crate::image::Argb32Image::crop(
                &image, *sx, *sy, *sw as u32, *sh as u32,
            ) {
                let sub = std::sync::Arc::new(sub);
                self.list
                    .commands
                    .push(DisplayCommand::Image(DrawImage {
                        x_px: dx,
                        y_px: dy,
                        width_px: dw,
                        height_px: dh,
                        opacity: 255,
                        image: sub,
                    }));
            }
        }
        true
    }

    fn push_clip_path(&mut self, border_box: Rect, style: &ComputedStyle) -> Option<usize> {
        let Some(points) = style.clip_path.as_ref() else {
            return None;
        };
        self.list
            .commands
            .push(DisplayCommand::PushPolygonClip(DrawPolygonClip {
                x_px: border_box.x,
                y_px: border_box.y,
                width_px: border_box.width,
                height_px: border_box.height,
                points: points.clone(),
            }));
        Some(self.list.commands.len() - 1)
    }

    /// Closes this box's clip-path polygon clip after its subtree. The index
    /// comes from push_clip_path, so a nested element can never close (or
    /// re-height) an ancestor's clip.
    fn pop_clip_path(&mut self, clip_index: Option<usize>) {
        if clip_index.is_some() {
            self.list.commands.push(DisplayCommand::PopPolygonClip);
        }
    }

    /// Grows this box's clip-path polygon clip to its final border height:
    /// percent vertices resolve against it, and the clip was pushed with the
    /// placeholder height.
    fn patch_clip_path_height(&mut self, clip_index: Option<usize>, height_px: i32) {
        let Some(index) = clip_index else {
            return;
        };
        if let Some(DisplayCommand::PushPolygonClip(clip)) = self.list.commands.get_mut(index) {
            clip.height_px = height_px;
        }
    }

    fn push_background(
        &mut self,
        border_box: Rect,
        style: &ComputedStyle,
        height_px: i32,
    ) -> Option<usize> {
        if border_box.width <= 0 {
            return None;
        }

        // backdrop-filter: blur --?the frosted-glass command goes FIRST (it
        // blurs what is already painted beneath), before shadows/background.
        if let Some(blur) = style.backdrop_blur_px {
            let idx = self.list.commands.len();
            self.list
                .commands
                .push(DisplayCommand::BackdropBlur(DrawBackdropBlur {
                    x_px: border_box.x,
                    y_px: border_box.y,
                    width_px: border_box.width,
                    height_px: border_box.height,
                    radius_px: blur.round().max(1.0) as i32,
                }));
            self.shadow_patch_indices.push(idx);
        }

        // Box shadows paint behind the element: layered rounded rects
        // approximating the blur, offset/spread-expanded. The box height is
        // still unknown here (0) --?set_background_height patches the layers.
        if !style.box_shadows.is_empty() {
            let radius =
                Self::effective_border_radius_px(style, border_box.width, border_box.width);
            for shadow in &style.box_shadows {
                let layers = 4;
                for i in 0..layers {
                    let frac = (i as f32 + 1.0) / layers as f32;
                    let spread = shadow.spread_px + shadow.blur_px * frac * 0.7;
                    let alpha = ((shadow.color.a as f32) * 0.30).round().clamp(0.0, 255.0) as u8;
                    let color = crate::geom::Color {
                        a: alpha,
                        ..shadow.color
                    };
                    let x = border_box.x as f32 + shadow.x_px - spread;
                    let y = border_box.y as f32 + shadow.y_px - spread;
                    let w = border_box.width as f32 + 2.0 * spread;
                    let h = border_box.height as f32 + 2.0 * spread;
                    let layer_radius = radius as f32 + spread;
                    let (ix, iy, iw, ih) = (
                        x.round() as i32,
                        y.round() as i32,
                        w.round().max(0.0) as i32,
                        h.round().max(0.0) as i32,
                    );
                    let idx = self.list.commands.len();
                    if layer_radius > 0.0 {
                        self.list
                            .commands
                            .push(DisplayCommand::RoundedRect(DrawRoundedRect {
                                x_px: ix,
                                y_px: iy,
                                width_px: iw,
                                height_px: ih,
                                radius_px: layer_radius.round().max(1.0) as i32,
                                color,
                            }));
                    } else if iw > 0 && ih > 0 {
                        self.list
                            .commands
                            .push(DisplayCommand::Rect(DrawRect {
                                x_px: ix,
                                y_px: iy,
                                width_px: iw,
                                height_px: ih,
                                color,
                            }));
                    } else {
                        continue;
                    }
                    self.shadow_patch_indices.push(idx);
                }
            }
        }

        if let Some(gradient) = &style.background_gradient {
            let index = self.list.commands.len();
            let span = border_box.width.max(0) as f32;
            let stops = Self::resolve_gradient_stops(&gradient.stops, span);
            self.list
                .commands
                .push(DisplayCommand::LinearGradientRect(DrawLinearGradientRect {
                    x_px: border_box.x,
                    y_px: border_box.y,
                    width_px: border_box.width,
                    height_px,
                    direction: gradient.direction,
                    start_color: gradient.start,
                    end_color: gradient.end,
                    radius_px: Self::effective_border_radius_px(
                        style,
                        border_box.width,
                        border_box.width,
                    ),
                    stops,
                    stops_css: gradient.stops.clone(),
                    repeating: gradient.repeating,
                }));
            return Some(index);
        }

        if let Some(ref radial) = style.background_radial {
            let index = self.list.commands.len();
            let (radius_x, radius_y) = Self::resolve_radial_ending_shape(
                &radial,
                border_box.width.max(1),
                height_px.max(1),
            );
            let stops = Self::resolve_gradient_stops(&radial.stops, radius_x as f32);
            self.list
                .commands
                .push(DisplayCommand::RadialGradientRect(DrawRadialGradientRect {
                    x_px: border_box.x,
                    y_px: border_box.y,
                    width_px: border_box.width,
                    height_px,
                    center_x_pct: radial.center_x_pct,
                    center_y_pct: radial.center_y_pct,
                    radius_x_px: radius_x,
                    radius_y_px: radius_y,
                    size: radial.size,
                    stops,
                    stops_css: radial.stops.clone(),
                    repeating: radial.repeating,
                    radius_px: Self::effective_border_radius_px(
                        style,
                        border_box.width,
                        border_box.width,
                    ),
                }));
            return Some(index);
        }

        // The background image layer (css-images-3 section 2.1): one command;
        // the paint pass tiles it per background-repeat once the height is
        // final.
        if let Some(url) = &style.background_image_url {
            if std::env::var_os("OAB_IMG_DIAG").is_some() {
                eprintln!("[imgdiag] bg url={:?}", &url[..url.len().min(50)]);
            }
            let loaded = self.load_image(url).ok().flatten();
            if std::env::var_os("OAB_IMG_DIAG").is_some() {
                eprintln!(
                    "[imgdiag] loaded={} dims={:?}",
                    loaded.is_some(),
                    loaded.as_ref().map(|i| (i.width, i.height))
                );
            }
            if let Some(image) = loaded {
                // css-backgrounds-3 section 2: the background COLOUR paints
                // under the image layer — a transparent image must show the
                // declared colour (the acid2 chin: yellow + a fixed image).
                let color_index = if let Some(color) = style.background_color {
                    let index = self.list.commands.len();
                    self.list.commands.push(DisplayCommand::Rect(DrawRect {
                        x_px: border_box.x,
                        y_px: border_box.y,
                        width_px: border_box.width,
                        height_px,
                        color,
                    }));
                    self.bg_group_patch_indices.push(index);
                    Some(index)
                } else {
                    None
                };
                let index = self.list.commands.len();
                let repeat = match style.background_repeat {
                    crate::style::BackgroundRepeat::Repeat => 0u8,
                    crate::style::BackgroundRepeat::NoRepeat => 1,
                    crate::style::BackgroundRepeat::RepeatX => 2,
                    crate::style::BackgroundRepeat::RepeatY => 3,
                };
                self.list
                    .commands
                    .push(DisplayCommand::BackgroundImage(DrawBackgroundImage {
                        x_px: border_box.x,
                        y_px: border_box.y,
                        width_px: border_box.width,
                        height_px,
                        repeat,
                        position: style.background_position,
                        position_px: style.background_position_px,
                        size: style.background_size,
                        origin: Self::background_box_rect_tuple(
                            style.background_origin,
                            border_box,
                            height_px,
                            style,
                        ),
                        clip: Self::background_box_rect_tuple(
                            style.background_clip,
                            border_box,
                            height_px,
                            style,
                        ),
                        attachment: match style.background_attachment {
                            crate::style::BackgroundAttachment::Fixed => 1,
                            _ => 0,
                        },
                        image,
                    }));
                self.bg_group_patch_indices.push(index);
                return color_index.or(Some(index));
            }
        }
        let Some(color) = style.background_color else {
            return None;
        };

        let index = self.list.commands.len();
        // The height is not known yet (set_background_height patches it), so a
        // percentage radius resolves against the width here and is re-derived
        // against min(width, height) once the final height lands.
        let radius_px = Self::effective_border_radius_px(style, border_box.width, border_box.width)
            .max(Self::effective_border_radius_px(style, border_box.width, height_px));
        if radius_px > 0 {
            self.list
                .commands
                .push(DisplayCommand::RoundedRect(DrawRoundedRect {
                    x_px: border_box.x,
                    y_px: border_box.y,
                    width_px: border_box.width,
                    height_px,
                    radius_px,
                    color,
                }));
        } else {
            self.list.commands.push(DisplayCommand::Rect(DrawRect {
                x_px: border_box.x,
                y_px: border_box.y,
                width_px: border_box.width,
                height_px,
                color,
            }));
        }
        Some(index)
    }

    /// The transform list for painting: the CSS animation's current frame
    /// when an animation is active, else the static transform. A paused
    /// animation evaluates its phase at the frozen clock; a resume continues
    /// from the frozen phase (`live - paused_total`).
    pub(crate) fn effective_transform(
        &mut self,
        element: Option<&Element>,
        style: &ComputedStyle,
    ) -> Vec<TransformFn> {
        let Some(anim) = &style.animation else {
            // css-transforms-2: the individual transform properties compose
            // BEFORE the transform list (the spec's translate-rotate-scale
            // order).
            let mut prefix: Vec<TransformFn> = Vec::new();
            if let Some((x, y)) = style.individual_translate {
                prefix.push(TransformFn::Translate {
                    x: x as f32,
                    y: y as f32,
                    x_percent: false,
                    y_percent: false,
                });
            }
            if let Some(radians) = style.individual_rotate {
                prefix.push(TransformFn::Rotate { radians });
            }
            if let Some((sx, sy)) = style.individual_scale {
                prefix.push(TransformFn::Scale { x: sx, y: sy });
            }
            if !prefix.is_empty() {
                let mut out = prefix;
                out.extend(style.transform.iter().cloned());
                return out;
            }
            // css-motion-1: the offset-path's point at the offset-distance
            // becomes the translate prefix.
            if let Some(points) = &style.offset_path {
                if points.len() >= 2 {
                    let dist = style.offset_distance_px;
                    let mut walked = 0.0f32;
                    let mut pos = points[0];
                    for w in points.windows(2) {
                        let (ax, ay) = w[0];
                        let (bx, by) = w[1];
                        let seg = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
                        if seg > 0.0 && walked + seg >= dist {
                            let t = (dist - walked) / seg;
                            pos = (ax + (bx - ax) * t, ay + (by - ay) * t);
                            break;
                        }
                        walked += seg;
                        pos = (bx, by);
                    }
                    let mut out = style.transform.clone();
                    out.push(TransformFn::Translate {
                        x: pos.0 - points[0].0,
                        y: pos.1 - points[0].1,
                        x_percent: false,
                        y_percent: false,
                    });
                    return out;
                }
            }
            return style.transform.clone();
        };
        // css-scroll-driven-1: the scroll()/view() timelines drive the
        // phase from the scroll clock (the page progress or the element's
        // viewport visibility), not the wall clock.
        if anim.timeline.is_some() {
            let progress = match anim.timeline {
                Some(crate::style::ScrollTimelineKind::View) => {
                    // The element's visibility progress: the fraction of the
                    // box inside the scrollport (css-scroll-driven-1's view
                    // progress; the element's own y tracks the scroll).
                    let key = element.map(crate::browser::element_fade_key_pub);
                    let (doc_y, height) = key
                        .and_then(|k| self.view_geometry.get(&k).copied())
                        .unwrap_or((0, 0));
                    let viewport_h = self.viewport.height_px.max(1);
                    // The element's viewport-relative top: its document y
                    // minus the approximated scroll offset (the scroll
                    // progress x a nominal scroll range - the precise doc
                    // height needs the layout's final cursor, which this
                    // pass computes).
                    let scroll_y = (self.scroll_progress
                        * ((doc_y + height) as f32).max(viewport_h as f32))
                    .clamp(0.0, (doc_y + height).max(1) as f32);
                    let visible_top = (doc_y as f32 - scroll_y).clamp(0.0, viewport_h as f32);
                    let visible_h = (height as f32).min(viewport_h as f32 - visible_top);
                    if visible_h <= 0.0 {
                        0.0
                    } else {
                        (visible_h / (viewport_h as f32)).clamp(0.0, 1.0)
                    }
                }
                _ => self.scroll_progress.clamp(0.0, 1.0),
            };
            let phase_ms = progress * anim.duration_s * 1000.0;
            return Self::animated_transform(anim, phase_ms);
        }
        let live_ms = anim_epoch_ms();
        let now_ms = match element.map(crate::browser::element_fade_key_pub) {
            Some(key) => {
                let clock = self.animation_clocks.get(&key);
                let (now_ms, event) = match (style.animation.as_ref().map(|a| a.paused), clock) {
                    (Some(true), Some(c)) if c.paused => (c.frozen_ms, None),
                    (Some(true), Some(c)) => {
                        let frozen = live_ms - c.paused_total_ms;
                        (frozen, Some(AnimationClockEvent::Pause { frozen_ms: frozen }))
                    }
                    (Some(true), None) => (live_ms, Some(AnimationClockEvent::Pause { frozen_ms: live_ms })),
                    (Some(false), Some(c)) if c.paused => {
                        let total = c.paused_total_ms + (live_ms - c.frozen_ms);
                        (live_ms - total, Some(AnimationClockEvent::Resume { paused_total_ms: total }))
                    }
                    (Some(false), Some(c)) => (live_ms - c.paused_total_ms, None),
                    (Some(false), None) => (live_ms, None),
                    (None, _) => (live_ms, None),
                };
                if let Some(event) = event {
                    self.clock_events.push((key.clone(), event));
                }
                if std::env::var_os("OAB_TRACE").is_some() {
                    eprintln!(
                        "[anim-clock] {:?} paused={:?} clock={:?} now={:.1} live={:.1}",
                        key, style.animation.as_ref().map(|a| a.paused), clock, now_ms, live_ms
                    );
                }
                now_ms
            }
            None => live_ms,
        };
        Self::animated_transform(anim, now_ms)
    }

    /// Applies css-transitions-1 interpolation to a computed style and records
    /// the element's new target values. Called from every style-resolution
    /// path that paints (block style cache and inline token collection).
    pub(crate) fn apply_style_transitions(&self, element: &Element, style: &mut ComputedStyle) {
        let key = element as *const Element as usize;
        let Some(&seq) = self.element_sequence.get(&key) else {
            return;
        };
        let has_flags = style.transition_bg_color
            || style.transition_color
            || style.transition_transform
            || style.transition_box_shadow;
        let has_active = {
            let state = self.transitions.borrow();
            state.active.keys().any(|(s, _)| *s == seq)
        };
        if has_flags || has_active {
            self.transitions.borrow_mut().update(seq, style);
        }
    }

    /// The element's computed style, cached across layouts while the DOM and
    /// the stylesheets are unchanged. Keyed by the bridge's stable snapshot id
    /// (`data-oab-seq`) when present: the host replaces the whole document
    /// tree every snapshot, so pointer keys would miss on every frame. Falls
    /// back to the element address for trees without the attribute (tests,
    /// static pages). The high bit namespaces seq keys away from pointers.
    pub(crate) fn cached_style(
        &mut self,
        el: &Element,
        parent_style: &ComputedStyle,
        ancestors: &[&Element],
    ) -> ComputedStyle {
        // (snapshot-stable id, attribute-content hash): the seq survives the
        // host's snapshot replacement; the hash invalidates on class/style
        // writes. Elements without the attribute (tests, static trees) fall
        // back to their address, which is stable within one layout pass.
        fn attr_hash(el: &Element) -> u64 {
            let mut hash: u64 = 0xcbf29ce484222325;
            for (name, value) in el.attributes.to_serialized_pairs() {
                for b in name.bytes().chain(value.bytes()) {
                    hash ^= u64::from(b);
                    hash = hash.wrapping_mul(0x100000001b3);
                }
                hash ^= 0xff;
                hash = hash.wrapping_mul(0x100000001b3);
            }
            hash
        }
        // The ancestor chain changes the style result (descendant
        // combinators match against it), so the chain's pointer
        // sequence is part of the key: a probe with a short chain
        // must not poison the full-chain compute (and vice versa).
        // The ancestors' :hover marker state joins the hash too: an
        // inherit-chain style (`.nose div:hover :before {
        // border-bottom-color: inherit }`) resolves against the
        // PARENT's hover-dependent color, and a pointer-only hash kept
        // serving the pre-hover style for the pseudo element.
        let mut chain_hash: u64 = 0x9e3779b97f4a7c15;
        for a in ancestors {
            chain_hash ^= *a as *const Element as usize as u64;
            if a.attributes
                .get("data-oab-hover")
                .map(|v| v == "1")
                .unwrap_or(false)
            {
                chain_hash ^= 0x686f76657231; // "hover1"
            }
            chain_hash = chain_hash.wrapping_mul(0x100000001b3);
        }
        let key = match el
            .attributes
            .get("data-oab-seq")
            .and_then(|s| s.parse::<u64>().ok())
        {
            Some(seq) => ((1u64 << 63) | seq, attr_hash(el).wrapping_mul(chain_hash | 1)),
            // No snapshot id: the address identifies the element, but the
            // attribute hash must still be part of the key -- host-side
            // transient attributes (the :hover marker) change style results
            // on the SAME element pointer, and a pointer-only key kept
            // serving the pre-hover style (hover did nothing).
            None => (el as *const Element as usize as u64, attr_hash(el).wrapping_mul(chain_hash | 1)),
        };
        if std::env::var_os("OAB_SEL_DIAG").is_some() {
            let anc_names: Vec<String> = ancestors
                .iter()
                .map(|a| a.name.clone())
                .collect();
            eprintln!(
                "[cachediag] el={} anc=[{}]",
                el.name,
                anc_names.join(",")
            );
        }
        let fade_key = crate::browser::element_fade_key_pub(el);
        let mut style = if let Some(cached) = self.style_cache.entries.get(&key) {
            cached.clone()
        } else {
            let style = self.styles.compute_style_in_viewport(
                el,
                parent_style,
                ancestors,
                self.viewport.width_px,
                self.viewport.height_px,
            );
            if std::env::var_os("OAB_SEL_DIAG").is_some() && el.name == "p" {
                let anc_names: Vec<String> = ancestors
                    .iter()
                    .map(|a| a.name.clone())
                    .collect();
                eprintln!(
                    "[cachediag] computed p pos={:?} anc=[{}] bg={:?}",
                    style.position, anc_names.join(","), style.background_color
                );
            }
            self.style_cache.entries.insert(key, style.clone());
            style
        };
        if std::env::var_os("OAB_SEL_DIAG").is_some() && el.name == "p" {
            eprintln!(
                "[usediag] p used pos={:?}",
                style.position
            );
        }
        self.apply_style_transitions(el, &mut style);
        // A running opacity fade overrides the element's computed opacity —
        // but only when transition-property includes opacity (css-transitions-1
        // section 2.1).
        if style.transition_opacity {
        if let Some(fade) = self.opacity_fades.get(&fade_key) {
            // The fade duration comes from the element's own `transition`
            // declaration (the detection cannot see stylesheet durations),
            // so game-driven flashes fade at their authored speed.
            let duration_s = if style.transition_opacity_s > 0.0 {
                style.transition_opacity_s
            } else {
                fade.duration_s
            };
            // css-transitions-1 sections 2.3/2.4: the declared timing function
            // and delay drive the fade (before the delay the value stays at
            // the start).
            let elapsed = (fade.start.elapsed().as_secs_f32()
                - style.transition_delay_s)
                .max(0.0);
            let t = (elapsed / duration_s.max(0.001)).clamp(0.0, 1.0);
            let eased = style.transition_timing.clone().ease(t);
            style.opacity = ((fade.from + (fade.to - fade.from) * eased) * 255.0).round() as u8;
            if std::env::var_os("OAB_CSS_DEBUG").is_some() {
                std::eprintln!("[fade-apply] t={:.2} opacity={}", t, style.opacity);
            }
        }
        }
        style
    }

    /// Evaluates the animation timeline: phase = elapsed / duration (mod 1),
    /// linearly interpolated between the surrounding stops. Transform lists
    /// with mismatched shapes snap to the later stop.
    fn animated_transform(anim: &crate::style::CssAnimation, now_clock_ms: f32) -> Vec<TransformFn> {
        let duration_ms = (anim.duration_s.max(0.001)) * 1000.0;
        let now_ms = now_clock_ms - anim.delay_s.max(0.0) * 1000.0;
        let phase = ((now_ms % duration_ms) + duration_ms) % duration_ms / duration_ms;
        let pct = phase * 100.0;
        let frames = &anim.frames;
        let first = frames.first().expect("resolved animations have >= 2 stops");
        let last = frames.last().expect("resolved animations have >= 2 stops");
        if pct <= first.0 {
            return Self::neutralized_from(&first.1, &last.1);
        }
        if pct >= last.0 {
            return last.1.clone();
        }
        for pair in frames.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if pct >= a.0 && pct <= b.0 {
                let raw = if b.0 > a.0 { (pct - a.0) / (b.0 - a.0) } else { 1.0 };
                // CSS applies the timing function to each keyframe segment;
                // without it every ease-in-out animation renders as a linear
                // triangle wave whose abrupt turnarounds read as jitter.
                let f = anim.timing.clone().ease(raw);
                let a_fns = Self::neutralized_from(&a.1, &b.1);
                return Self::lerp_transform_fns(&a_fns, &b.1, f);
            }
        }
        last.1.clone()
    }

    /// An empty transform list (the implicit animation start) turns into the
    /// neutral versions of the target functions: rotate--?°, translate--?,
    /// scale--?, matrix→identity --?so `@keyframes spin { to { rotate 360 } }`
    /// interpolates from the identity instead of snapping (the wheels stayed
    /// static without this).
    fn neutralized_from(from: &[TransformFn], to: &[TransformFn]) -> Vec<TransformFn> {
        if !from.is_empty() {
            return from.to_vec();
        }
        to.iter()
            .map(|f| match f {
                TransformFn::Scale { .. } => TransformFn::Scale { x: 1.0, y: 1.0 },
                TransformFn::Rotate { .. } => TransformFn::Rotate { radians: 0.0 },
                TransformFn::Matrix { .. } => {
                    TransformFn::Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
                }
                TransformFn::Translate {
                    x_percent, y_percent, ..
                } => TransformFn::Translate {
                    x: 0.0,
                    y: 0.0,
                    x_percent: *x_percent,
                    y_percent: *y_percent,
                },
            })
            .collect()
    }

    fn lerp_transform_fns(a: &[TransformFn], b: &[TransformFn], f: f32) -> Vec<TransformFn> {
        if a.len() != b.len() {
            return b.to_vec();
        }
        let mix = |x: f32, y: f32| x + (y - x) * f;
        let mut out = Vec::with_capacity(a.len());
        for (ta, tb) in a.iter().zip(b.iter()) {
            match (ta, tb) {
                (
                    TransformFn::Translate {
                        x: xa,
                        y: ya,
                        x_percent: xpa,
                        y_percent: ypa,
                    },
                    TransformFn::Translate {
                        x: xb,
                        y: yb,
                        x_percent: xpb,
                        y_percent: ypb,
                    },
                ) if xpa == xpb && ypa == ypb => {
                    out.push(TransformFn::Translate {
                        x: mix(*xa, *xb),
                        y: mix(*ya, *yb),
                        x_percent: *xpa,
                        y_percent: *ypa,
                    });
                }
                (TransformFn::Scale { x: xa, y: ya }, TransformFn::Scale { x: xb, y: yb }) => {
                    out.push(TransformFn::Scale { x: mix(*xa, *xb), y: mix(*ya, *yb) });
                }
                (TransformFn::Rotate { radians: ra }, TransformFn::Rotate { radians: rb }) => {
                    out.push(TransformFn::Rotate { radians: mix(*ra, *rb) });
                }
                _ => return b.to_vec(),
            }
        }
        out
    }

    /// Effective border radius: the px value, or a percentage of the smaller
    /// border-box dimension (`border-radius: 50%` on a square = circle).
    fn effective_border_radius_px(style: &ComputedStyle, width: i32, height: i32) -> i32 {
        let px = style.border_radius_px;
        let from_pct = style
            .border_radius_percent
            .map(|pct| {
                ((width.min(height).max(0) as f32) * (pct / 100.0)).round() as i32
            })
            .unwrap_or(0);
        px.max(from_pct)
    }

    /// Resolves gradient stop positions against the gradient-axis span.

    fn set_background_height(
        &mut self,
        index: usize,
        height_px: i32,
        style: &ComputedStyle,
        clip_index: Option<usize>,
        clip_path_index: Option<usize>,
    ) {
        // Shadow/backdrop layers were pushed with the placeholder height:
        // grow each by the final height delta before patching the background.
        for si in std::mem::take(&mut self.shadow_patch_indices) {
            match self.list.commands.get_mut(si) {
                Some(DisplayCommand::RoundedRect(r)) => {
                    r.height_px = r.height_px.max(0) + height_px.max(0);
                }
                Some(DisplayCommand::Rect(r)) => {
                    r.height_px = r.height_px.max(0) + height_px.max(0);
                }
                Some(DisplayCommand::BackdropBlur(r)) => {
                    r.height_px = r.height_px.max(0) + height_px.max(0);
                }
                _ => {}
            }
        }
        // The colour band under an image layer (and the image command
        // itself) were pushed with the placeholder height: set them all to
        // the final border height.
        for bi in std::mem::take(&mut self.bg_group_patch_indices) {
            match self.list.commands.get_mut(bi) {
                Some(DisplayCommand::Rect(r)) => r.height_px = height_px,
                Some(DisplayCommand::BackgroundImage(r)) => {
                    r.height_px = height_px;
                    // css-backgrounds-3 sections 2.7/2.8: the painting and
                    // positioning areas re-derive with the FINAL box height
                    // (the layout-time clip/origin carried a 0 height, which
                    // clipped every tile away). The colour+image group lands
                    // here through the colour command's index, so the image's
                    // areas must re-derive in this loop too — the index-keyed
                    // arm below only sees the colour command then.
                    let box_rect = crate::geom::Rect {
                        x: r.x_px,
                        y: r.y_px,
                        width: r.width_px,
                        height: r.height_px,
                    };
                    r.clip = Self::background_box_rect_tuple(
                        style.background_clip,
                        box_rect,
                        height_px,
                        style,
                    );
                    r.origin = Self::background_box_rect_tuple(
                        style.background_origin,
                        box_rect,
                        height_px,
                        style,
                    );
                }
                _ => {}
            }
        }
        // The element's own overflow:hidden clip: resize to the final
        // padding-box height (border height minus the border bands). The
        // placeholder may already be definite (a percent height resolves
        // before the children), so this is a SET, not a grow-by-delta.
        if let Some(ci) = clip_index {
            let clip_height = height_px
                .saturating_sub(style.border_width.top)
                .saturating_sub(style.border_width.bottom)
                .max(0);
            if let Some(DisplayCommand::PushClipRect(r)) = self.list.commands.get_mut(ci) {
                r.height_px = clip_height;
            }
        }
        // clip-path keeps the element's own background inside the shape, so
        // its clip grows with the border height (not the padding height).
        self.patch_clip_path_height(clip_path_index, height_px);
        let Some(cmd) = self.list.commands.get_mut(index) else {
            return;
        };

        match cmd {
            DisplayCommand::Rect(rect) => rect.height_px = height_px,
            DisplayCommand::RoundedRect(rect) => {
                rect.height_px = height_px;
                // The background command is created before the height is known;
                // re-derive a percentage radius now that both sides are final.
                rect.radius_px = Self::effective_border_radius_px(
                    style,
                    rect.width_px,
                    height_px,
                );
            }
            DisplayCommand::LinearGradientRect(rect) => {
                rect.height_px = height_px;
                rect.radius_px =
                    Self::effective_border_radius_px(style, rect.width_px, height_px);
                // Re-resolve stop positions against the final axis span.
                let span = match rect.direction {
                    crate::style::GradientDirection::TopToBottom
                    | crate::style::GradientDirection::BottomToTop => height_px as f32,
                    crate::style::GradientDirection::LeftToRight
                    | crate::style::GradientDirection::RightToLeft => rect.width_px as f32,
                    // css-images-3 section 3.1: the gradient line's length is
                    // |W*sin A| + |H*cos A|; corner directions resolve their
                    // angle from the box first.
                    crate::style::GradientDirection::Angle(deg) => {
                        let a = deg.to_radians();
                        rect.width_px as f32 * a.sin().abs()
                            + height_px as f32 * a.cos().abs()
                    }
                    crate::style::GradientDirection::Corner { x, y } => {
                        let a = crate::style::corner_gradient_angle(
                            x, y, rect.width_px, height_px,
                        )
                        .to_radians();
                        rect.width_px as f32 * a.sin().abs()
                            + height_px as f32 * a.cos().abs()
                    }
                }
                .max(0.0);
                rect.stops = Self::resolve_gradient_stops(&rect.stops_css, span);
            }
            DisplayCommand::RadialGradientRect(rect) => {
                rect.height_px = height_px;
                rect.radius_px =
                    Self::effective_border_radius_px(style, rect.width_px, height_px);
                let (radius_x, radius_y) = Self::resolve_radial_shape_for(
                    rect.size,
                    rect.center_x_pct,
                    rect.center_y_pct,
                    rect.width_px.max(1),
                    height_px.max(1),
                );
                rect.radius_x_px = radius_x;
                rect.radius_y_px = radius_y;
                rect.stops =
                    Self::resolve_gradient_stops(&rect.stops_css, radius_x as f32);
            }
            DisplayCommand::BackdropBlur(rect) => {
                rect.height_px = height_px;
            }
            // The background image layer tiles at paint time from the final
            // box height.
            DisplayCommand::BackgroundImage(rect) => {
                rect.height_px = height_px;
                // css-backgrounds-3 sections 2.7/2.8: the painting and
                // positioning areas re-derive with the FINAL box height
                // (the layout-time clip/origin carried a 0 height, which
                // clipped every tile away).
                let box_rect = crate::geom::Rect {
                    x: rect.x_px,
                    y: rect.y_px,
                    width: rect.width_px,
                    height: rect.height_px,
                };
                rect.clip = Self::background_box_rect_tuple(
                    style.background_clip,
                    box_rect,
                    rect.height_px,
                    style,
                );
                rect.origin = Self::background_box_rect_tuple(
                    style.background_origin,
                    box_rect,
                    rect.height_px,
                    style,
                );
            }
            _ => {}
        }
    }
    /// The ending shape's radii (css-images-3 section 3.2.1) for a gradient
    /// box of W x H. Ellipse corner extents scale the side distances by sqrt(2)
    /// (the same aspect ratio as the side-based shape, through the corner);
    /// circle corner extents are the corner distance itself.
    fn resolve_radial_ending_shape(
        radial: &crate::style::RadialGradient,
        box_w: i32,
        box_h: i32,
    ) -> (i32, i32) {
        Self::resolve_radial_shape_for(
            radial.size,
            radial.center_x_pct,
            radial.center_y_pct,
            box_w,
            box_h,
        )
    }

    fn resolve_radial_shape_for(
        size: crate::style::RadialSize,
        center_x_pct: f32,
        center_y_pct: f32,
        box_w: i32,
        box_h: i32,
    ) -> (i32, i32) {
        use crate::style::{RadialExtent, RadialSize};
        let w = box_w.max(1) as f32;
        let h = box_h.max(1) as f32;
        let cx = (w * center_x_pct / 100.0).clamp(0.0, w);
        let cy = (h * center_y_pct / 100.0).clamp(0.0, h);
        let rx_far = cx.max(w - cx).max(1.0);
        let ry_far = cy.max(h - cy).max(1.0);
        let rx_close = cx.min(w - cx).max(1.0);
        let ry_close = cy.min(h - cy).max(1.0);
        let to_px = |rx: f32, ry: f32| -> (i32, i32) {
            (rx.round().max(1.0) as i32, ry.round().max(1.0) as i32)
        };
        match size {
            RadialSize::Circle(r) => {
                let r = r.max(1.0);
                (r.round() as i32, r.round() as i32)
            }
            RadialSize::Ellipse(rx, ry) => to_px(rx.max(1.0), ry.max(1.0)),
            RadialSize::Extent { extent, circle } => match (extent, circle) {
                (RadialExtent::ClosestSide, true) => {
                    let r = rx_close.min(ry_close);
                    to_px(r, r)
                }
                (RadialExtent::FarthestSide, true) => {
                    let r = rx_far.max(ry_far);
                    to_px(r, r)
                }
                (RadialExtent::ClosestCorner, true) => {
                    let r = (rx_close * rx_close + ry_close * ry_close).sqrt();
                    to_px(r, r)
                }
                (RadialExtent::FarthestCorner, true) => {
                    let r = (rx_far * rx_far + ry_far * ry_far).sqrt();
                    to_px(r, r)
                }
                (RadialExtent::ClosestSide, false) => to_px(rx_close, ry_close),
                (RadialExtent::FarthestSide, false) => to_px(rx_far, ry_far),
                // The corner extents keep the side-based aspect and pass
                // through the corner: both radii scale by sqrt(2).
                (RadialExtent::ClosestCorner, false) => to_px(
                    rx_close * std::f32::consts::SQRT_2,
                    ry_close * std::f32::consts::SQRT_2,
                ),
                (RadialExtent::FarthestCorner, false) => to_px(
                    rx_far * std::f32::consts::SQRT_2,
                    ry_far * std::f32::consts::SQRT_2,
                ),
            },
        }
    }

    /// A background box edge rect (css-backgrounds-3 sections 2.7/2.8): the
    /// border/padding/content box of the background area.
    fn background_box_rect(
        edge: crate::style::BackgroundBox,
        border_box: Rect,
        height_px: i32,
        style: &ComputedStyle,
    ) -> Rect {
        use crate::style::BackgroundBox;
        let mut rect = Rect {
            x: border_box.x,
            y: border_box.y,
            width: border_box.width,
            height: border_box.height.max(height_px),
        };
        match edge {
            BackgroundBox::BorderBox => {}
            BackgroundBox::PaddingBox => {
                rect = rect.inset(style.border_width);
            }
            BackgroundBox::ContentBox => {
                rect = rect
                    .inset(style.border_width)
                    .inset(style.padding.resolve_px(rect.width));
            }
        }
        rect
    }

    fn background_box_rect_tuple(
        edge: crate::style::BackgroundBox,
        border_box: Rect,
        height_px: i32,
        style: &ComputedStyle,
    ) -> (i32, i32, i32, i32) {
        let rect = Self::background_box_rect(edge, border_box, height_px, style);
        (rect.x, rect.y, rect.width, rect.height)
    }

    fn resolve_gradient_stops(
        stops: &[crate::style::GradientStop],
        span: f32,
    ) -> Vec<(i32, Color)> {
        let resolve = |pos: Option<crate::style::GradientStopPos>| -> Option<f32> {
            match pos {
                Some(crate::style::GradientStopPos::Px(v)) => Some(v),
                Some(crate::style::GradientStopPos::Percent(p)) => Some(span * p / 100.0),
                None => None,
            }
        };
        let n = stops.len();
        // Pass 1: explicit positions; None stays unresolved for now.
        let mut positions: Vec<Option<f32>> = stops
            .iter()
            .map(|stop| resolve(stop.position))
            .collect();
        // Pass 2: auto stops interpolate between their resolved neighbours;
        // leading autos sit at 0, trailing autos at the full span.
        for i in 0..n {
            if positions[i].is_some() {
                continue;
            }
            let prev = (0..i).rev().find_map(|j| positions[j].map(|v| (j, v)));
            let next = (i + 1..n).find_map(|j| positions[j].map(|v| (j, v)));
            let v = match (prev, next) {
                (Some((ja, a)), Some((jb, b))) => {
                    let f = (i - ja) as f32 / ((jb - ja) as f32).max(1.0);
                    a + (b - a) * f
                }
                // A trailing auto sits at the gradient line's end (CSS
                // Images 3 section 3.2), never before its predecessor.
                (Some((_, a)), None) => span.max(a),
                (None, Some(_)) => 0.0,
                (None, None) => {
                    if n <= 1 {
                        0.0
                    } else {
                        span * (i as f32) / ((n - 1) as f32)
                    }
                }
            };
            positions[i] = Some(v);
        }
        // Section 3.4.3 rule 2: a stop positioned before an earlier one
        // clamps to the largest earlier position (a later stop never paints
        // first — sorting would reorder the colors instead).
        let mut clamped: Vec<f32> = Vec::with_capacity(positions.len());
        for pos in positions.iter().flatten() {
            let v = clamped.last().map(|prev| prev.max(*pos)).unwrap_or(*pos);
            clamped.push(v);
        }
        positions
            .iter()
            .zip(clamped.iter())
            .zip(stops.iter())
            .map(|((_, clamped), stop)| ((*clamped).round() as i32, stop.color))
            .collect()
    }
}
#[cfg(test)]
mod tests;
pub mod bidi;