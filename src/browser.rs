use crate::app::TickResult;
use crate::css::Stylesheet;
use crate::debug;
use crate::dom::Document;
use crate::render::{DisplayCommand, DisplayList, LinkHitRegion, Painter, Viewport};
use crate::resources::{NoResources, ResourceLoader, ResourceManager};
use crate::style::StyleComputer;
use crate::url::Url;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod js_host;
pub(crate) mod render_helpers;
mod url_loader;

/// One running `transition: opacity` fade, keyed by the element's document
/// order index (stable between same-structure tree revisions).
#[derive(Clone, Copy, Debug)]
pub struct OpacityFade {
    pub from: f32,
    pub to: f32,
    pub start: Instant,
    pub duration_s: f32,
}

/// css-transitions-1: a running background-color transition (the layout
/// interpolates the resolved fill color).
pub struct ColorFade {
    pub from: crate::geom::Color,
    pub to: crate::geom::Color,
    pub start: Instant,
    pub duration_s: f32,
}

/// Compares the previous and the new tree element-by-element in document
/// order and records an opacity fade wherever a `transition: opacity`
/// element's computed opacity changed. Elements whose computed opacity is
/// unchanged (or absent on either side) are skipped, and an element that
/// disappeared cancels its fade.
pub(crate) fn detect_opacity_transitions(
    old: &Document,
    new: &Document,
    transitions: &mut HashMap<String, OpacityFade>,
) {
    // Both sides key fades by the element identifier (tag#id.class) --?the
    // layout resolves the same key from the element, sidestepping the
    // document-order alignment problem (the semantic walk and the raw tree
    // walk count inline elements differently).
    let old_ops = collect_body_opacities(old);
    let new_ops = collect_body_opacities(new);

    for (key, new_op) in &new_ops {
        let from = old_ops.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
        let Some(from) = from else {
            transitions.remove(key);
            continue;
        };
        if (from - new_op).abs() < 0.01 {
            // Unchanged across this revision: a running fade keeps going
            // (its inline value already reached the target).
            continue;
        }
        transitions.insert(
            key.clone(),
            OpacityFade {
                from,
                to: *new_op,
                start: Instant::now(),
                duration_s: 1.0,
            },
        );
    }
}

/// css-transitions-1: background-color changes start a color fade keyed by
/// the element identifier (the same keying the opacity fades use).
pub(crate) fn detect_bg_color_transitions(
    old: &Document,
    new: &Document,
    fades: &mut HashMap<String, ColorFade>,
) {
    let old_colors = collect_body_bg_colors(old);
    let new_colors = collect_body_bg_colors(new);
    for (key, new_color) in &new_colors {
        let from = old_colors
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| *v);
        let Some(from) = from else {
            fades.remove(key);
            continue;
        };
        if from == *new_color {
            continue;
        }
        fades.insert(
            key.clone(),
            ColorFade {
                from,
                to: *new_color,
                start: Instant::now(),
                duration_s: 1.0,
            },
        );
    }
}

/// The body subtree's inline background-colors keyed by the element
/// identifier (mirrors collect_body_opacities' walk).
fn collect_body_bg_colors(document: &Document) -> Vec<(String, crate::geom::Color)> {
    let html = document.root.children.iter().find_map(|child| match child {
        crate::dom::Node::Element(el) if el.name == "html" => Some(el),
        _ => None,
    });
    let Some(html) = html else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let body = html.children.iter().find_map(|child| match child {
        crate::dom::Node::Element(el) if el.name == "body" => Some(el),
        _ => None,
    });
    let Some(body) = body else {
        return Vec::new();
    };
    fn walk(element: &crate::dom::Element, out: &mut Vec<(String, crate::geom::Color)>) {
        if let Some(style) = element.attributes.get("style") {
            for decl in style.split(';') {
                let Some((name, value)) = decl.split_once(':') else {
                    continue;
                };
                if name.trim().eq_ignore_ascii_case("background-color") {
                    if let Some(color) = crate::style::parse_css_color(value.trim()) {
                        out.push((element_fade_key(element), color));
                    }
                }
            }
        }
        for child in &element.children {
            if let crate::dom::Node::Element(el) = child {
                walk(el, out);
            }
        }
    }
    walk(body, &mut out);
    out
}

/// The element identifier for fade keying: tag, then #id, then .class.
pub fn element_fade_key_pub(element: &crate::dom::Element) -> String {
    element_fade_key(element)
}

fn element_fade_key(element: &crate::dom::Element) -> String {
    let mut key = element.name.clone();
    // id and class live in dedicated fields, not the attributes map.
    if let Some(id) = &element.attributes.id {
        key.push('#');
        key.push_str(id);
    }
    for cls in &element.attributes.classes {
        key.push('.');
        key.push_str(cls);
    }
    key
}

/// The body subtree's inline opacities keyed by the element identifier --?/// mirrors the layout walk's element enumeration (html children, then the
/// body's descendants; the head's metadata children are not walked).
fn collect_body_opacities(document: &Document) -> Vec<(String, f32)> {
    let html = document.root.children.iter().find_map(|child| match child {
        crate::dom::Node::Element(el) if el.name == "html" => Some(el),
        _ => None,
    });
    let Some(html) = html else {
        return Vec::new();
    };
    // Mirror the layout walk EXACTLY: it enumerates the html's children
    // (head, body --?the head itself is counted but its metadata children
    // are not walked) and then every element in the body subtree.
    let mut out = Vec::new();
    for child in &html.children {
        if let crate::dom::Node::Element(el) = child {
            out.push((element_fade_key(el), inline_opacity(el).unwrap_or(1.0).clamp(0.0, 1.0)));
            if el.name == "body" {
                for body_child in &el.children {
                    if let crate::dom::Node::Element(body_child) = body_child {
                        collect_body_element(body_child, &mut out);
                    }
                }
            }
        }
    }
    out
}

fn collect_body_element(
    element: &crate::dom::Element,
    out: &mut Vec<(String, f32)>,
) {
    out.push((
        element_fade_key(element),
        inline_opacity(element).unwrap_or(1.0).clamp(0.0, 1.0),
    ));
    for child in &element.children {
        if let crate::dom::Node::Element(child) = child {
            collect_body_element(child, out);
        }
    }
}

/// The inline `opacity: <n>` declaration, if present.
fn inline_opacity(element: &crate::dom::Element) -> Option<f32> {
    element
        .attributes
        .get("style")?
        .split(';')
        .find_map(|decl| {
            let decl = decl.trim();
            decl.strip_prefix("opacity")
                .and_then(|rest| rest.trim().strip_prefix(':'))
                .and_then(|v| v.trim().parse::<f32>().ok())
        })
        .map(|v| v.clamp(0.0, 1.0))
}
#[cfg(test)]
mod tests;

use self::render_helpers::{
    clip_against_stack, clip_rect_to_viewport, fill_linear_gradient_rect_clipped,
    polygon_clip_spans, rect_inside_polygon_clips,
};
use self::url_loader::{stylesheet_sources_from_loader, StylesheetSlot, UrlLoader};

const STYLES_DEBOUNCE: Duration = Duration::from_millis(80);

pub struct BrowserApp {
    title: String,
    document: Document,
    styles: StyleComputer,
    /// Cross-layout computed-style cache (cleared on DOM/CSS changes).
    style_cache: crate::layout::StyleCache,
    style_sources: Vec<StylesheetSource>,
    styles_viewport: Option<Viewport>,
    cached_layout: Option<CachedLayout>,
    scroll_y_px: i32,
    /// The #fragment from the initial target (css-viewport-1 section 6):
    /// applied once the first render has built the element rects.
    pending_fragment: Option<String>,
    /// The pre-composed tiled background images (the many-tile draw_image
    /// batching): keyed by (the source image address, the compose region's
    /// origin/size and the tile phase — the region is the painting area, so
    /// a fixed attachment's viewport-anchored grid stays correct).
    tile_composite_cache:
    std::collections::HashMap<(usize, i32, i32, i32, i32, i32, i32, i32), std::sync::Arc<crate::image::Argb32Image>>,
    url_loader: Option<UrlLoader>,
    base: Option<PageBase>,
    location: Option<PageLocation>,
    history: Vec<PageLocation>,
    resources: Option<ResourceManager>,
    styles_dirty: bool,
    last_stylesheet_change: Option<Instant>,
    js: Option<crate::jsbridge::JsBridge>,
    /// Active opacity fades: order index -> (from, to, start, duration s).
    /// Driven by `transition: opacity` declarations; the paint interpolates.
    opacity_transitions: HashMap<String, crate::browser::OpacityFade>,
    bg_color_fades: HashMap<String, crate::browser::ColorFade>,
    /// Per-element animation clocks (pause/resume), keyed by the element
    /// fade key. The engine reports play-state transitions via the layout
    /// output; the host folds them here so a paused animation keeps its
    /// phase and a resume continues from it.
    animation_clocks: HashMap<String, crate::layout::ElementClock>,
    /// Host-driven range-input values (element fade key -> value). The JS
    /// snapshot replaces the document every frame, so a drag's value is
    /// re-applied to each fresh tree; the engine reads the value attribute.
    slider_overrides: HashMap<String, f32>,
    /// The range input currently being dragged (element fade key).
    slider_drag: Option<String>,
    /// The range input under the pointer (hover highlight).
    slider_hover: Option<String>,
    /// A hover change pended a relayout: tick() turns it into a redraw.
    needs_redraw_after_hover: bool,
    /// Last pointer position in viewport CSS px (drives :hover).
    last_pointer_px: Option<(i32, i32)>,
    /// Document-order seqs of the :hover chain (the hit element and its
    /// ancestors), mirrored to the host tree as data-oab-hover.
    hover_chain: Vec<i32>,
    /// css-transitions-1: running property transitions (color/transform/
    /// box-shadow/background-color), shared with layout style resolution.
    transitions: std::cell::RefCell<crate::layout::TransitionState>,
    canvas_frames: Vec<Option<Arc<crate::image::Argb32Image>>>,
    js_page_started: Option<Instant>,
    /// Throttles the per-tick canvas GPU readback (animation pages would
    /// otherwise pull a full-frame readback every tick).
    last_canvas_probe: Option<Instant>,
    /// New canvas frames arrived and the cached display list needs its canvas
    /// image slots refreshed (or, when patching is impossible, a relayout).
    canvas_frames_dirty: bool,
    /// Readback reuse pool: two frames deep per canvas, so the N-2 slot is
    /// writable in place once the display list has moved past it.
    canvas_readback_pool: Vec<(Option<Arc<crate::image::Argb32Image>>, Option<Arc<crate::image::Argb32Image>>)>,
    /// The last accepted DOM snapshot: identical snapshots (a HUD rewriting
    /// unchanged values) skip the parse + tree replacement + layout
    /// invalidation entirely.
    last_dom_json: Option<String>,
    js_stable: bool,
    /// Page scripts run in the first render, once layout has produced
    /// element rects with the real text measurer (see render()).
    js_scripts_pending: bool,
    wait_ms: u64,
    /// Last viewport the host reported. The JS bridge reports it as
    /// `window.innerWidth/innerHeight`; page scripts read them while the
    /// document loads (before the first layout), so the host seeds it via
    /// `set_viewport` before the first tick.
    last_viewport: Viewport,
    paint_start: std::time::Instant,
}

struct CachedLayout {
    viewport: Viewport,
    display_list: DisplayList,
    link_regions: Vec<LinkHitRegion>,
    /// Hit-testable element boxes (document order) for :hover + fragment
    /// scrolling. Mirrors LayoutOutput.element_rects.
    element_rects: Vec<crate::layout::ElementRect>,
    /// css-scroll-snap-1: the document-space snap points (px).
    snap_points: Vec<i32>,
    snap_points_mandatory: Vec<i32>,
    scroll_padding_top_px: Option<i32>,
    scroll_snap_type_none: bool,
    /// css-scroll-anchoring-1: the overflow-anchor: none exclusion ranges.
    scroll_anchor_exclusions: Vec<(i32, i32)>,
    document_height_px: i32,
    canvas_background_color: Option<crate::geom::Color>,
    /// Display-list command that paints each canvas frame (usize::MAX when a
    /// canvas had no frame at layout time); parallel to canvas_frames.
    canvas_image_commands: Vec<usize>,
    /// The page carries CSS animations: relayout every frame to advance them.
    css_animations_active: bool,
    /// Painted range inputs (page-space), for the host's pointer handling.
    range_inputs: Vec<crate::layout::RangeInputHit>,
}

#[derive(Clone)]
enum PageBase {
    Url(Url),
    FileDir(std::path::PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PageLocation {
    Url(Url),
    File(std::path::PathBuf),
}

/// The document-order seq (matching the layout engine's element_sequence
/// numbering: elements and text both advance the counter) of the element
/// carrying `id` (or `name`), used for #fragment navigation.
fn fragment_target_seq(element: &crate::dom::Element, next: &mut i32, target: &str) -> Option<i32> {
    // Align with the layout's element_sequence numbering: the internal
    // __pseudo elements take no seq (the bridge's DOM has no nodes for
    // them).
    if element.name == "__pseudo" {
        return None;
    }
    let seq = *next;
    *next += 1;
    if element.attributes.id.as_deref() == Some(target)
        || element.attributes.get("name") == Some(target)
    {
        return Some(seq);
    }
    for child in &element.children {
        match child {
            crate::dom::Node::Element(child) => {
                if let Some(seq) = fragment_target_seq(child, next, target) {
                    return Some(seq);
                }
            }
            crate::dom::Node::Text(_) => *next += 1,
        }
    }
    None
}

/// The :hover chain (deepest hit element then each ancestor) for the pointer,
/// from the layout's hit-testable element boxes and the current document.
/// Deepest-in-DOM wins (the element rects are recorded in paint order, not
/// document order); fixed boxes use viewport coordinates, flow boxes use page
/// coordinates.
fn hover_chain_at(
    rects: &[crate::layout::ElementRect],
    document: &crate::dom::Document,
    scroll_y_px: i32,
    x: i32,
    y: i32,
) -> Vec<i32> {
    let mut candidates: Vec<i32> = Vec::new();
    for rect in rects {
        if !rect.hit_test {
            continue;
        }
        let hit_y = if rect.is_fixed {
            y
        } else {
            y.saturating_add(scroll_y_px)
        };
        if x >= rect.rect.x
            && x < rect.rect.right()
            && hit_y >= rect.rect.y
            && hit_y < rect.rect.bottom()
        {
            candidates.push(rect.seq);
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    fn walk(
        element: &crate::dom::Element,
        next: &mut i32,
        depth: usize,
        candidates: &[i32],
        stack: &mut Vec<i32>,
        best: &mut Option<(usize, Vec<i32>)>,
    ) {
        if element.name == "__pseudo" {
            return;
        }
        let seq = *next;
        *next += 1;
        stack.push(seq);
        if candidates.contains(&seq) && best.as_ref().is_none_or(|(d, _)| depth >= *d) {
            *best = Some((depth, stack.clone()));
        }
        for child in &element.children {
            match child {
                crate::dom::Node::Element(child) => {
                    walk(child, next, depth + 1, candidates, stack, best)
                }
                crate::dom::Node::Text(_) => *next += 1,
            }
        }
        stack.pop();
    }
    let mut best = None;
    let mut next = 1;
    let mut stack = Vec::new();
    walk(&document.root, &mut next, 0, &candidates, &mut stack, &mut best);
    best.map(|(_, chain)| chain).unwrap_or_default()
}

impl BrowserApp {
    pub fn from_file(path: &std::path::Path) -> Result<Self, String> {
        Self::from_file_with_viewport(path, None)
    }

    /// The file path with the viewport already known (the CLI parsed
    /// --width/--height). The viewport must exist before the page scripts
    /// run: they read window.innerWidth/innerHeight at load time.
    /// The URL bar: a fixed top bar (the refresh button + the URL input)
/// injected into every page (the web-browsing chrome). The bar's elements
/// carry the oab- ids the host intercepts (the refresh/reload + the Enter
/// navigation) before the page scripts see them.
fn inject_url_bar(document: &mut crate::dom::Document, url: &str) {
    let bar_style = "position:fixed;top:0;left:0;right:0;height:34px;background:#2d2d2d;z-index:2147483647;display:flex;align-items:center;padding:0 10px;gap:8px;font-family:sans-serif;font-size:14px;";
    let refresh_style = "width:28px;height:24px;background:#3d3d3d;color:#ddd;border:1px solid #555;border-radius:4px;cursor:pointer;font-size:16px;line-height:1;";
    let input_style = "flex:1;height:24px;background:#1e1e1e;color:#eee;border:1px solid #555;border-radius:4px;padding:0 8px;font-size:13px;outline:none;";
    let _ = (bar_style, refresh_style, input_style);
    let mut bar = crate::dom::Element {
        name: "div".to_owned(),
        attributes: Default::default(),
        children: Vec::new(),
    };
    bar.attributes.insert("id".to_owned(), "oab-urlbar".to_owned());
    let mut refresh = crate::dom::Element {
        name: "button".to_owned(),
        attributes: Default::default(),
        children: Vec::new(),
    };
    refresh.attributes.insert("id".to_owned(), "oab-refresh".to_owned());
    refresh.children.push(crate::dom::Node::Text("\u{27f3}".to_owned()));
    let mut input = crate::dom::Element {
        name: "input".to_owned(),
        attributes: Default::default(),
        children: Vec::new(),
    };
    input.attributes.insert("id".to_owned(), "oab-url".to_owned());
    input.attributes.insert("value".to_owned(), url.to_owned());
    bar.children.push(crate::dom::Node::Element(refresh));
    bar.children.push(crate::dom::Node::Element(input));
    // position:fixed renders at the top regardless of the DOM position;
    // appending as a root child avoids the html-inside-body nesting.
    document.root.children.push(crate::dom::Node::Element(bar));
}

pub fn from_file_with_viewport(
        path: &std::path::Path,
        viewport: Option<Viewport>,
    ) -> Result<Self, String> {
        let source = std::fs::read_to_string(path)
            .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
        if debug::enabled(debug::Target::Nav, debug::Level::Info) {
            let path_display = path.display().to_string();
            let path_display = debug::shorten(&path_display, 64);
            debug::log(
                debug::Target::Nav,
                debug::Level::Info,
                format_args!("open file={path_display} bytes={}", source.len()),
            );
        }
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Browser")
            .to_owned();
        let base_dir = path
            .parent()
            .map(std::path::Path::to_owned)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let resource_base = ResourceBase::FileDir(base_dir.clone());
        let mut app = Self::from_document_with_base(
            &title,
            crate::html::parse_document(&source),
            Some(resource_base),
            viewport,
        )?;
        app.base = Some(PageBase::FileDir(base_dir.clone()));
        app.location = Some(PageLocation::File(path.to_owned()));
        app.resources = Some(ResourceManager::from_file_dir(base_dir));
        Ok(app)
    }

    pub fn from_html(title: &str, html_source: &str) -> Result<Self, String> {
        Self::from_html_with_base(title, html_source, None)
    }

    pub fn from_url(url: &str) -> Result<Self, String> {
        let base_url = Url::parse(url)?;
        if debug::enabled(debug::Target::Nav, debug::Level::Info) {
            let url = debug::shorten(base_url.as_str(), 72);
            debug::log(debug::Target::Nav, debug::Level::Info, format_args!("open url={url}"));
        }
        let title = base_url.as_str().to_owned();
        let loading_document = crate::html::parse_document("<p>Loading...</p>");
        let styles = StyleComputer::empty();
        let loader = UrlLoader::new(base_url.clone())?;
        Ok(Self {
            title,
            document: loading_document,
            styles,
            style_sources: Vec::new(),
            styles_viewport: None,
            cached_layout: None,
            scroll_y_px: 0,
            pending_fragment: None,
            tile_composite_cache: std::collections::HashMap::new(),
            url_loader: Some(loader),
            base: Some(PageBase::Url(base_url.clone())),
            location: Some(PageLocation::Url(base_url.clone())),
            history: Vec::new(),
            resources: Some(ResourceManager::from_url(base_url)),
            styles_dirty: false,
            last_stylesheet_change: None,
            js: None,
            opacity_transitions: HashMap::new(),
            bg_color_fades: HashMap::new(),
            animation_clocks: HashMap::new(),
            slider_overrides: HashMap::new(),
            slider_drag: None,
            slider_hover: None,
            needs_redraw_after_hover: false,
            last_pointer_px: None,
            hover_chain: Vec::new(),
            transitions: std::cell::RefCell::new(crate::layout::TransitionState::new()),
            canvas_frames: Vec::new(),
            js_page_started: None,
            last_canvas_probe: None,
            canvas_frames_dirty: false,
            canvas_readback_pool: Vec::new(),
            last_dom_json: None,
            js_stable: true,
            js_scripts_pending: false,
            style_cache: crate::layout::StyleCache::new(),
            wait_ms: 0,
            last_viewport: Viewport { width_px: 1024, height_px: 768 },
            paint_start: std::time::Instant::now(),
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The current document (includes JS-driven DOM updates once the bridge
    /// is active).
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// Latest canvas backing stores, indexed in document order.
    pub fn canvas_frames(&self) -> &[Option<Arc<crate::image::Argb32Image>>] {
        &self.canvas_frames
    }

    /// Maximum time the screenshot path waits for JS animation to settle
    /// after a page load (the `--wait-ms` CLI budget). 0 disables waiting.
    pub fn set_wait_ms(&mut self, wait_ms: u64) {
        self.wait_ms = wait_ms;
    }

    /// Sets the #fragment to scroll to once the first render has built the
    /// element rects (css-viewport-1 section 6: the fragment navigation).
    pub fn set_pending_fragment(&mut self, fragment: Option<String>) {
        self.pending_fragment = fragment;
    }

    /// The viewport the app currently renders against (the test hooks'
    /// pointer events must use the same space the hit-test compares).
    pub fn current_viewport(&self) -> crate::render::Viewport {
        self.last_viewport
    }

    /// Records the viewport the host is rendering at and forwards it to the
    /// JS bridge (`window.innerWidth/innerHeight`). Called by the runners
    /// before the first tick so page scripts see real values while the
    /// document loads, and on every render so resizes propagate.
    /// Forwards one element's host-computed style to the JS bridge, so page
    /// scripts' `getComputedStyle` sees the stylesheet's resolved values (the
    /// bridge only knows the inline declarations on its own). `seq` is the
    /// element's document-order node number the bridge assigned when the
    /// document JSON was built.
    pub fn set_computed_style(&mut self, seq: i32, json: &str) -> bool {
        let Some(js) = &self.js else {
            return false;
        };
        js.set_computed_style(seq, json)
    }

fn css_length_px(l: &crate::style::CssLength) -> i32 {
        match l {
            crate::style::CssLength::Px(v) => *v,
            _ => 0,
        }
    }

    /// css-values-3 section 5.1.1: the em in the computed padding/margin
    /// resolves against the element's font-size (the getComputedStyle's
    /// used value; the percentages keep the 0 placeholder here — the
    /// percentage's used value needs the containing block).
    fn css_length_px_with_font(l: &crate::style::CssLength, font_px: i32) -> i32 {
        match l {
            crate::style::CssLength::Px(v) => *v,
            crate::style::CssLength::Em(f) => (f * font_px as f32).round() as i32,
            _ => 0,
        }
    }

    /// Network/cssom: push each element's host-computed style to the
    // bridge, keyed by the bridge's node seq (the same pre-order + text
    // counting as the bridge's document JSON build).
    pub fn sync_computed_styles(&mut self) {
        eprintln!("[cs-host] sync_computed_styles entered");
        let viewport = self.last_viewport;
        let mut next_seq: i32 = 1;
        let mut ancestors: Vec<&crate::dom::Element> = Vec::new();
        let Some(js) = &self.js else {
            return;
        };
        // The root's parent style: the layout's own root defaults.
        let root_style = crate::style::ComputedStyle::root_defaults();
        Self::sync_walk(
            &self.document.root,
            &mut next_seq,
            &mut ancestors,
            &root_style,
            &self.styles,
            viewport,
            js,
        );
    }

    /// The immutable variant: callable while self.js is borrowed (the
    /// pre-script sync in the js_host load path).
    pub fn sync_computed_styles_with(&self, js: &crate::jsbridge::JsBridge) {
        let viewport = self.last_viewport;
        let mut next_seq: i32 = 1;
        let mut ancestors: Vec<&crate::dom::Element> = Vec::new();
        let root_style = crate::style::ComputedStyle::root_defaults();
        Self::sync_walk(
            &self.document.root,
            &mut next_seq,
            &mut ancestors,
            &root_style,
            &self.styles,
            viewport,
            js,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_walk<'a>(
        element: &'a crate::dom::Element,
        next_seq: &mut i32,
        ancestors: &mut Vec<&'a crate::dom::Element>,
        parent_style: &crate::style::ComputedStyle,
        styles: &crate::style::StyleComputer,
        viewport: crate::render::Viewport,
        js: &crate::jsbridge::JsBridge,
    ) {
        // The __hseq space is elements-only and excludes the layout-internal
        // __pseudo elements (the bridge's DOM snapshot never carries them):
        // skipping them keeps the computed-style keys aligned with the
        // bridge's nodeSeq/__hseq numbering.
        if element.name == "__pseudo" {
            return;
        }
        let seq = *next_seq;
        *next_seq += 1;
        ancestors.push(element);
        // The ancestor slice for the element's OWN matching excludes the
        // element (the layout path's convention): ancestor-dependent
        // pseudo-classes (:first-child/:last-child/:only-child) read the
        // parent as ancestors.last().
        let own_ancestors = &ancestors[..ancestors.len() - 1];
        let style = styles.compute_style_in_viewport(
            element,
            parent_style,
            own_ancestors,
            viewport.width_px,
            viewport.height_px,
        );
        // The key fields the pages read via getComputedStyle.
        let display = match style.display {
            crate::style::Display::Block => "block",
            crate::style::Display::Inline => "inline",
            crate::style::Display::None => "none",
            crate::style::Display::InlineBlock => "inline-block",
            crate::style::Display::InlineFlex => "inline-flex",
            crate::style::Display::Flex => "flex",
            crate::style::Display::Table => "table",
            crate::style::Display::TableRow => "table-row",
            crate::style::Display::TableCell => "table-cell",
crate::style::Display::ListItem => "list-item",
            crate::style::Display::Grid => "grid",
            crate::style::Display::Contents => "contents",
            _ => "block",
        };
        let weight = style.font_weight;
        // css-color-4: the color as rgb()/rgba() (the alpha < 255).
        let cc = &style.color;
        let color_str = if cc.a == 255 {
            format!("rgb({},{},{})", cc.r, cc.g, cc.b)
        } else {
            format!("rgba({},{},{},{:.2})", cc.r, cc.g, cc.b,
                                     cc.a as f64 / 255.0)
        };
        // css-backgrounds-3: the background-color + the gradient image.
        let bg_color_str = match &style.background_color {
            Some(c) if c.a == 255 => format!("rgb({},{},{})", c.r, c.g, c.b),
            Some(c) => format!("rgba({},{},{},{:.2})", c.r, c.g, c.b,
                c.a as f64 / 255.0),
            None => "transparent".to_string(),
        };
        let color_s = |c: &crate::geom::Color| -> String {
            if c.a == 255 {
                format!("rgb({},{},{})", c.r, c.g, c.b)
            } else {
                format!("rgba({},{},{},{:.2})", c.r, c.g, c.b, c.a as f64 / 255.0)
            }
        };
        let bg_image_str = if let Some(g) = &style.background_gradient {
            let dir = match g.direction {
                crate::style::GradientDirection::TopToBottom => "to bottom".to_string(),
                crate::style::GradientDirection::BottomToTop => "to top".to_string(),
                crate::style::GradientDirection::LeftToRight => "to right".to_string(),
                crate::style::GradientDirection::RightToLeft => "to left".to_string(),
                crate::style::GradientDirection::Angle(a) => format!("{}deg", a),
                crate::style::GradientDirection::Corner { x, y } => {
                    let h = if x < 0 { "left" } else { "right" };
                    let v = if y < 0 { "top" } else { "bottom" };
                    format!("to {} {}", v, h)
                }
            };
            let mut stops: Vec<String> = Vec::new();
            for s in &g.stops {
                stops.push(color_s(&s.color));
            }
            if stops.is_empty() {
                stops.push(color_s(&g.start));
                stops.push(color_s(&g.end));
            }
            format!("linear-gradient({}, {})", dir, stops.join(", "))
        } else if let Some(r) = &style.background_radial {
            // css-images-3 section 3.2: the radial serialization (the
            // descriptor + the stops).
            let shape = match &r.size {
                crate::style::RadialSize::Circle(_) => "circle".to_string(),
                _ => "ellipse".to_string(),
            };
            let mut stops: Vec<String> = Vec::new();
            for s in &r.stops {
                stops.push(color_s(&s.color));
            }
            if stops.is_empty() {
                stops.push(color_s(&r.inner));
                stops.push(color_s(&r.outer));
            }
            format!(
                "radial-gradient({} at {}% {}%, {})",
                shape,
                r.center_x_pct,
                r.center_y_pct,
                stops.join(", ")
            )
        } else if let Some(u) = &style.background_image_url {
            // css-images-3: the url() image serializes as its url form
            // (the computed background-image).
            if u.starts_with("data:") {
                "url(data:...)".to_string()
            } else {
                format!("url({}{})", "", u)
            }
        } else {
            "none".to_string()
        };
        // The font-style/font-family/white-space (the computed enums).
        let font_size_str = format!("{}px", style.font_size_px);
        let line_height_str = match &style.line_height {
            crate::style::LineHeight::Normal => "normal".to_string(),
            crate::style::LineHeight::Number(n) => format!("{}", n),
            crate::style::LineHeight::Px(px) => format!("{}px", px),
        };
        let direction_str = match style.direction {
            crate::style::Direction::Ltr => "ltr",
            crate::style::Direction::Rtl => "rtl",
        };
        let word_break_str = match style.word_break {
            crate::style::WordBreak::Normal => "normal",
            crate::style::WordBreak::BreakAll => "break-all",
            crate::style::WordBreak::KeepAll => "keep-all",
        };
        let object_fit_str = match style.object_fit {
            crate::style::ObjectFit::Fill => "fill",
            crate::style::ObjectFit::Contain => "contain",
            crate::style::ObjectFit::Cover => "cover",
            crate::style::ObjectFit::None_ => "none",
            crate::style::ObjectFit::ScaleDown => "scale-down",
        };
        let tr_prop_str = if style.transition_opacity { "opacity" } else { "none" };
        let tr_dur_str = format!("{}s", style.transition_opacity_s);
        let tr_delay_str = format!("{}s", style.transition_delay_s);
        let tr_timing_str: String = match &style.transition_timing {
            crate::style::TimingFunction::Linear => "linear".to_string(),
            crate::style::TimingFunction::LinearStops(_) => "linear".to_string(),
            crate::style::TimingFunction::CubicBezier(a, b, c, d) => {
                if (*a - 0.25).abs() < 1e-4 && (*b - 0.1).abs() < 1e-4
                    && (*c - 0.25).abs() < 1e-4 && (*d - 1.0).abs() < 1e-4
                {
                    "ease".to_string()
                } else if (*a - 0.42).abs() < 1e-4 && b.abs() < 1e-4
                    && (*c - 1.0).abs() < 1e-4 && (*d - 1.0).abs() < 1e-4
                {
                    "ease-in".to_string()
                } else if a.abs() < 1e-4 && b.abs() < 1e-4
                    && (*c - 0.58).abs() < 1e-4 && (*d - 1.0).abs() < 1e-4
                {
                    "ease-out".to_string()
                } else if (*a - 0.42).abs() < 1e-4 && b.abs() < 1e-4
                    && (*c - 0.58).abs() < 1e-4 && (*d - 1.0).abs() < 1e-4
                {
                    "ease-in-out".to_string()
                } else {
                    format!("cubic-bezier({}, {}, {}, {})", a, b, c, d)
                }
            }
            crate::style::TimingFunction::Steps { steps, position } => {
                let pos = match position {
                    crate::style::StepPosition::JumpStart => "jump-start",
                    crate::style::StepPosition::JumpEnd => "jump-end",
                    crate::style::StepPosition::JumpNone => "jump-none",
                    crate::style::StepPosition::JumpBoth => "jump-both",
                };
                format!("steps({}, {})", steps, pos)
            }
        };
        let will_change_str = style.will_change.join(", ");
        let view_tr_name_str = match &style.view_transition_name {
            Some(n) => n.clone(),
            None => "none".to_string(),
        };
        let snap_type_str = if style.scroll_snap_type_none { "none" } else { "y mandatory" };
        let snap_align_str = match style.scroll_snap_align {
            Some(crate::style::ScrollSnapAlign::Start) => "start",
            Some(crate::style::ScrollSnapAlign::Center) => "center",
            Some(crate::style::ScrollSnapAlign::End) => "end",
            None => "none",
        };
        let snap_stop_str = if style.scroll_snap_stop_always { "always" } else { "normal" };
        let snap_pad_str = "0px".to_string();
        let scrollbar_width_str = match style.scrollbar_width {
            Some(0) => "none",
            Some(w) if w <= 8 => "thin",
            Some(_) => "auto",
            None => "auto",
        };
        let scrollbar_color_str = match &style.scrollbar_color {
            Some((a, b)) => format!("rgb({},{},{}) rgb({},{},{})", a.r, a.g, a.b, b.r, b.g, b.b),
            None => "auto".to_string(),
        };
        let counter_reset_str = style.counter_reset.iter()
            .map(|(name, v)| format!("{} {}", name, v))
            .collect::<Vec<_>>().join(" ");
        let counter_incr_str = style.counter_increment.iter()
            .map(|(name, v)| format!("{} {}", name, v))
            .collect::<Vec<_>>().join(" ");
        let content_vis_str = match &style.content_visibility {
            Some(cv) => format!("{:?}", cv).to_ascii_lowercase(),
            None => "visible".to_string(),
        };
        let break_inside_str = if style.break_inside_avoid { "avoid" } else { "auto" };
        let clip_path_str = style.clip_path.as_ref()
            .map(|verts| format!("polygon({} vertices)", verts.len()))
            .unwrap_or_else(|| "none".to_string());
        let border_used = style.effective_border_width();
        let border_top_str = format!("{}px", border_used.top);
        let border_left_str = format!("{}px", border_used.left);
        let border_right_str = format!("{}px", border_used.right);
        let border_bottom_str = format!("{}px", border_used.bottom);
        let border_radius_str = match &style.border_radius_percent {
            Some(p) => format!("{}%", (p * 100.0) as i32),
            None => format!("{}px", style.border_radius_px),
        };
        let border_top_left_radius_str = border_radius_str.clone();
        // css-backgrounds-3 section 5: the border-image computed strings
        // (source/slice/width/outset/repeat) for getComputedStyle.
        // css-overflow-3 section 3: the computed overflow (hidden only is
        // tracked; scroll/auto are the follow-up).
        let overflow_str = if style.overflow_hidden {
            "hidden"
        } else if style.overflow_scroll {
            "scroll"
        } else {
            "visible"
        };
        let bi_source_str = match &style.border_image {
            Some(bi) => match &bi.source_url {
                // The JSON string value must escape the inner quotes:
                // `url("x.png")` inside a JSON string literal would
                // otherwise terminate the value early and corrupt the
                // whole cs-json (the host's parse then fails and the
                // getComputedStyle read falls back to `none`).
                Some(u) => format!("url({})", u),
                None => "none".to_string(),
            },
            None => "none".to_string(),
        };


        let bi_slice_str = match &style.border_image {
            Some(bi) => {
                let (t, r, b, l, fill) = bi.slice;
                let nums = format!("{} {} {} {}", t, r, b, l);
                if fill {
                    format!("{} fill", nums)
                } else {
                    nums
                }
            }
            None => "100%".to_string(),
        };
        let bi_width_str = "1".to_string();
        let bi_outset_str = "0".to_string();
        let bi_repeat_str = match &style.border_image {
            Some(bi) => {
                let fmt = |r: &crate::style::BorderImageRepeat| match r {
                    crate::style::BorderImageRepeat::Stretch => "stretch",
                    crate::style::BorderImageRepeat::Repeat => "repeat",
                    crate::style::BorderImageRepeat::Round => "round",
                    crate::style::BorderImageRepeat::Space => "space",
                };
                format!("{} {}", fmt(&bi.repeat.0), fmt(&bi.repeat.1))
            }
            None => "stretch".to_string(),
        };
        let box_shadow_str = if style.box_shadows.is_empty() {
            "none".to_string()
        } else {
            let shadows: Vec<String> = style
                .box_shadows
                .iter()
                .map(|sh| {
                    format!(
                        "rgba({},{},{},{}) {}px {}px {}px 0px",
                        sh.color.r,
                        sh.color.g,
                        sh.color.b,
                        (sh.color.a as f32 / 255.0 * 100.0).round() / 100.0,
                        sh.x_px,
                        sh.y_px,
                        sh.blur_px
                    )
                })
                .collect();
            shadows.join(", ")
        };
        let track_str = |tracks: &Vec<crate::style::GridTrack>| -> String {
            tracks.iter().map(|tr| match tr {
                crate::style::GridTrack::Px(px) => format!("{}px", px),
                crate::style::GridTrack::Fr(f) => format!("{}fr", f),
                crate::style::GridTrack::Auto => "auto".to_string(),
                crate::style::GridTrack::AutoRepeat { fit, min_px, max_px, fr } => {
                    let kind = if *fit { "auto-fit" } else { "auto-fill" };
                    match max_px {
                        Some(px) => format!("repeat({}, {}px)", kind, px),
                        None => format!("repeat({}, minmax({}px, {}fr))", kind, min_px, fr),
                    }
                }
            crate::style::GridTrack::Subgrid => "subgrid".to_string(),
            }).collect::<Vec<_>>().join(" ")
        };
        let grid_cols_str = match &style.grid_template_columns {
            Some(cols) => track_str(cols),
            None => "none".to_string(),
        };
        let grid_auto_flow_str = match (style.grid_auto_flow_column, style.grid_auto_flow_dense) {
            (true, true) => "column dense",
            (true, false) => "column",
            (false, true) => "row dense",
            (false, false) => "row",
        };
        let grid_rows_str = match &style.grid_template_rows {
            Some(rows) => track_str(rows),
            None => "none".to_string(),
        };
        let gap_str = format!("{}px", style.flex_gap_px);
        let border_style_str = match style.border_style {
            crate::style::BorderStyle::None => "none",
            crate::style::BorderStyle::Hidden => "hidden",
            crate::style::BorderStyle::Solid => "solid",
            crate::style::BorderStyle::Dashed => "dashed",
            crate::style::BorderStyle::Dotted => "dotted",
            crate::style::BorderStyle::Double => "double",
            crate::style::BorderStyle::Groove => "groove",
            crate::style::BorderStyle::Ridge => "ridge",
            crate::style::BorderStyle::Inset => "inset",
            crate::style::BorderStyle::Outset => "outset",
        };
        let border_side_color_str = |side: usize| -> String {
            let c = style.border_side_colors[side].unwrap_or(style.border_color);
            format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
        };
        let border_color_str = border_side_color_str(0);
        let width_str = match &style.width_keyword {
            Some(crate::style::SizeKeyword::Stretch) => "stretch".to_string(),
            Some(crate::style::SizeKeyword::MinContent) => "min-content".to_string(),
            Some(crate::style::SizeKeyword::MaxContent) => "max-content".to_string(),
            Some(crate::style::SizeKeyword::FitContent) => "fit-content".to_string(),
            None => match &style.width_px {
                Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                // css-values-3 section 5.1.1: the em keeps its symbolic form
                // (the used value resolves at layout time); the percentage
                // width keeps its percentage.
                Some(crate::style::CssLength::Em(f)) => format!("{}em", f),
                Some(crate::style::CssLength::Percent(p)) => format!("{}%", p),
                // css-values-3 section 8.1: a calc() computed value keeps its
                // symbolic form (the used value resolves at layout time).
                Some(crate::style::CssLength::Calc { percent, px }) => {
                    let mut out = String::from("calc(");
                    let mut first = true;
                    if *percent != 0.0 {
                        out.push_str(&format!("{}%", percent));
                        first = false;
                    }
                    if *px != 0.0 {
                        if !first {
                            out.push_str(if *px > 0.0 { " + " } else { " - " });
                        }
                        out.push_str(&format!("{}px", px.abs()));
                    }
                    if first {
                        out.push_str("0px");
                    }
                    out.push(')');
                    out
                }
                _ => "auto".to_string(),
            },
        };
        let height_str = match style.height_percent {
            Some(pct) => format!("{}%", pct),
            None => match style.height_px {
                Some(px) => format!("{}px", px),
                None => "auto".to_string(),
            },
        };
        let font_style_str = match style.font_style {
            crate::style::FontStyle::Normal => "normal",
            crate::style::FontStyle::Italic => "italic",
            crate::style::FontStyle::Oblique => "oblique",
        };
        let font_family_str = match style.font_family {
            crate::style::FontFamily::SansSerif => "sans-serif".to_string(),
            crate::style::FontFamily::Serif => "serif".to_string(),
            crate::style::FontFamily::Monospace => "monospace".to_string(),
            crate::style::FontFamily::Named(id) => {
                crate::style::font_family_name(id)
            }
        };
        // css-text-3 section 4.1.1: the white-space value reconstruction
        // (pre+nowrap was the OLD encoding of pre-wrap; with break-spaces
        // added the nowrap flag now correctly distinguishes pre from
        // pre-wrap: pre = preserved + no wrap, pre-wrap = preserved + wrap,
        // break-spaces = preserved + wrap with per-space breaks).
        let white_space_str = if style.white_space_break_spaces {
            "break-spaces"
        } else if style.white_space_pre && !style.white_space_nowrap {
            "pre-wrap"
        } else if style.white_space_pre {
            "pre"
        } else if style.white_space_nowrap {
            "nowrap"
        } else {
            "normal"
        };
        let list_style_str: String = match style.list_style_type {
            crate::style::ListStyleType::Disc => "disc".to_string(),
            crate::style::ListStyleType::Circle => "circle".to_string(),
            crate::style::ListStyleType::Square => "square".to_string(),
            crate::style::ListStyleType::Decimal => "decimal".to_string(),
            crate::style::ListStyleType::LowerAlpha => "lower-alpha".to_string(),
            // css-counter-styles-3 section 6: the remaining predefined
            // styles serialize by their keyword.
            crate::style::ListStyleType::UpperAlpha => "upper-alpha".to_string(),
            crate::style::ListStyleType::LowerRoman => "lower-roman".to_string(),
            crate::style::ListStyleType::UpperRoman => "upper-roman".to_string(),
            crate::style::ListStyleType::None_ => "none".to_string(),
            crate::style::ListStyleType::Named(ref name) => name.clone(),
        };
        let text_deco_str = if style.line_through { "line-through" }
                              else if style.underline { "underline" }
                              else { "none" };
        let caret_color_str = match &style.caret_color {
            Some(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
            None => "auto".to_string(),
        };
        let decoration_line_str = {
            let mut parts: Vec<&str> = Vec::new();
            if style.underline { parts.push("underline"); }
            if style.overline { parts.push("overline"); }
            if style.line_through { parts.push("line-through"); }
            if parts.is_empty() { parts.push("none"); }
            parts.join(" ")
        };
        let decoration_style_str = match style.decoration_style {
            crate::style::TextDecorStyle::Solid => "solid",
            crate::style::TextDecorStyle::Double => "double",
            crate::style::TextDecorStyle::Dotted => "dotted",
            crate::style::TextDecorStyle::Dashed => "dashed",
            crate::style::TextDecorStyle::Wavy => "wavy",
        };
        let decoration_color_str = match style.decoration_color {
            Some(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
            None => "currentcolor".to_string(),
        };
        let json = format!(
            "{{\"display\":\"{}\",\"float\":\"{}\",\"clear\":\"{}\",\"color\":\"{}\",\"background-color\":\"{}\",\"background-image\":\"{}\",\"font-weight\":\"{}\",\"fontWeight\":\"{}\",\"direction\":\"{}\",\"unicode-bidi\":\"{}\",\"unicodeBidi\":\"{}\",\"writing-mode\":\"{}\",\"writingMode\":\"{}\",\"text-orientation\":\"{}\",\"textOrientation\":\"{}\",\"text-combine-upright\":\"{}\",\"textCombineUpright\":\"{}\",\"box-sizing\":\"{}\",\"boxSizing\":\"{}\",\"text-overflow\":\"{}\",\"textOverflow\":\"{}\",\"cursor\":\"{}\",\"caret-color\":\"{}\",\"caretColor\":\"{}\",\"outline-width\":\"{}\",\"outlineWidth\":\"{}\",\"outline-style\":\"{}\",\"outlineStyle\":\"{}\",\"outline-color\":\"{}\",\"outlineColor\":\"{}\",\"outline-offset\":\"{}px\",\"outlineOffset\":\"{}px\",\"font-size\":\"{}\",\"line-height\":\"{}\",\"lineHeight\":\"{}\",\"width\":\"{}\",\"height\":\"{}\",\"border-top-style\":\"{}\",\"border-top-color\":\"{}\",\"grid-auto-flow\":\"{}\",\"grid-template-columns\":\"{}\",\"grid-template-rows\":\"{}\",\"row-gap\":\"{}\",\"column-gap\":\"{}\",\"break-inside\":\"{}\",\"clip-path\":\"{}\",\"content-visibility\":\"{}\",\"counter-reset\":\"{}\",\"counter-increment\":\"{}\",\"scrollbar-width\":\"{}\",\"scrollbar-color\":\"{}\",\"view-transition-name\":\"{}\",\"will-change\":\"{}\",\"transition-property\":\"{}\",\"transition-duration\":\"{}\",\"transition-timing-function\":\"{}\",\"transition-delay\":\"{}\",\"scroll-snap-type\":\"{}\",\"scroll-padding-top\":\"{}\",\"scroll-snap-align\":\"{}\",\"scroll-snap-stop\":\"{}\",\"object-fit\":\"{}\",\"border-radius\":\"{}\",\"border-top-left-radius\":\"{}\",\"box-shadow\":\"{}\",\"border-image-source\":\"{}\",\"border-image-slice\":\"{}\",\"border-image-width\":\"{}\",\"border-image-outset\":\"{}\",\"border-image-repeat\":\"{}\",\"overflow\":\"{}\",\"border-top-width\":\"{}\",\"border-left-width\":\"{}\",\"border-right-width\":\"{}\",\"border-bottom-width\":\"{}\",\"text-decoration\":\"{}\",\"list-style-type\":\"{}\",\"font-style\":\"{}\",\"font-family\":\"{}\",\"word-break\":\"{}\",\"white-space\":\"{}\",\"padding-top\":\"{}px\",\"paddingTop\":\"{}px\",\"padding-right\":\"{}px\",\"paddingRight\":\"{}px\",\"padding-bottom\":\"{}px\",\"paddingBottom\":\"{}px\",\"padding-left\":\"{}px\",\"paddingLeft\":\"{}px\",\"margin-top\":\"{}px\",\"marginTop\":\"{}px\",\"margin-right\":\"{}px\",\"marginRight\":\"{}px\",\"margin-bottom\":\"{}px\",\"marginBottom\":\"{}px\",\"margin-left\":\"{}px\",\"marginLeft\":\"{}px\"{} }}",
            display,
        match style.float {
            crate::style::Float::Left => "left",
            crate::style::Float::Right => "right",
            crate::style::Float::None => "none",
        },
        match style.clear {
            crate::style::Clear::Left => "left",
            crate::style::Clear::Right => "right",
            crate::style::Clear::Both => "both",
            crate::style::Clear::None_ => "none",
        },
            color_str,
            bg_color_str,
            bg_image_str,
            weight,
            weight,
        direction_str,
        match style.unicode_bidi {
            crate::style::UnicodeBidi::Normal => "normal",
            crate::style::UnicodeBidi::Embed => "embed",
            crate::style::UnicodeBidi::Isolate => "isolate",
            crate::style::UnicodeBidi::BidiOverride => "bidi-override",
            crate::style::UnicodeBidi::IsolateOverride => "isolate-override",
            crate::style::UnicodeBidi::Plaintext => "plaintext",
        },
        match style.unicode_bidi {
            crate::style::UnicodeBidi::Normal => "normal",
            crate::style::UnicodeBidi::Embed => "embed",
            crate::style::UnicodeBidi::Isolate => "isolate",
            crate::style::UnicodeBidi::BidiOverride => "bidi-override",
            crate::style::UnicodeBidi::IsolateOverride => "isolate-override",
            crate::style::UnicodeBidi::Plaintext => "plaintext",
        },
        match style.writing_mode {
            crate::style::WritingMode::HorizontalTb => "horizontal-tb",
            crate::style::WritingMode::VerticalRl => "vertical-rl",
            crate::style::WritingMode::VerticalLr => "vertical-lr",
            // css-writing-modes-4 section 3.1: the sideways line directions
            // serialize by their keyword.
            crate::style::WritingMode::SidewaysRl => "sideways-rl",
            crate::style::WritingMode::SidewaysLr => "sideways-lr",
        },
        match style.writing_mode {
            crate::style::WritingMode::HorizontalTb => "horizontal-tb",
            crate::style::WritingMode::VerticalRl => "vertical-rl",
            crate::style::WritingMode::VerticalLr => "vertical-lr",
            crate::style::WritingMode::SidewaysRl => "sideways-rl",
            crate::style::WritingMode::SidewaysLr => "sideways-lr",
        },
        match style.text_orientation {
            crate::style::TextOrientation::Mixed => "mixed",
            crate::style::TextOrientation::Upright => "upright",
            crate::style::TextOrientation::Sideways => "sideways",
        },
        match style.text_orientation {
            crate::style::TextOrientation::Mixed => "mixed",
            crate::style::TextOrientation::Upright => "upright",
            crate::style::TextOrientation::Sideways => "sideways",
        },
        match style.text_combine_upright {
            crate::style::TextCombineUpright::None => "none",
            crate::style::TextCombineUpright::All => "all",
        },
        match style.text_combine_upright {
            crate::style::TextCombineUpright::None => "none",
            crate::style::TextCombineUpright::All => "all",
        },
        match style.box_sizing {
            crate::style::BoxSizing::BorderBox => "border-box",
            crate::style::BoxSizing::ContentBox => "content-box",
        },
        match style.box_sizing {
            crate::style::BoxSizing::BorderBox => "border-box",
            crate::style::BoxSizing::ContentBox => "content-box",
        },
        match style.text_overflow { crate::style::TextOverflow::Ellipsis => "ellipsis", crate::style::TextOverflow::Clip => "clip" },
        match style.text_overflow { crate::style::TextOverflow::Ellipsis => "ellipsis", crate::style::TextOverflow::Clip => "clip" },
        match &style.cursor {
            Some(v) => v.as_str(),
            None => "auto",
        },
            caret_color_str.clone(),
            caret_color_str.clone(),
            style.outline_width_px,
            style.outline_width_px,
            match style.outline_style {
                crate::style::OutlineStyle::None_ => "none",
                crate::style::OutlineStyle::Solid => "solid",
                crate::style::OutlineStyle::Dashed => "dashed",
                crate::style::OutlineStyle::Dotted => "dotted",
            },
            match style.outline_style {
                crate::style::OutlineStyle::None_ => "none",
                crate::style::OutlineStyle::Solid => "solid",
                crate::style::OutlineStyle::Dashed => "dashed",
                crate::style::OutlineStyle::Dotted => "dotted",
            },
            format!("#{:02x}{:02x}{:02x}", style.outline_color.r, style.outline_color.g, style.outline_color.b),
            format!("#{:02x}{:02x}{:02x}", style.outline_color.r, style.outline_color.g, style.outline_color.b),
            style.outline_offset_px,
            style.outline_offset_px,
        font_size_str,
line_height_str,
line_height_str,
        width_str,
        height_str,
        border_style_str,
        border_color_str,
        grid_auto_flow_str,
        grid_cols_str,
        grid_rows_str,
        gap_str,
        gap_str,
        break_inside_str,
        clip_path_str,
        content_vis_str,
        counter_reset_str,
        counter_incr_str,
        scrollbar_width_str,
        scrollbar_color_str,
        view_tr_name_str,
        will_change_str,
        tr_prop_str,
        tr_dur_str,
        tr_timing_str,
        tr_delay_str,
        snap_type_str,
        snap_pad_str,
        snap_align_str,
        snap_stop_str,
        object_fit_str,
        border_radius_str,
        border_top_left_radius_str,
        box_shadow_str,
        bi_source_str,
        bi_slice_str,
        bi_width_str,
        bi_outset_str,
        bi_repeat_str,
        overflow_str,
        border_top_str,
        border_left_str,
        border_right_str,
        border_bottom_str,
        text_deco_str,
        list_style_str,
        font_style_str,
        font_family_str,
        word_break_str,
        white_space_str,
            Self::css_length_px_with_font(&style.padding.top, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.top, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.right, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.right, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.bottom, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.bottom, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.left, style.font_size_px),
            Self::css_length_px_with_font(&style.padding.left, style.font_size_px),
            Self::css_length_px_with_font(&style.margin.top, style.font_size_px), Self::css_length_px_with_font(&style.margin.top, style.font_size_px),
            Self::css_length_px_with_font(&style.margin.right, style.font_size_px), Self::css_length_px_with_font(&style.margin.right, style.font_size_px),
            Self::css_length_px_with_font(&style.margin.bottom, style.font_size_px), Self::css_length_px_with_font(&style.margin.bottom, style.font_size_px),
            Self::css_length_px_with_font(&style.margin.left, style.font_size_px), Self::css_length_px_with_font(&style.margin.left, style.font_size_px),
            &format!(
                ",\"text-decoration-line\":\"{}\",\"text-decoration-style\":\"{}\",\"text-decoration-color\":\"{}\",\"text-underline-position\":\"{}\",\"text-emphasis-style\":\"{}\",\"text-emphasis-color\":\"{}\",\"text-emphasis-position\":\"{}\",\"textDecorationLine\":\"{}\",\"textDecorationStyle\":\"{}\",\"textDecorationColor\":\"{}\",\"textUnderlinePosition\":\"{}\",\"textEmphasisStyle\":\"{}\",\"textEmphasisColor\":\"{}\",\"textEmphasisPosition\":\"{}\",\"transform\":\"{}\",\"background-origin\":\"{}\",\"backgroundOrigin\":\"{}\",\"background-clip\":\"{}\",\"backgroundClip\":\"{}\",\"background-repeat\":\"{}\",\"backgroundRepeat\":\"{}\",\"background-attachment\":\"{}\",\"backgroundAttachment\":\"{}\",\"background-position\":\"{}\",\"backgroundPosition\":\"{}\",\"background-size\":\"{}\",\"backgroundSize\":\"{}\",\"contain\":\"{}\",\"containIntrinsic\":\"{}\",\"orphans\":\"{}\",\"widows\":\"{}\",\"box-decoration-break\":\"{}\",\"boxDecorationBreak\":\"{}\",\"font-stretch\":\"{}\",\"fontStretch\":\"{}\",\"font-variant\":\"{}\",\"fontVariant\":\"{}\",\"font-kerning\":\"{}\",\"fontKerning\":\"{}\",\"font-feature-settings\":\"{}\",\"fontFeatureSettings\":\"{}\",\"font-synthesis\":\"{}\",\"fontSynthesis\":\"{}\",\"font-size-adjust\":\"{}\",\"fontSizeAdjust\":\"{}\",\"word-spacing\":\"{}\",\"wordSpacing\":\"{}\",\"tab-size\":\"{}\",\"tabSize\":\"{}\",\"text-indent\":\"{}\",\"textIndent\":\"{}\",\"white-space\":\"{}\",\"whiteSpace\":\"{}\",\"text-transform\":\"{}\",\"textTransform\":\"{}\",\"text-align\":\"{}\",\"textAlign\":\"{}\",\"position\":\"{}\",\"z-index\":\"{}\",\"zIndex\":\"{}\",\"inset\":\"{}\",\"inset-block\":\"{}\",\"insetBlock\":\"{}\",\"inset-inline\":\"{}\",\"insetInline\":\"{}\",\"top\":\"{}\",\"left\":\"{}\",\"right\":\"{}\",\"bottom\":\"{}\",\"transform-origin\":\"{}\",\"transformOrigin\":\"{}\",\"transform-box\":\"{}\",\"transformBox\":\"{}\",\"flex-direction\":\"{}\",\"flexDirection\":\"{}\",\"flex-wrap\":\"{}\",\"flexWrap\":\"{}\",\"justify-content\":\"{}\",\"justifyContent\":\"{}\",\"align-items\":\"{}\",\"alignItems\":\"{}\",\"align-content\":\"{}\",\"alignContent\":\"{}\",\"align-self\":\"{}\",\"alignSelf\":\"{}\",\"flex-grow\":\"{}\",\"flexGrow\":\"{}\",\"flex-shrink\":\"{}\",\"flexShrink\":\"{}\",\"flex-basis\":\"{}\",\"flexBasis\":\"{}\",\"gap\":\"{}\",\"gap\":\"{}\",\"list-style-position\":\"{}\",\"listStylePosition\":\"{}\",\"list-style-image\":\"{}\",\"listStyleImage\":\"{}\",\"column-count\":\"{}\",\"columnCount\":\"{}\",\"column-width\":\"{}\",\"columnWidth\":\"{}\",\"column-rule\":\"{}\",\"columnRule\":\"{}\",\"column-fill\":\"{}\",\"columnFill\":\"{}\"",
                {
                    let mut parts: Vec<&str> = Vec::new();
                    if style.underline { parts.push("underline"); }
                    if style.overline { parts.push("overline"); }
                    if style.line_through { parts.push("line-through"); }
                    if parts.is_empty() { parts.push("none"); }
                    parts.join(" ")
                },
                match style.decoration_style {
                    crate::style::TextDecorStyle::Solid => "solid",
                    crate::style::TextDecorStyle::Double => "double",
                    crate::style::TextDecorStyle::Dotted => "dotted",
                    crate::style::TextDecorStyle::Dashed => "dashed",
                    crate::style::TextDecorStyle::Wavy => "wavy",
                },
                match style.decoration_color {
                    Some(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
                    None => "currentcolor".to_string(),
                },
                match style.underline_position {
                    crate::style::UnderlinePosition::Auto => "auto",
                    crate::style::UnderlinePosition::FromFont => "from-font",
                    crate::style::UnderlinePosition::Under => "under",
                    crate::style::UnderlinePosition::UnderLeft => "under left",
                    crate::style::UnderlinePosition::UnderRight => "under right",
                    crate::style::UnderlinePosition::Left => "left",
                    crate::style::UnderlinePosition::Right => "right",
                },
                match &style.text_emphasis_mark {
                    Some(m) => m.as_str(),
                    None => "none",
                },
                match &style.text_emphasis_color {
                    Some(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
                    None => "currentcolor".to_string(),
                },
                if style.text_emphasis_under { "under" } else { "over" },
                decoration_line_str.as_str(),
                decoration_style_str,
                decoration_color_str.as_str(),
                match style.underline_position {
                    crate::style::UnderlinePosition::Auto => "auto",
                    crate::style::UnderlinePosition::FromFont => "from-font",
                    crate::style::UnderlinePosition::Under => "under",
                    crate::style::UnderlinePosition::UnderLeft => "under left",
                    crate::style::UnderlinePosition::UnderRight => "under right",
                    crate::style::UnderlinePosition::Left => "left",
                    crate::style::UnderlinePosition::Right => "right",
                },
                match &style.text_emphasis_mark {
                    Some(m) => m.as_str(),
                    None => "none",
                },
                match &style.text_emphasis_color {
                    Some(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
                    None => "currentcolor".to_string(),
                },
                if style.text_emphasis_under { "under" } else { "over" },
                {
                    let mut parts: Vec<String> = Vec::new();
                    for tf in &style.transform {
                        match tf {
                            crate::style::TransformFn::Translate { x, y, x_percent, y_percent } => {
                                let xt = if *x_percent { format!("{}%", x) } else { format!("{}px", x) };
                                let yt = if *y_percent { format!("{}%", y) } else { format!("{}px", y) };
                                parts.push(format!("translate({}, {})", xt, yt));
                            }
                            crate::style::TransformFn::Scale { x, y } => {
                                parts.push(format!("scale({}, {})", x, y));
                            }
                            crate::style::TransformFn::Rotate { radians } => {
                                parts.push(format!("rotate({}deg)", radians * 180.0 / std::f32::consts::PI));
                            }
                            crate::style::TransformFn::Matrix { a, b, c, d, e, f } => {
                                parts.push(format!("matrix({}, {}, {}, {}, {}, {})", a, b, c, d, e, f));
                            }
                        }
                    }
                    if parts.is_empty() { "none".to_string() } else { parts.join(" ") }
                },
                match style.background_origin {
                    crate::style::BackgroundBox::BorderBox => "border-box",
                    crate::style::BackgroundBox::PaddingBox => "padding-box",
                    crate::style::BackgroundBox::ContentBox => "content-box",
                },
                match style.background_origin {
                    crate::style::BackgroundBox::BorderBox => "border-box",
                    crate::style::BackgroundBox::PaddingBox => "padding-box",
                    crate::style::BackgroundBox::ContentBox => "content-box",
                },
                match style.background_clip {
                    crate::style::BackgroundBox::BorderBox => "border-box",
                    crate::style::BackgroundBox::PaddingBox => "padding-box",
                    crate::style::BackgroundBox::ContentBox => "content-box",
                },
                match style.background_clip {
                    crate::style::BackgroundBox::BorderBox => "border-box",
                    crate::style::BackgroundBox::PaddingBox => "padding-box",
                    crate::style::BackgroundBox::ContentBox => "content-box",
                },
            match style.background_repeat {
                crate::style::BackgroundRepeat::Repeat => "repeat",
                crate::style::BackgroundRepeat::NoRepeat => "no-repeat",
                crate::style::BackgroundRepeat::RepeatX => "repeat-x",
                crate::style::BackgroundRepeat::RepeatY => "repeat-y",
            },
            match style.background_repeat {
                crate::style::BackgroundRepeat::Repeat => "repeat",
                crate::style::BackgroundRepeat::NoRepeat => "no-repeat",
                crate::style::BackgroundRepeat::RepeatX => "repeat-x",
                crate::style::BackgroundRepeat::RepeatY => "repeat-y",
            },
            match style.background_attachment {
                crate::style::BackgroundAttachment::Scroll => "scroll",
                crate::style::BackgroundAttachment::Fixed => "fixed",
                crate::style::BackgroundAttachment::Local => "local",
            },
            match style.background_attachment {
                crate::style::BackgroundAttachment::Scroll => "scroll",
                crate::style::BackgroundAttachment::Fixed => "fixed",
                crate::style::BackgroundAttachment::Local => "local",
            },
            format!("{}px {}", style.background_position.0, style.background_position.1),
            format!("{}px {}", style.background_position.0, style.background_position.1),
            match &style.background_size {
                crate::style::BackgroundSize::Auto => "auto".to_string(),
                crate::style::BackgroundSize::Cover => "cover".to_string(),
                crate::style::BackgroundSize::Contain => "contain".to_string(),
                crate::style::BackgroundSize::Explicit(w, h) => format!("{}px {}px", w, h),
                other => format!("{:?}", other),
            },
            match &style.background_size {
                crate::style::BackgroundSize::Auto => "auto".to_string(),
                crate::style::BackgroundSize::Cover => "cover".to_string(),
                crate::style::BackgroundSize::Contain => "contain".to_string(),
                crate::style::BackgroundSize::Explicit(w, h) => format!("{}px {}px", w, h),
                other => format!("{:?}", other),
            },
            {
                // css-contain-1 section 3: `strict` serializes as the
                // as-specified keyword (the bits store its expansion
                // layout+style+paint).
                if style.contain_layout
                    && style.contain_style
                    && style.contain_paint
                    && !style.contain_size
                {
                    "strict".to_string()
                } else {
                    let mut parts: Vec<&str> = Vec::new();
                    if style.contain_layout { parts.push("layout"); }
                    if style.contain_style { parts.push("style"); }
                    if style.contain_paint { parts.push("paint"); }
                    if style.contain_size { parts.push("size"); }
                    if parts.is_empty() { "none".to_string() } else { parts.join(" ").into() }
                }
            },
            "none".to_string(),
            style.orphans.to_string(),
            style.widows.to_string(),
            if style.box_decoration_clone { "clone".to_string() } else { "slice".to_string() },
            if style.box_decoration_clone { "clone".to_string() } else { "slice".to_string() },
            {
                let pct = style.font_stretch_pct;
                match pct {
                    50 => "ultra-condensed",
                    63 => "extra-condensed",
                    75 => "condensed",
                    88 => "semi-condensed",
                    100 => "normal",
                    113 => "semi-expanded",
                    125 => "expanded",
                    150 => "extra-expanded",
                    200 => "ultra-expanded",
                    _ => "normal",
                }
                .to_string()
            },
            {
                let pct = style.font_stretch_pct;
                match pct {
                    50 => "ultra-condensed",
                    63 => "extra-condensed",
                    75 => "condensed",
                    88 => "semi-condensed",
                    100 => "normal",
                    113 => "semi-expanded",
                    125 => "expanded",
                    150 => "extra-expanded",
                    200 => "ultra-expanded",
                    _ => "normal",
                }
                .to_string()
            },
            style.font_variant.clone(),
            style.font_variant.clone(),
            style.font_kerning.clone(),
            style.font_kerning.clone(),
            style.font_feature_settings.clone(),
            style.font_feature_settings.clone(),
            style.font_synthesis.clone(),
            style.font_synthesis.clone(),
            style.font_size_adjust.clone(),
            style.font_size_adjust.clone(),
            format!("{}px", style.word_spacing_px),
            format!("{}px", style.word_spacing_px),
            {
                if let Some(count) = style.tab_size_count {
                    count.to_string()
                } else {
                    format!("{}px", style.tab_size_px)
                }
            },
            {
                if let Some(count) = style.tab_size_count {
                    count.to_string()
                } else {
                    format!("{}px", style.tab_size_px)
                }
            },
            {
                match &style.text_indent {
                    Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                    Some(crate::style::CssLength::Calc { percent, px }) => {
                        format!("calc({}% + {}px)", percent, px)
                    }
                    Some(crate::style::CssLength::Percent(p)) => format!("{}%", p),
                    _ => "0px".to_string(),
                }
            },
            {
                match &style.text_indent {
                    Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                    Some(crate::style::CssLength::Calc { percent, px }) => {
                        format!("calc({}% + {}px)", percent, px)
                    }
                    Some(crate::style::CssLength::Percent(p)) => format!("{}%", p),
                    _ => "0px".to_string(),
                }
            },
            {
                let pre = style.white_space_pre;
                let nowrap = style.white_space_nowrap;
                if style.white_space_break_spaces {
                    "break-spaces".to_string()
                } else if pre && !nowrap {
                    "pre-wrap".to_string()
                } else if pre {
                    "pre".to_string()
                } else if nowrap {
                    "nowrap".to_string()
                } else {
                    "normal".to_string()
                }
            },
            {
                let pre = style.white_space_pre;
                let nowrap = style.white_space_nowrap;
                if style.white_space_break_spaces {
                    "break-spaces".to_string()
                } else if pre && !nowrap {
                    "pre-wrap".to_string()
                } else if pre {
                    "pre".to_string()
                } else if nowrap {
                    "nowrap".to_string()
                } else {
                    "normal".to_string()
                }
            },
            {
                match style.text_transform {
                    crate::style::TextTransform::None => "none".to_string(),
                    crate::style::TextTransform::Uppercase => "uppercase".to_string(),
                    crate::style::TextTransform::Lowercase => "lowercase".to_string(),
                    crate::style::TextTransform::Capitalize => "capitalize".to_string(),
                }
            },
            {
                match style.text_transform {
                    crate::style::TextTransform::None => "none".to_string(),
                    crate::style::TextTransform::Uppercase => "uppercase".to_string(),
                    crate::style::TextTransform::Lowercase => "lowercase".to_string(),
                    crate::style::TextTransform::Capitalize => "capitalize".to_string(),
                }
            },
            {
                match style.text_align {
                    crate::style::TextAlign::Left => "left".to_string(),
                    crate::style::TextAlign::Center => "center".to_string(),
                    crate::style::TextAlign::Right => "right".to_string(),
                }
            },
            {
                match style.text_align {
                    crate::style::TextAlign::Left => "left".to_string(),
                    crate::style::TextAlign::Center => "center".to_string(),
                    crate::style::TextAlign::Right => "right".to_string(),
                }
            },
            match style.position {
                crate::style::Position::Static => "static",
                crate::style::Position::Relative => "relative",
                crate::style::Position::Absolute => "absolute",
                crate::style::Position::Fixed => "fixed",
                crate::style::Position::Sticky => "sticky",
            }
            .to_string(),
            style.z_index.to_string(),
            style.z_index.to_string(),
            "auto".to_string(),
            "auto".to_string(),
            "auto".to_string(),
            "auto".to_string(),
            "auto".to_string(),
            match &style.top_px {
                Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                Some(other) => format!("{:?}", other),
                None => "auto".to_string(),
            },
            match &style.left_px {
                Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                Some(other) => format!("{:?}", other),
                None => "auto".to_string(),
            },
            match &style.right_px {
                Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                Some(other) => format!("{:?}", other),
                None => "auto".to_string(),
            },
            match &style.bottom_px {
                Some(crate::style::CssLength::Px(px)) => format!("{}px", px),
                Some(other) => format!("{:?}", other),
                None => "auto".to_string(),
            },
            {
                let resolve = |v: &crate::style::CssLength| -> String {
                    match v {
                        crate::style::CssLength::Px(px) => format!("{}px", px),
                        crate::style::CssLength::Percent(p) => format!("{}%", p),
                        crate::style::CssLength::Calc { percent, px } => {
                            format!("calc({}% + {}px)", percent, px)
                        }
                            crate::style::CssLength::Em(f) => format!("{}em", f),
                    }
                };
                format!(
                    "{} {}",
                    resolve(&style.transform_origin.0),
                    resolve(&style.transform_origin.1)
                )
            },
            {
                let resolve = |v: &crate::style::CssLength| -> String {
                    match v {
                        crate::style::CssLength::Px(px) => format!("{}px", px),
                        crate::style::CssLength::Percent(p) => format!("{}%", p),
                        crate::style::CssLength::Calc { percent, px } => {
                            format!("calc({}% + {}px)", percent, px)
                        }
                            crate::style::CssLength::Em(f) => format!("{}em", f),
                    }
                };
                format!(
                    "{} {}",
                    resolve(&style.transform_origin.0),
                    resolve(&style.transform_origin.1)
                )
            },
            match style.transform_box {
                crate::style::TransformBox::BorderBox => "border-box",
                crate::style::TransformBox::ContentBox => "content-box",
                crate::style::TransformBox::FillBox => "fill-box",
                crate::style::TransformBox::ViewBox => "view-box",
            }
            .to_string(),
            match style.transform_box {
                crate::style::TransformBox::BorderBox => "border-box",
                crate::style::TransformBox::ContentBox => "content-box",
                crate::style::TransformBox::FillBox => "fill-box",
                crate::style::TransformBox::ViewBox => "view-box",
            }
            .to_string(),
            match style.flex_direction {
                crate::style::FlexDirection::Row => "row",
                crate::style::FlexDirection::RowReverse => "row-reverse",
                crate::style::FlexDirection::Column => "column",
                crate::style::FlexDirection::ColumnReverse => "column-reverse",
            }
            .to_string(),
            match style.flex_direction {
                crate::style::FlexDirection::Row => "row",
                crate::style::FlexDirection::RowReverse => "row-reverse",
                crate::style::FlexDirection::Column => "column",
                crate::style::FlexDirection::ColumnReverse => "column-reverse",
            }
            .to_string(),
            match style.flex_wrap {
                crate::style::FlexWrap::NoWrap => "nowrap",
                crate::style::FlexWrap::Wrap => "wrap",
                crate::style::FlexWrap::WrapReverse => "wrap-reverse",
            }
            .to_string(),
            match style.flex_wrap {
                crate::style::FlexWrap::NoWrap => "nowrap",
                crate::style::FlexWrap::Wrap => "wrap",
                crate::style::FlexWrap::WrapReverse => "wrap-reverse",
            }
            .to_string(),
            match style.flex_justify_content {
                crate::style::FlexJustifyContent::Start => "flex-start",
                crate::style::FlexJustifyContent::Center => "center",
                crate::style::FlexJustifyContent::End => "flex-end",
                crate::style::FlexJustifyContent::SpaceBetween => "space-between",
                crate::style::FlexJustifyContent::SpaceAround => "space-around",
                crate::style::FlexJustifyContent::SpaceEvenly => "space-evenly",
            }
            .to_string(),
            match style.flex_justify_content {
                crate::style::FlexJustifyContent::Start => "flex-start",
                crate::style::FlexJustifyContent::Center => "center",
                crate::style::FlexJustifyContent::End => "flex-end",
                crate::style::FlexJustifyContent::SpaceBetween => "space-between",
                crate::style::FlexJustifyContent::SpaceAround => "space-around",
                crate::style::FlexJustifyContent::SpaceEvenly => "space-evenly",
            }
            .to_string(),
            match style.flex_align_items {
                crate::style::FlexAlignItems::Start => "flex-start",
                crate::style::FlexAlignItems::Center => "center",
                crate::style::FlexAlignItems::End => "flex-end",
                crate::style::FlexAlignItems::Stretch => "stretch",
            }
            .to_string(),
            match style.flex_align_items {
                crate::style::FlexAlignItems::Start => "flex-start",
                crate::style::FlexAlignItems::Center => "center",
                crate::style::FlexAlignItems::End => "flex-end",
                crate::style::FlexAlignItems::Stretch => "stretch",
            }
            .to_string(),
            match style.flex_align_content {
                crate::style::FlexAlignContent::Start => "flex-start",
                crate::style::FlexAlignContent::Center => "center",
                crate::style::FlexAlignContent::End => "flex-end",
                crate::style::FlexAlignContent::SpaceBetween => "space-between",
                crate::style::FlexAlignContent::SpaceAround => "space-around",
                crate::style::FlexAlignContent::SpaceEvenly => "space-evenly",
                crate::style::FlexAlignContent::Stretch => "stretch",
            }
            .to_string(),
            match style.flex_align_content {
                crate::style::FlexAlignContent::Start => "flex-start",
                crate::style::FlexAlignContent::Center => "center",
                crate::style::FlexAlignContent::End => "flex-end",
                crate::style::FlexAlignContent::SpaceBetween => "space-between",
                crate::style::FlexAlignContent::SpaceAround => "space-around",
                crate::style::FlexAlignContent::SpaceEvenly => "space-evenly",
                crate::style::FlexAlignContent::Stretch => "stretch",
            }
            .to_string(),
            match style.flex_align_self {
                Some(crate::style::FlexAlignItems::Start) => "flex-start".to_string(),
                Some(crate::style::FlexAlignItems::Center) => "center".to_string(),
                Some(crate::style::FlexAlignItems::End) => "flex-end".to_string(),
                Some(crate::style::FlexAlignItems::Stretch) => "stretch".to_string(),
                None => "auto".to_string(),
            },
            match style.flex_align_self {
                Some(crate::style::FlexAlignItems::Start) => "flex-start".to_string(),
                Some(crate::style::FlexAlignItems::Center) => "center".to_string(),
                Some(crate::style::FlexAlignItems::End) => "flex-end".to_string(),
                Some(crate::style::FlexAlignItems::Stretch) => "stretch".to_string(),
                None => "auto".to_string(),
            },
            format!("{}", style.flex_grow),
            format!("{}", style.flex_grow),
            format!("{}", style.flex_shrink),
            format!("{}", style.flex_shrink),
            match style.flex_basis_px {
                Some(px) => format!("{}px", px),
                None => "auto".to_string(),
            },
            match style.flex_basis_px {
                Some(px) => format!("{}px", px),
                None => "auto".to_string(),
            },
            if style.flex_gap_px > 0 {
                format!("{}px", style.flex_gap_px)
            } else if let Some(rg) = style.flex_row_gap_px {
                if rg > 0 {
                    format!("{}px", rg)
                } else {
                    "normal".to_string()
                }
            } else {
                "normal".to_string()
            },
            if style.flex_gap_px > 0 {
                format!("{}px", style.flex_gap_px)
            } else if let Some(rg) = style.flex_row_gap_px {
                if rg > 0 {
                    format!("{}px", rg)
                } else {
                    "normal".to_string()
                }
            } else {
                "normal".to_string()
            },
            match style.list_style_position {
                crate::style::ListStylePosition::Outside => "outside",
                crate::style::ListStylePosition::Inside => "inside",
            }
            .to_string(),
            match style.list_style_position {
                crate::style::ListStylePosition::Outside => "outside",
                crate::style::ListStylePosition::Inside => "inside",
            }
            .to_string(),
            "none".to_string(),
            "none".to_string(),
            match style.column_count {
                Some(n) => n.to_string(),
                None => "auto".to_string(),
            },
            match style.column_count {
                Some(n) => n.to_string(),
                None => "auto".to_string(),
            },
            "auto".to_string(),
            "auto".to_string(),
            if style.column_rule_width > 0 {
                let c = style.column_rule_color.unwrap_or_default();
                format!("{}px solid rgb({}, {}, {})", style.column_rule_width, c.r, c.g, c.b)
            } else {
                "none".to_string()
            },
            if style.column_rule_width > 0 {
                let c = style.column_rule_color.unwrap_or_default();
                format!("{}px solid rgb({}, {}, {})", style.column_rule_width, c.r, c.g, c.b)
            } else {
                "none".to_string()
            },
            match style.column_fill {
                Some(crate::style::ColumnFill::Balance) => "balance",
                Some(crate::style::ColumnFill::Auto) => "auto",
                None => "balance",
            }
            .to_string(),
            match style.column_fill {
                Some(crate::style::ColumnFill::Balance) => "balance",
                Some(crate::style::ColumnFill::Auto) => "auto",
                None => "balance",
            }
            .to_string(),
            ),
        );
        if std::env::var_os("OAB_STYLE_DIAG").is_some() {
eprintln!("[cs-diag] {} hseq={} fw={} fsz={} fs={:?}",
element.name, seq, style.font_weight, style.font_size_px,
style.font_style);
        }
        static JD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if JD.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 || std::env::var_os("OAB_STYLE_DIAG").is_some() {
            eprintln!("[cs-json] {}", json);
        }
        let set_ok = js.set_computed_style_by_hseq(seq as u32, &json);
        if std::env::var_os("OAB_STYLE_DIAG").is_some() { eprintln!("[cs-set] hseq={} ok={}", seq, set_ok); }
        for child in &element.children {
            match child {
                crate::dom::Node::Element(child) => {
                    Self::sync_walk(
                        child,
                        next_seq,
                        ancestors,
                        &style,
                        styles,
                        viewport,
                        js,
                    );
                }
                crate::dom::Node::Text(_) => {
                    // The __hseq counts ELEMENTS only (the serialization"s
                    // counter skips the text nodes).
                }
            }
        }
        ancestors.pop();
    }

    pub fn set_viewport(&mut self, viewport: Viewport) {
        self.last_viewport = viewport;
        if let Some(js) = &self.js {
            js.set_viewport(viewport.width_px.max(0) as f64, viewport.height_px.max(0) as f64);
        }
    }

    pub fn tick(&mut self) -> Result<TickResult, String> {
        let mut needs_redraw = false;
        let mut ready_for_screenshot = true;
        let mut pending_resources = 0usize;

        if let Some(mut loader) = self.url_loader.take() {
            while let Some(event) = loader.pool.try_recv() {
                if event.id == loader.html_request_id && !loader.html_loaded {
                    let bytes = match event.result {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            if debug::enabled(debug::Target::Nav, debug::Level::Error) {
                                let url = debug::shorten(loader.base_url.as_str(), 64);
                                let err = debug::shorten(&err, 48);
                                debug::log(
                                    debug::Target::Nav,
                                    debug::Level::Error,
                                    format_args!("html! url={url} err={err}"),
                                );
                            }
                            return Err(format!("Failed to fetch {}: {err}", loader.base_url.as_str()));
                        }
                    };
                    let html_source = String::from_utf8_lossy(&bytes).into_owned();
                    let document = crate::html::parse_document(&html_source);

                    loader.stylesheets = loader.fetch_stylesheets(&document)?;
                    loader.fetch_scripts(&document)?;
                    loader.html_loaded = true;

                    self.document = document;
                    self.style_sources = stylesheet_sources_from_loader(&loader.stylesheets);
                    self.styles = StyleComputer::empty();
                    self.styles_viewport = None;
                    self.cached_layout = None;
                    self.scroll_y_px = 0;
                    needs_redraw = true;
                    {
            // Network stage 1: pass the page base so fetch/XHR/Worker
            // resolve relative paths on EVERY load path (the constructor
            // path already does via load_js_page_with_base).
            let rb = match &self.base {
                Some(PageBase::FileDir(dir)) => {
                    Some(ResourceBase::FileDir(dir.clone()))
                }
                _ => None,
            };
            js_host::load_js_page_with_base(self, rb.as_ref());
        }
                    if debug::enabled(debug::Target::Nav, debug::Level::Info) {
                        let css_total = loader.stylesheets.len();
                        let css_external = loader
                            .stylesheets
                            .iter()
                            .filter(|slot| matches!(slot, StylesheetSlot::External { .. }))
                            .count();
                        let url = debug::shorten(loader.base_url.as_str(), 64);
                        debug::log(
                            debug::Target::Nav,
                            debug::Level::Info,
                            format_args!(
                                "html+ url={url} bytes={} css={}/{}",
                                bytes.len(),
                                css_external,
                                css_total
                            ),
                        );
                    }
                    continue;
                }

                if let Some(slot) = loader
                    .scripts
                    .iter_mut()
                    .find(|slot| slot.request_id == event.id)
                {
                    match event.result {
                        Ok(bytes) => {
                            slot.loaded =
                                Some(String::from_utf8_lossy(&bytes).into_owned());
                        }
                        Err(err) => {
                            slot.loaded = Some(String::new());
                            if debug::enabled(debug::Target::Net, debug::Level::Warn) {
                                let url = debug::shorten(&event.url, 64);
                                let err = debug::shorten(&err, 48);
                                debug::log(
                                    debug::Target::Net,
                                    debug::Level::Warn,
                                    format_args!("js! id={} url={url} err={err}", event.id.as_u64()),
                                );
                            }
                        }
                    }
                    continue;
                }

                let slot = loader
                    .stylesheets
                    .iter_mut()
                    .find(|slot| slot.request_id() == Some(event.id));
                let Some(slot) = slot else {
                    continue;
                };

                match event.result {
                    Ok(bytes) => {
                        let css = String::from_utf8_lossy(&bytes).into_owned();
                        slot.set_stylesheet(Arc::new(Stylesheet::parse(&css)));
                        self.style_sources = stylesheet_sources_from_loader(&loader.stylesheets);
                        self.styles = StyleComputer::empty();
                        self.styles_viewport = None;
                        self.cached_layout = None;
                        self.style_cache.clear();
                        self.styles_dirty = true;
                        self.last_stylesheet_change = Some(Instant::now());
                        if debug::enabled(debug::Target::Css, debug::Level::Debug) {
                            let url = debug::shorten(&event.url, 64);
                            debug::log(
                                debug::Target::Css,
                                debug::Level::Debug,
                                format_args!("css+ id={} url={url} bytes={}", event.id.as_u64(), bytes.len()),
                            );
                        }
                    }
                    Err(err) => {
                        slot.set_stylesheet(Arc::new(Stylesheet::parse("")));
                        if debug::enabled(debug::Target::Css, debug::Level::Warn) {
                            let url = debug::shorten(&event.url, 64);
                            let err = debug::shorten(&err, 48);
                            debug::log(
                                debug::Target::Css,
                                debug::Level::Warn,
                                format_args!("css! id={} url={url} err={err}", event.id.as_u64()),
                            );
                        }
                    }
                }
            }

            // css-html §4.12: when all the external scripts have arrived,
            // inline their texts into the script elements (the bridge's
            // SetDocument + RunScripts then executes them in document order).
            if loader
                .scripts
                .iter()
                .all(|slot| slot.loaded.is_some())
                && !loader.scripts.is_empty()
            {
                let loaded: Vec<(String, String)> = loader
                    .scripts
                    .iter()
                    .zip(loader.script_urls.iter())
                    .map(|(slot, url)| (url.clone(), slot.loaded.clone().unwrap_or_default()))
                    .collect();
                url_loader::inline_script_texts(&mut self.document.root, &loader.base_url, &loaded);
                loader.scripts.clear();
                loader.script_urls.clear();
                // The bridge already received the snapshot with the EMPTY
                // script text — re-deliver the document so the inline texts
                // reach the bridge, then run the scripts.
                if let Some(js) = self.js.as_ref() {
                    let _ = js.set_document(&self.document);
                    self.js_scripts_pending = false;
                    let _ = js.run_scripts();
                }
                needs_redraw = true;
            }

            ready_for_screenshot = loader.ready_for_screenshot();
            self.url_loader = if ready_for_screenshot { None } else { Some(loader) };
        }

        if self.needs_redraw_after_hover {
            self.needs_redraw_after_hover = false;
            self.cached_layout = None;
            needs_redraw = true;
        }


        // CSS animations: the cached layout carries a live timeline --?relayout
        // (fresh interpolated transforms) and repaint on every tick. The
        // relayout is forced DIRECTLY: the styles_dirty gate needs a
        // stylesheet fetch to open, and inline-<style> pages never fire one
        // (their animations would freeze on the first frame).
        if self
            .cached_layout
            .as_ref()
            .is_some_and(|cached| cached.css_animations_active)
        {
            if std::env::var_os("OAB_CSS_DEBUG").is_some() {
                std::eprintln!("[anim-forced] relayout per tick");
            }
            self.cached_layout = None;
            self.styles_dirty = true;
            needs_redraw = true;
        }

        // transition: opacity fades --?prune the finished ones; while any are
        // running the opacity values change per frame, so force the relayout
        // directly (the styles_dirty gate stays closed for inline-<style>
        // pages, which never fire a stylesheet fetch).
        self.opacity_transitions
            .retain(|_, fade| fade.start.elapsed().as_secs_f32() < fade.duration_s.max(0.001) + 0.05);
        if !self.opacity_transitions.is_empty() {
            self.cached_layout = None;
            needs_redraw = true;
        }
        self.bg_color_fades
            .retain(|_, fade| fade.start.elapsed().as_secs_f32() < fade.duration_s.max(0.001) + 0.05);
        if !self.bg_color_fades.is_empty() {
            self.cached_layout = None;
            needs_redraw = true;
        }

        if self.styles_dirty {
            let should_redraw = ready_for_screenshot
                || self
                    .last_stylesheet_change
                    .is_some_and(|instant| instant.elapsed() >= STYLES_DEBOUNCE);
            if should_redraw {
                needs_redraw = true;
            }
        }

        if let Some(resources) = &self.resources {
            let tick = resources.tick();
            if tick.new_successes > 0 {
                self.cached_layout = None;
                needs_redraw = true;
                if debug::enabled(debug::Target::Res, debug::Level::Debug) {
                    debug::log(
                        debug::Target::Res,
                        debug::Level::Debug,
                        format_args!("res+ n={}", tick.new_successes),
                    );
                }
            }
            pending_resources = resources.pending_count();
        }

        let tick_t0 = std::time::Instant::now();
        let js = js_host::pump(self);
        if std::env::var_os("OAB_LOOP_TRACE").is_some() {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 6 {
                eprintln!("[phase] pump #{} took {}us", n, tick_t0.elapsed().as_micros());
            }
        }
        if js.needs_redraw {
            needs_redraw = true;
        }
        ready_for_screenshot = ready_for_screenshot && js.page_stable;

        // A redraw only consumes the pending stylesheet change when it IS the
        // debounced one, or when every resource is in (so the relayout carried
        // the new styles). The first-layout redraw used to cancel the pending
        // debounce here when both landed in the same tick, and the page then
        // never repainted with the arrived stylesheets.
        let debounce_consumed = self.styles_dirty
            && self
                .last_stylesheet_change
                .is_some_and(|instant| instant.elapsed() >= STYLES_DEBOUNCE);
        if needs_redraw && (debounce_consumed || ready_for_screenshot) {
            self.styles_dirty = false;
            self.last_stylesheet_change = None;
        }

        // Running opacity fades must finish before the screenshot: the
        // capture would otherwise freeze a mid-fade frame. The loop keeps
        // ticking until they drain.
        if !self.opacity_transitions.is_empty() {
            ready_for_screenshot = false;
        }
        if !self.bg_color_fades.is_empty() {
            ready_for_screenshot = false;
        }
        // A running CSS transition changes paint every frame: keep laying
        // out (the fades live inside style resolution) and hold the capture
        // until every transition has drained.
        if self.transitions.borrow().has_active() {
            self.cached_layout = None;
            needs_redraw = true;
            ready_for_screenshot = false;
        }

        // CSS animations run on a wall clock: hold the capture until the
        // --wait-ms deadline (the same semantics the bridge's anim_active
        // gets), otherwise the first stable frame freezes phase --?0. The
        // stylesheet keyframes are known BEFORE the first layout, so the
        // hold applies from the very first tick.
        if self.styles.has_keyframes() {
            let deadline_elapsed = self.wait_ms == 0
                || self.js_page_started.is_some_and(|started| {
                    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX) >= self.wait_ms
                });
            if !deadline_elapsed {
                ready_for_screenshot = false;
            }
        }

        Ok(TickResult {
            needs_redraw,
            ready_for_screenshot,
            pending_resources,
            pointer_locked: js.pointer_locked,
        })
    }

    /// Swaps the newest canvas frames into the cached display list. Returns
    /// false when the patch is impossible (canvas count changed, a frame
    /// appeared that layout never saw, or the cached list is gone) --?the
    /// caller then falls back to a full relayout.
    fn patch_canvas_images(&mut self) -> bool {
        let Some(cached) = self.cached_layout.as_mut() else {
            return false;
        };
        if cached.canvas_image_commands.len() != self.canvas_frames.len() {
            return false;
        }
        for (index, &cmd_index) in cached.canvas_image_commands.iter().enumerate() {
            if cmd_index == usize::MAX {
                return false;
            }
            let Some(frame) = self.canvas_frames[index].clone() else {
                return false;
            };
            match cached.display_list.commands.get_mut(cmd_index) {
                Some(crate::render::DisplayCommand::Image(draw)) => draw.image = frame,
                _ => return false,
            }
        }
        true
    }

    pub fn render(&mut self, painter: &mut dyn Painter, viewport: Viewport) -> Result<(), String> {
        let trace_rex = std::env::var("OAB_TRACE").is_ok();
        let rex_t0 = std::time::Instant::now();
        self.paint_start = std::time::Instant::now();
        self.ensure_styles_for_viewport(viewport)?;
        // :hover is mirrored as a host-side attribute; a fresh bridge snapshot
        // drops it, so re-apply the chain before any style computation.
        self.apply_hover_markers();
        // The page's scripts run at parse time in a browser, before the first
        // paint, and a script that measures the document (getBoundingClientRect,
        // offsetWidth, elementFromPoint) sees real boxes. The host has no
        // painter during construction, so the scripts are deferred to here: the
        // first layout runs with the real text measurer, its element rects go
        // to the bridge, and only then the scripts execute. Without this the
        // bridge answered every pre-layout measurement with an empty rect.
        if self.js_scripts_pending {
            self.js_scripts_pending = false;
            let no_resources = NoResources;
            let base_resources: &dyn ResourceLoader = self
                .resources
                .as_ref()
                .map(|resources| resources as &dyn ResourceLoader)
                .unwrap_or(&no_resources);
            let resources = js_host::CanvasResourceLoader {
                inner: base_resources,
                canvas_frames: &self.canvas_frames,
            };
            let prev_doc_height = self
                .cached_layout
                .as_ref()
                .map(|cached| cached.document_height_px)
                .unwrap_or(0);
            let scrollable = (prev_doc_height - viewport.height_px).max(1);
            let scroll_progress = (self.scroll_y_px as f32 / scrollable as f32).clamp(0.0, 1.0);
            let pre = crate::layout::layout_document(
                &self.document,
                &self.styles,
                painter,
                viewport,
                &resources,
                &mut self.style_cache,
                &self.opacity_transitions,
                &self.bg_color_fades,
                &self.animation_clocks,
                scroll_progress,
                &self.transitions,
            )?;
            if let Some(js) = self.js.as_ref() {
            // cssom-view-1 section 4: push the loaded page URL before any
            // script runs (the error stacks and location.href need it).
            let doc_url = match self.location.as_ref() {
                Some(PageLocation::Url(u)) => u.as_str().to_owned(),
                Some(PageLocation::File(p)) => {
                    let mut s = String::from("file:///");
                    if let Some(ps) = p.to_str() {
                        s.push_str(&ps.replace('\\', "/"));
                    }
                    s
                }
                _ => String::new(),
            };
            if !doc_url.is_empty() {
                js.set_document_url(&doc_url);
            }
                js.set_element_rects(&pre.element_rects);
                let _ = js.run_scripts();
            }
            if std::env::var_os("OAB_TRACE").is_some() {
                eprintln!(
                    "[scripts] deferred start after pre-layout rects={}",
                    pre.element_rects.len()
                );
            }
        }
        // Refreshed canvas frames go straight into the cached display list;
        // only a canvas whose slot does not exist yet forces a relayout.
        if self.canvas_frames_dirty {
            if !self.patch_canvas_images() {
                self.cached_layout = None;
            }
            self.canvas_frames_dirty = false;
        }
        if !self
            .cached_layout
            .as_ref()
            .is_some_and(|cached| cached.viewport == viewport)
        {
            // Viewport units (vw/vh/vmin/vmax) and position percentages are
            // resolved to px while the style is computed, so a cached style
            // from another viewport keeps the OLD numbers: a resized window
            // would lay out `width: 100vw` at the width it was opened at and
            // paint the stale frame over the larger client. Drop the cache.
            self.style_cache.clear();
            let no_resources = NoResources;
            let base_resources: &dyn ResourceLoader = self
                .resources
                .as_ref()
                .map(|resources| resources as &dyn ResourceLoader)
                .unwrap_or(&no_resources);
            let resources = js_host::CanvasResourceLoader {
                inner: base_resources,
                canvas_frames: &self.canvas_frames,
            };

            let layout_start = debug::enabled(debug::Target::Layout, debug::Level::Debug)
                .then(std::time::Instant::now);
            let trace_rlayout = std::env::var("OAB_TRACE").is_ok();
            let rlayout_t0 = std::time::Instant::now();
                let prev_doc_height = self
                .cached_layout
                .as_ref()
                .map(|cached| cached.document_height_px)
                .unwrap_or(0);
            let scrollable = (prev_doc_height - viewport.height_px).max(1);
            let scroll_progress = (self.scroll_y_px as f32 / scrollable as f32).clamp(0.0, 1.0);
            let output =
            crate::layout::layout_document(&self.document, &self.styles, painter, viewport, &resources, &mut self.style_cache, &self.opacity_transitions, &self.bg_color_fades, &self.animation_clocks, scroll_progress, &self.transitions)?;
            if trace_rlayout {
                std::eprintln!(
                    "TRACE rlayout={}ms cmds={}",
                    rlayout_t0.elapsed().as_millis(),
                    output.display_list.commands.len()
                );
            }
        // Network/cssom: the computed styles reached the bridge (the
        // seq map matches the bridge's document JSON numbering). Throttled:
        // the animated pages re-layout every frame — a full per-frame sync
        // (N elements x compute_style x JSON) would eat the frame budget.
        static LAST_STYLE_SYNC: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let last = LAST_STYLE_SYNC.load(std::sync::atomic::Ordering::Relaxed);
        if now_ms.saturating_sub(last) >= 5000 {
            LAST_STYLE_SYNC.store(now_ms, std::sync::atomic::Ordering::Relaxed);
            self.sync_computed_styles();
        }
            if let Some(start) = layout_start {
                let ms: u64 = start.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
                debug::log(
                    debug::Target::Layout,
                    debug::Level::Debug,
                    format_args!(
                        "layout+ ms={ms} vw={} vh={} cmds={} links={} h={}",
                        viewport.width_px,
                        viewport.height_px,
                        output.display_list.commands.len(),
                        output.link_regions.len(),
                        output.document_height_px
                    ),
                );
            }
            let canvas_rects = output.canvas_rects;
            // Fold the play-state transitions the engine observed: Pause pins
            // the element's phase, Resume makes the live clock continue from
            // it (paused_total accumulates the paused span).
            for (key, event) in output.animation_clock_events {
                let clock = self.animation_clocks.entry(key).or_default();
                match event {
                    crate::layout::AnimationClockEvent::Pause { frozen_ms } => {
                        clock.paused = true;
                        clock.frozen_ms = frozen_ms;
                    }
                    crate::layout::AnimationClockEvent::Resume { paused_total_ms } => {
                        clock.paused = false;
                        clock.paused_total_ms = paused_total_ms;
                    }
                }
            }
            // Publish the element boxes before moving them into the cache.
            if let Some(js) = self.js.as_ref() {
                js.set_element_rects(&output.element_rects);
            }
            // The pointer may now hit a different element (new layout /
            // scroll / DOM change): update the hover chain for the next frame.
            if self.refresh_hover_chain_from_rects(&output.element_rects) {
                self.needs_redraw_after_hover = true;
                self.sync_computed_styles();
            }
            self.cached_layout = Some(CachedLayout {
                viewport,
                display_list: output.display_list,
                link_regions: output.link_regions,
                element_rects: output.element_rects,
                document_height_px: output.document_height_px,
                snap_points: output.snap_points,
                snap_points_mandatory: output.snap_points_mandatory,
                scroll_padding_top_px: output.scroll_padding_top_px,
                scroll_snap_type_none: output.scroll_snap_type_none,
                scroll_anchor_exclusions: output.scroll_anchor_exclusions,
                canvas_background_color: output.canvas_background_color,
                canvas_image_commands: output.canvas_image_commands,
                css_animations_active: output.css_animations_active,
                range_inputs: output.range_inputs,
            });

            // css-viewport-1 section 6: apply the pending #fragment scroll
            // now that the element rects exist (the pre-run ticks have no
            // painter, so the layout only materialises here). A REMOTE page
            // loads asynchronously: the fragment stays pending until the
            // document is final, or it would resolve against the
            // placeholder document and be consumed before the real
            // content (the acid2's test.html#top).
            let page_loading = self
                .url_loader
                .as_ref()
                .map(|loader| !loader.html_loaded)
                .unwrap_or(false);
            if !page_loading {
                if let Some(fragment) = self.pending_fragment.take() {
                    self.scroll_to_fragment(&fragment);
                }
            }

            self.set_viewport(viewport);
            if self.js.is_some()
                && js_host::canvas_rects_match_document(&self.document, &canvas_rects)
            {
                if let Some(js) = self.js.as_ref() {
                    for (index, rect) in canvas_rects.iter().enumerate() {
                        js.set_canvas_rect(
                            index,
                            rect.x as f64,
                            rect.y as f64,
                            rect.width as f64,
                            rect.height as f64,
                        );
                    }
                }
            }
        }

        painter.clear()?;

        if let Some(cached) = &self.cached_layout {
            let viewport_width_px = viewport.width_px.max(0);
            let viewport_height_px = viewport.height_px.max(0);

            let max_scroll_y_px = cached
                .document_height_px
                .saturating_sub(viewport_height_px)
                .max(0);
            // css-scroll-anchoring-1: when the previous layout was at the
            // bottom and the document grew, the viewport stays anchored to
            // the new content (the follow-on content becomes visible).
            if let Some(prev) = &self.cached_layout {
                let prev_max = prev
                    .document_height_px
                    .saturating_sub(viewport_height_px)
                    .max(0);
                let grew = cached.document_height_px > prev.document_height_px;
                // css-scroll-anchoring-1: the overflow-anchor: none
                // elements' ranges gate the follow — when the viewport
                // bottom area overlaps an exclusion, the growth near it
                // does not drag the scroll (the per-element opt-out).
                let viewport_bottom = self.scroll_y_px + viewport_height_px;
                let excluded = cached
                    .scroll_anchor_exclusions
                    .iter()
                    .any(|(y, h)| *y <= viewport_bottom && viewport_bottom <= y + h);
                if grew && self.scroll_y_px >= prev_max && !excluded {
                    let delta =
                        cached.document_height_px - prev.document_height_px;
                    self.scroll_y_px = (self.scroll_y_px + delta).min(max_scroll_y_px);
                }
            }
            if self.scroll_y_px > max_scroll_y_px {
                self.scroll_y_px = max_scroll_y_px;
            }
            if self.scroll_y_px < 0 {
                self.scroll_y_px = 0;
            }
            let scroll_y_px = self.scroll_y_px;
            // overflow:hidden clip stack: PushClipRect/PopClip pairs push/pop,
            // and every axis-aligned draw below intersects its bounds with
            // the stack (commands under a paint transform pass through).
            let mut clip_stack: Vec<crate::render::DrawRect> = Vec::new();
            // clip-path polygon clips, resolved to device px. They compose
            // with each other and with the rect clip by intersection.
            let mut polygon_clip_stack: Vec<Vec<(f32, f32)>> = Vec::new();

            if let Some(color) = cached.canvas_background_color {
                painter.fill_rect(0, 0, viewport_width_px, viewport_height_px, color)?;
            }

            let mut fixed_depth = 0usize;
            let mut sticky_offsets: Vec<i32> = Vec::new();
            let mut transform_depth = 0usize;

            if std::env::var_os("OAB_DL_TRACE").is_some() {
                for (ci, cmd) in cached.display_list.commands.iter().enumerate() {
                    let d = format!("{}", match cmd {
                        crate::render::DisplayCommand::PushTransform(m) => format!(
                            "Xf [{:.2},{:.2},{:.2}][{:.2},{:.2},{:.2}]",
                            m[0], m[1], m[2], m[3], m[4], m[5]
                        ),
                        crate::render::DisplayCommand::PushClipRect(r) => format!(
                            "Clip {}x{} @ {},{}",
                            r.width_px, r.height_px, r.x_px, r.y_px
                        ),
                        crate::render::DisplayCommand::Rect(r) => format!(
                            "Rect {}x{} @ {},{} c=({},{},{},{})",
                            r.width_px, r.height_px, r.x_px, r.y_px,
                            r.color.r, r.color.g, r.color.b, r.color.a
                        ),
                        crate::render::DisplayCommand::RadialGradientRect(r) => format!(
                            "Radial {}x{} @ {},{}",
                            r.width_px, r.height_px, r.x_px, r.y_px
                        ),
                        crate::render::DisplayCommand::LinearGradientRect(r) => format!(
                            "Linear {}x{} @ {},{} rad={} stops={} rep={}",
                            r.width_px, r.height_px, r.x_px, r.y_px, r.radius_px,
                            r.stops.len(), r.repeating
                        ),
                        crate::render::DisplayCommand::Image(i) => format!(
                            "Image {}x{} @ {},{}",
                            i.width_px, i.height_px, i.x_px, i.y_px
                        ),
                        other => {
                            let d = format!("{other:?}");
                            d[..d.len().min(200)].to_owned()
                        }
                    });
                    eprintln!("[dl] {ci} {d}");
                }
            }
            // Per-command-kind timing (OAB_FPS): finds the expensive paint
            // operations without guessing.
            let mut cmd_cost: std::collections::HashMap<&'static str, u64> =
                std::collections::HashMap::new();
            let profile_cmds = std::env::var_os("OAB_FPS").is_some();
            for cmd in &cached.display_list.commands {
                let kind: &'static str = match cmd {
                    DisplayCommand::Rect(_) => "rect",
                    DisplayCommand::RoundedRect(_) => "rounded",
                    DisplayCommand::RoundedRectBorder(_) => "rounded_border",
                    DisplayCommand::ArcBorderTop(_) => "arc",
                    DisplayCommand::LinearGradientRect(_) => "linear_grad",
                    DisplayCommand::RadialGradientRect(_) => "radial_grad",
                    DisplayCommand::Text(_) => "text",
                    DisplayCommand::Svg(_) => "svg",
                    DisplayCommand::Image(_) => "image",
                    DisplayCommand::PushClipRect(_) | DisplayCommand::PopClip => "clip",
                    DisplayCommand::PushPolygonClip(_) | DisplayCommand::PopPolygonClip => "clip",
                    DisplayCommand::PushOpacity(_) | DisplayCommand::PopOpacity(_) => "opacity",
                    DisplayCommand::PushTransform(_) | DisplayCommand::PopTransform => "transform",
                    _ => "other",
                };
                let cmd_start = if profile_cmds {
                    Some(std::time::Instant::now())
                } else {
                    None
                };
                match cmd {
                    DisplayCommand::PushFixed => {
                        fixed_depth = fixed_depth.saturating_add(1);
                    }
                    DisplayCommand::PopFixed => {
                        fixed_depth = fixed_depth.saturating_sub(1);
                    }
                    DisplayCommand::PushSticky {
                        element_y: _,
                        element_height,
                        container_y,
                        container_height,
                        top_px,
                    } => {
                        // css-position-3 section 6: the element scrolls with
                        // the flow until its sticky threshold, then pins
                        // within its container. The offset shifts the
                        // enclosed commands' y.
                        let shift = scroll_y_px
                            .saturating_add(*top_px)
                            .saturating_sub(*container_y)
                            .clamp(0, container_height.saturating_sub(*element_height).max(0));
                        sticky_offsets.push(shift);
                    }
                    DisplayCommand::PopSticky => {
                        sticky_offsets.pop();
                    }
                    DisplayCommand::PushTransform(matrix) => {
                        transform_depth = transform_depth.saturating_add(1);
                        painter.push_transform(matrix)?;
                    }
                    DisplayCommand::PopTransform => {
                        transform_depth = transform_depth.saturating_sub(1);
                        painter.pop_transform()?;
                    }
                    DisplayCommand::PushOpacity(opacity) => painter.push_opacity(*opacity)?,
                    DisplayCommand::PopOpacity(opacity) => painter.pop_opacity(*opacity)?,
                    DisplayCommand::PushClipRect(rect) => {
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        clip_stack.push(crate::render::DrawRect {
                            x_px: rect.x_px,
                            y_px,
                            width_px: rect.width_px,
                            height_px: rect.height_px,
                            color: rect.color,
                        });
                        painter.push_clip_rect(rect.x_px, y_px, rect.width_px, rect.height_px)?;
                    }
                    DisplayCommand::PopClip => {
                        clip_stack.pop();
                        painter.pop_clip()?;
                    }
                    DisplayCommand::PushPolygonClip(clip) => {
                        // Percent vertices resolve against the element's border
                        // box, and the box scrolls like every other draw.
                        let mut points = clip.resolve_points();
                        if fixed_depth == 0 {
                            for (_, y) in points.iter_mut() {
                                *y -= scroll_y_px as f32;
                            }
                        }
                        polygon_clip_stack.push(points);
                    }
                    DisplayCommand::PopPolygonClip => {
                        polygon_clip_stack.pop();
                    }
                    DisplayCommand::BackdropBlur(rect) => {
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        // Under a paint transform the backdrop region is not
                        // axis-aligned: skip (v1 limitation, matches clip).
                        if transform_depth == 0
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                            )
                        {
                            if let Some((x, y, w, h)) = clip_rect_to_viewport(
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                                viewport_width_px,
                                viewport_height_px,
                            )
                            .and_then(|(x, y, w, h)| {
                                clip_against_stack(&clip_stack, x, y, w, h)
                            }) {
                                painter.draw_backdrop_blur(x, y, w, h, rect.radius_px)?;
                            }
                        }
                    }
                    DisplayCommand::Rect(rect) => {
                        if std::env::var_os("OAB_CSS_DEBUG").is_some() && fixed_depth > 0 {
                            eprintln!(
                                "[fixdbg] rect {}x{} @ {},{} depth={} clip_stack={}",
                                rect.width_px, rect.height_px, rect.x_px, rect.y_px, fixed_depth, clip_stack.len()
                            );
                        }
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        // Under a paint transform the geometry is mapped through
                        // an arbitrary affine, so axis-aligned viewport clipping
                        // would cut rotated corners: pass through and let the
                        // device clip.
                        if transform_depth > 0 {
                            painter.fill_rect(rect.x_px, y_px, rect.width_px, rect.height_px, rect.color)?;
                        } else if let Some(spans) = polygon_clip_spans(
                            &polygon_clip_stack,
                            rect.x_px,
                            y_px,
                            rect.width_px,
                            rect.height_px,
                        ) {
                            // clip-path: one fill per surviving span.
                            for (sx, sy, sw, sh) in spans {
                                if let Some((x, y, w, h)) = clip_rect_to_viewport(
                                    sx,
                                    sy,
                                    sw,
                                    sh,
                                    viewport_width_px,
                                    viewport_height_px,
                                )
                                .and_then(|(x, y, w, h)| {
                                    clip_against_stack(&clip_stack, x, y, w, h)
                                }) {
                                    painter.fill_rect(x, y, w, h, rect.color)?;
                                }
                            }
                        } else if let Some((x, y, w, h)) = clip_rect_to_viewport(
                            rect.x_px,
                            y_px,
                            rect.width_px,
                            rect.height_px,
                            viewport_width_px,
                            viewport_height_px,
                        )
                        .and_then(|(x, y, w, h)| {
                            clip_against_stack(&clip_stack, x, y, w, h)
                        }) {
                            painter.fill_rect(x, y, w, h, rect.color)?;
                        }
                    }
                    DisplayCommand::LinearGradientRect(rect) => {
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        let translated = crate::render::DrawLinearGradientRect {
                            x_px: rect.x_px,
                            y_px,
                            width_px: rect.width_px,
                            height_px: rect.height_px,
                            direction: rect.direction,
                            start_color: rect.start_color,
                            end_color: rect.end_color,
                            radius_px: rect.radius_px,
                            stops: rect.stops.clone(),
                            stops_css: rect.stops_css.clone(),
                            repeating: rect.repeating,
                        };
                        if let Some(spans) = polygon_clip_spans(
                            &polygon_clip_stack,
                            translated.x_px,
                            translated.y_px,
                            translated.width_px,
                            translated.height_px,
                        ) {
                            for (sx, sy, sw, sh) in spans {
                                fill_linear_gradient_rect_clipped(painter, &translated, sx, sy, sw, sh)?;
                            }
                        } else if let Some((x, y, w, h)) = clip_rect_to_viewport(
                            translated.x_px,
                            translated.y_px,
                            translated.width_px,
                            translated.height_px,
                            viewport_width_px,
                            viewport_height_px,
                        ) {
                            fill_linear_gradient_rect_clipped(painter, &translated, x, y, w, h)?;
                        }
                    }
                    DisplayCommand::RadialGradientRect(rect) => {
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        // The gradient keeps its own geometry: only skip boxes
                        // that are entirely off-screen.
                        if clip_rect_to_viewport(
                            rect.x_px,
                            y_px,
                            rect.width_px,
                            rect.height_px,
                            viewport_width_px,
                            viewport_height_px,
                        )
                        .is_some()
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                            )
                        {
                            painter.fill_radial_gradient_rect(
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                                rect.radius_px,
                                &rect,
                            )?;
                        }
                    }
                    DisplayCommand::RoundedRect(rect) => {
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        if rect.width_px > 0
                            && rect.height_px > 0
                            && y_px < viewport_height_px
                            && y_px.saturating_add(rect.height_px) > 0
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                            )
                        {
                            painter.fill_rounded_rect(
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                                rect.radius_px,
                                rect.color,
                            )?;
                        }
                    }
                    DisplayCommand::RoundedRectBorder(rect) => {
                        let y_px = if fixed_depth > 0 {
                            rect.y_px
                        } else {
                            rect.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        if rect.width_px > 0
                            && rect.height_px > 0
                            && y_px < viewport_height_px
                            && y_px.saturating_add(rect.height_px) > 0
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                            )
                        {
                            painter.stroke_rounded_rect(
                                rect.x_px,
                                y_px,
                                rect.width_px,
                                rect.height_px,
                                rect.radius_px,
                                rect.border_width_px,
                                rect.color,
                            )?;
                        }
                    }
                    DisplayCommand::ArcBorderTop(arc) => {
                        let y_px = if fixed_depth > 0 {
                            arc.y_px
                        } else {
                            arc.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        if arc.width_px > 0
                            && y_px < viewport_height_px
                            && y_px + (arc.radius_y_px.ceil() as i32) > 0
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                arc.x_px,
                                y_px,
                                arc.width_px,
                                arc.radius_y_px.ceil() as i32,
                            )
                        {
                            painter.stroke_top_border_arc(
                                arc.x_px,
                                y_px,
                                arc.width_px,
                                arc.radius_x_px,
                                arc.radius_y_px,
                                arc.border_width_px,
                                arc.color,
                            )?;
                        }
                    }
                    DisplayCommand::Text(text) => {
                        let baseline_y_px = if fixed_depth > 0 {
                            text.y_px
                        } else {
                            text.y_px.saturating_sub(scroll_y_px)
                        };
                        let margin_px = text.style.font_size_px.max(0).saturating_mul(4).max(128);
                        let min_baseline_y_px = -margin_px;
                        let max_baseline_y_px = viewport_height_px.saturating_add(margin_px);
                        if baseline_y_px >= min_baseline_y_px && baseline_y_px <= max_baseline_y_px {
                            let metrics = painter.font_metrics_px(text.style);
                            let top = baseline_y_px.saturating_sub(metrics.ascent_px);
                            let bottom = baseline_y_px.saturating_add(metrics.descent_px);
                            if bottom > 0 && top < viewport_height_px {
                                // A polygon clip keeps only the text runs it
                                // contains whole (the width is measured only
                                // when a clip is actually active).
                                let draw = if polygon_clip_stack.is_empty() {
                                    true
                                } else {
                                    let width_px = painter
                                        .text_width_px(&text.text, text.style)
                                        .unwrap_or(
                                            text.style.font_size_px.max(1)
                                                * text.text.chars().count().max(1) as i32,
                                        );
                                    rect_inside_polygon_clips(
                                        &polygon_clip_stack,
                                        text.x_px,
                                        top,
                                        width_px.max(1),
                                        bottom - top,
                                    )
                                };
                                if draw {
                                    painter.draw_text(text.x_px, baseline_y_px, &text.text, text.style)?;
                                    // CSS text-decoration: underline draws one
                                    // pixel below the baseline, line-through
                                    // half a font size above it.
                                    let has_line = text.style.underline
                                        || text.style.line_through
                                        || text.style.overline;
                                    if has_line {
                                        let width_px = painter
                                            .text_width_px(&text.text, text.style)
                                            .unwrap_or(
                                                text.style.font_size_px.max(1)
                                                    * text.text.chars().count().max(1) as i32,
                                            )
                                            .max(0);
                                        let mid_px = text.style.font_size_px.saturating_div(2).max(1);
                                        let baseline = baseline_y_px;
                                        // css-text-decor-3 section 2.3: the
                                        // decoration color defaults to the
                                        // text color.
                                        let line_color =
                                            text.style.decoration_color.unwrap_or(text.style.color);
                                        // section 2.2: the line pattern.
                                        let mut draw = |y: i32, w: i32, h: i32| {
                                            match text.style.decoration_style {
                                                crate::render::TextDecorStyle::Solid
                                                | crate::render::TextDecorStyle::Wavy => {
                                                    painter.fill_rect(text.x_px, y, w, h, line_color)
                                                }
                                                crate::render::TextDecorStyle::Double => {
                                                    let r = painter.fill_rect(text.x_px, y, w, h, line_color);
                                                    let r2 = painter.fill_rect(text.x_px, y + 2, w, h, line_color);
                                                    r.and(r2)
                                                }
                                                crate::render::TextDecorStyle::Dotted => {
                                                    // 2px dots with 2px gaps.
                                                    let mut r = Ok(());
                                                    let mut x = text.x_px;
                                                    while x < text.x_px + w {
                                                        let seg = 2.min(text.x_px + w - x);
                                                        r = painter.fill_rect(x, y, seg, h, line_color);
                                                        x += 4;
                                                    }
                                                    r
                                                }
                                                crate::render::TextDecorStyle::Dashed => {
                                                    // 4px dashes with 3px gaps.
                                                    let mut r = Ok(());
                                                    let mut x = text.x_px;
                                                    while x < text.x_px + w {
                                                        let seg = 4.min(text.x_px + w - x);
                                                        r = painter.fill_rect(x, y, seg, h, line_color);
                                                        x += 7;
                                                    }
                                                    r
                                                }
                                            }
                                        };
                                        let _ = &mut draw;
                                        // css-text-decor-4: the thickness
                                        // and the underline offset.
                                        let thickness = text
                                            .style
                                            .decoration_thickness_px
                                            .unwrap_or(1)
                                            .max(1);
                                        if text.style.overline {
                                            draw(baseline.saturating_sub(mid_px), width_px, thickness)?;
                                        }
                                        if text.style.underline {
                                            let offset = text
                                                .style
                                                .underline_offset_px
                                                .unwrap_or(1);
                                            draw(baseline.saturating_add(offset), width_px, thickness)?;
                                        }
                                        if text.style.line_through {
                                            draw(baseline.saturating_sub(mid_px), width_px, thickness)?;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    DisplayCommand::Image(image) => {
                        let y_px = if fixed_depth > 0 {
                            image.y_px
                        } else {
                            image.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        if image.width_px > 0
                            && image.height_px > 0
                            && y_px < viewport_height_px
                            && y_px.saturating_add(image.height_px) > 0
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                image.x_px,
                                y_px,
                                image.width_px,
                                image.height_px,
                            )
                        {
                            painter.draw_image(
                                image.x_px,
                                y_px,
                                image.width_px,
                                image.height_px,
                                image.image.as_ref(),
                                image.opacity,
                            )?;
                        }
                    }
                    DisplayCommand::BackgroundImage(bg) => {
                        if std::env::var_os("OAB_IMG_DIAG").is_some() {
                            eprintln!("[imgdiag] paint nat={}x{} box={}x{} clip={:?} origin={:?} repeat={}", bg.image.width, bg.image.height, bg.width_px, bg.height_px, bg.clip, bg.origin, bg.repeat);
                        }
                        let nat_w = bg.image.width.max(1) as f32;
                        let nat_h = bg.image.height.max(1) as f32;
                        let box_w = bg.width_px.max(1) as f32;
                        let box_h = bg.height_px.max(1) as f32;
                        // css-backgrounds-3 section 2.9: the tile size.
                        let (tile_w, tile_h) = match bg.size {
                            crate::style::BackgroundSize::Auto => (nat_w, nat_h),
                            crate::style::BackgroundSize::Cover => {
                                let s = (box_w / nat_w).max(box_h / nat_h);
                                (nat_w * s, nat_h * s)
                            }
                            crate::style::BackgroundSize::Contain => {
                                let s = (box_w / nat_w).min(box_h / nat_h);
                                (nat_w * s, nat_h * s)
                            }
                            crate::style::BackgroundSize::Explicit(w, h) => {
                                let tw = if w > 0.0 { w } else { nat_w };
                                let th = if h > 0.0 { h } else { nat_h };
                                (tw, th)
                            }
                            crate::style::BackgroundSize::Percent(w, h) => {
                                let tw = if w > 0.0 { box_w * w / 100.0 } else { nat_w };
                                let th = if h > 0.0 { box_h * h / 100.0 } else { nat_h };
                                (tw, th)
                            }
                        };
                        let image_w = tile_w.round().max(1.0) as i32;
                        let image_h = tile_h.round().max(1.0) as i32;
                        // section 2.6: the position offsets the first tile by
                        // the percentage of the leftover space.
                        let (pos_x, pos_y) = bg.position;
                        // css-backgrounds-3 section 2.5: the fixed
                        // attachment's positioning area is the viewport —
                        // the tiles anchor there (the scroll-independent).
                        // section 2.8: the percentages resolve against the
                        // positioning area's size; the painting area (the
                        // clip) stays the element's box either way.
                        let (org_x, org_y, org_w, org_h) = if bg.attachment == 1 {
                            (0, 0, viewport_width_px, viewport_height_px)
                        } else {
                            bg.origin
                        };
                        let (pos_px_x, pos_px_y) = bg.position_px;
                        let origin_x = org_x
                            + pos_px_x.round() as i32
                            + (((org_w.max(1) as f32) - tile_w) * pos_x / 100.0).round() as i32;

                        let origin_y = org_y
                            + pos_px_y.round() as i32
                            + (((org_h.max(1) as f32) - tile_h) * pos_y / 100.0).round() as i32;
                        let repeat_x = bg.repeat == 0 || bg.repeat == 2;
                        let repeat_y = bg.repeat == 0 || bg.repeat == 3;
                        // The tiles tile the ORIGIN rect (css-backgrounds-3
                        let cols = if repeat_x {
                            (org_w.max(1) + image_w - 1) / image_w.max(1)
                        } else {
                            1
                        };
                        let rows = if repeat_y {
                            (org_h.max(1) + image_h - 1) / image_h.max(1)
                        } else {
                            1
                        };
                        // The painting-area clip (css-backgrounds-3 section
                        // 2.7): the tiles never paint outside it.
                        let (clip_x, clip_y, clip_w, clip_h) = bg.clip;
                        // The painting area (the element's box) is recorded
                        // in document coordinates; the painter's canvas is
                        // viewport space — the clip follows the same scroll
                        // adjustment as the drawn content. The fixed
                        // attachment's tiles anchor to the viewport, so
                        // their painting area moves with the scroll too.
                        let clip_y_px = if fixed_depth > 0 {
                            clip_y
                        } else {
                            clip_y.saturating_sub(scroll_y_px)
                        };
                        painter.push_clip_rect(clip_x, clip_y_px, clip_w, clip_h)?;
                        // The many-tile case: pre-compose the tiled region
                        // into ONE image and draw it once. The windows
                        // painter creates a full D2D bitmap per draw_image —
                        // 1152 tiles/frame starved the window message loop
                        // (Application Hang 1002, the user's acid2 report).
                        if cols as u64 * rows as u64 > 16
                            && bg.image.width as u64 * bg.image.height as u64 <= 4096
                        {
                            // The many-tile case: pre-compose the tiled
                            // region into ONE image and draw it once. The
                            // windows painter creates a full D2D bitmap per
                            // draw_image — 1152 tiles/frame starved the
                            // window message loop (Application Hang 1002).
                        // The compose region: the painting area (clip)
                        // intersected with the positioning area and the
                        // viewport. A fixed attachment's positioning area IS
                        // the viewport (SCREEN space): the element's clip is
                        // recorded in DOCUMENT coordinates and must convert
                        // to screen (the scroll moves the element, not the
                        // viewport-anchored tiles) — the acid2's scrolled
                        // page had clip y=2718 intersect the 0..960 viewport
                        // to an empty region and every tile vanished. The
                        // scroll attachment works in document space on both
                        // sides (no viewport cap: the pushed clip crops the
                        // invisible part).
                        let (clip_x0, clip_y0, clip_w0, clip_h0) = bg.clip;
                        let clip_y0 = if bg.attachment == 1 && fixed_depth == 0 {
                            clip_y0.saturating_sub(scroll_y_px)
                        } else {
                            clip_y0
                        };
                        let cx0 = clip_x0.max(org_x).max(0);
                        let cy0 = clip_y0.max(org_y).max(0);
                        let mut cx1 = clip_x0
                            .saturating_add(clip_w0)
                            .min(org_x.saturating_add(org_w));
                        let mut cy1 = clip_y0
                            .saturating_add(clip_h0)
                            .min(org_y.saturating_add(org_h));
                        if bg.attachment == 1 || fixed_depth > 0 {
                            cx1 = cx1.min(viewport_width_px);
                            cy1 = cy1.min(viewport_height_px);
                        }
                        let comp_w = cx1.saturating_sub(cx0).min(2048);
                        let comp_h = cy1.saturating_sub(cy0).min(2048);
                        if comp_w <= 0 || comp_h <= 0 {
                            // Nothing of the grid shows through this clip.
                            painter.pop_clip()?;
                            continue;
                        }
                        let tile_w_i = image_w.max(1);
                        let tile_h_i = image_h.max(1);
                        let phase_x = (cx0 - origin_x).rem_euclid(tile_w_i);
                        let phase_y = (cy0 - origin_y).rem_euclid(tile_h_i);
                        // The compose renders at DEVICE resolution: the tile
                        // grid at a fractional device size (2 CSS px = 2.5
                        // device px at 125% scaling) must blend at the square
                        // edges — the orange-yellow pattern modern browsers
                        // show (the reference's olive pixels); a CSS-px
                        // compose with a NEAREST upscale lost the blends.
                        let dscale = painter.device_scale().max(0.25);
                        let comp_w_dev =
                            ((comp_w as f32) * dscale).round().max(1.0) as i32;
                        let comp_h_dev =
                            ((comp_h as f32) * dscale).round().max(1.0) as i32;
                        let cache_key = (
                            std::sync::Arc::as_ptr(&bg.image) as usize,
                            cx0,
                            cy0,
                            comp_w,
                            comp_h,
                            phase_x,
                            phase_y,
                            (dscale * 1024.0).round() as i32,
                        );
                        let comp_image: Option<
                            std::sync::Arc<crate::image::Argb32Image>,
                        > = self.tile_composite_cache.get(&cache_key).cloned();
                        let comp_image = match comp_image {
                            Some(image) => Some(image),
                            None => {
                                let mut comp: Vec<u8> = vec![
                                    0;
                                    comp_w_dev as usize
                                        * comp_h_dev as usize
                                        * 4
                                ];
                                let src_stride = bg.image.row_stride_bytes();
                                let src_w = bg.image.width.max(1) as usize;
                                let src_h = bg.image.height.max(1) as usize;
                                let src_w_f = src_w as f32;
                                let src_h_f = src_h as f32;
                                let tile_w_f = tile_w_i as f32;
                                let tile_h_f = tile_h_i as f32;
                                for dty in 0..comp_h_dev {
                                    let css_y = cy0 as f32
                                        + (dty as f32 + 0.5) / dscale;
                                    let ty_pos = (css_y
                                        - origin_y as f32)
                                        .rem_euclid(tile_h_f);
                                    let sy = ty_pos / tile_h_f * src_h_f;
                                    let y0i =
                                        (sy.floor() as usize) % src_h;
                                    let y1i = (y0i + 1) % src_h;
                                    let fy = sy - sy.floor();
                                    let row0 = &bg.image.data
                                        [y0i * src_stride
                                            ..y0i * src_stride + src_w * 4];
                                    let row1 = &bg.image.data
                                        [y1i * src_stride
                                            ..y1i * src_stride + src_w * 4];
                                    for dtx in 0..comp_w_dev {
                                        let css_x = cx0 as f32
                                            + (dtx as f32 + 0.5) / dscale;
                                        let tx_pos = (css_x
                                            - origin_x as f32)
                                            .rem_euclid(tile_w_f);
                                        let sx = tx_pos / tile_w_f * src_w_f;
                                        let x0i =
                                            (sx.floor() as usize) % src_w;
                                        let x1i = (x0i + 1) % src_w;
                                        let fx = sx - sx.floor();
                                        let dst_off = (dty as usize
                                            * comp_w_dev as usize
                                            + dtx as usize)
                                            * 4;
                                        // Bilinear over the premultiplied
                                        // channels: the transparent/black
                                        // neighbour blends the yellow edge
                                        // (the checker's sub-pixel look).
                                        for ch in 0..4 {
                                            let p00 =
                                                row0[x0i * 4 + ch] as f32;
                                            let p10 =
                                                row0[x1i * 4 + ch] as f32;
                                            let p01 =
                                                row1[x0i * 4 + ch] as f32;
                                            let p11 =
                                                row1[x1i * 4 + ch] as f32;
                                            let top =
                                                p00 + (p10 - p00) * fx;
                                            let bottom =
                                                p01 + (p11 - p01) * fx;
                                            let v = top
                                                + (bottom - top) * fy;
                                            comp[dst_off + ch] =
                                                v.round().clamp(0.0, 255.0)
                                                    as u8;
                                        }
                                    }
                                }
                                match crate::image::Argb32Image::new(
                                    comp_w_dev as u32,
                                    comp_h_dev as u32,
                                    comp,
                                ) {
                                    Ok(image) => {
                                        let image = std::sync::Arc::new(image);
                                        if self.tile_composite_cache.len() > 32 {
                                            self.tile_composite_cache.clear();
                                        }
                                        self.tile_composite_cache
                                            .insert(cache_key, image.clone());
                                        Some(image)
                                    }
                                    Err(_) => None,
                                }
                            }
                        };
                        if let Some(image) = comp_image {
                            let comp_ty = if fixed_depth > 0 || bg.attachment == 1 {
                                cy0
                            } else {
                                cy0.saturating_sub(scroll_y_px)
                            };
                            painter.draw_image(
                                cx0, comp_ty, comp_w, comp_h, &image, 255,
                            )?;
                            painter.pop_clip()?;
                            continue;
                        }
                    }
                        for row in 0..rows {
                            for col in 0..cols {
                                let tx = origin_x + col * image_w;
                                let ty = origin_y + row * image_h;
                                // The scrolled tile position for the visibility
                                // test; tiles outside the viewport are skips.
                                // css-backgrounds-3 section 2.5: the fixed
                                // attachment anchors to the viewport — its
                                // tiles never subtract the scroll.
                                let ty_px = if fixed_depth > 0 || bg.attachment == 1 {
                                    ty
                                } else {
                                    ty.saturating_sub(scroll_y_px)
                                };
                                if image_w <= 0
                                    || image_h <= 0
                                    || ty_px >= viewport_height_px
                                    || ty_px.saturating_add(image_h) <= 0
                                    || !rect_inside_polygon_clips(
                                        &polygon_clip_stack,
                                        tx,
                                        ty_px,
                                        image_w,
                                        image_h,
                                    )
                                {
                                    continue;
                                }
                                painter.draw_image(
                                    tx,
                                    ty_px,
                                    image_w,
                                    image_h,
                                    bg.image.as_ref(),
                                    255,
                                )?;
                            }
                        }
                        painter.pop_clip()?;
                    }
                    DisplayCommand::Svg(svg) => {
                        let y_px = if fixed_depth > 0 {
                            svg.y_px
                        } else {
                            svg.y_px.saturating_sub(scroll_y_px.saturating_sub(Self::sticky_current(&sticky_offsets)))
                        };
                        if svg.width_px > 0
                            && svg.height_px > 0
                            && y_px < viewport_height_px
                            && y_px.saturating_add(svg.height_px) > 0
                            && rect_inside_polygon_clips(
                                &polygon_clip_stack,
                                svg.x_px,
                                y_px,
                                svg.width_px,
                                svg.height_px,
                            )
                        {
                            painter.draw_svg(
                                svg.x_px,
                                y_px,
                                svg.width_px,
                                svg.height_px,
                                svg.svg_xml.as_ref(),
                                svg.opacity,
                            )?;
                        }
                    }
                }
                if let Some(start) = cmd_start {
                    let ms = start.elapsed().as_micros() as u64;
                    *cmd_cost.entry(kind).or_insert(0) += ms;
                }
            }
            if profile_cmds {
                let mut costs: Vec<(&&str, &u64)> = cmd_cost.iter().collect();
                costs.sort_by_key(|(_, v)| std::cmp::Reverse(**v));
                let total: u64 = costs.iter().map(|(_, v)| **v).sum();
                let parts: Vec<String> = costs
                    .iter()
                    .take(6)
                    .map(|(k, v)| format!("{}={}us", k, v))
                    .collect();
                eprintln!("[cmd-cost] total={}us {}", total, parts.join(" "));
            }
        }

        if trace_rex {
            std::eprintln!("TRACE rtotal={}ms", rex_t0.elapsed().as_millis());
        }
        let flush_t0 = std::time::Instant::now();
        painter.flush()?;
        if trace_rex {
            std::eprintln!("TRACE flush {}ms", flush_t0.elapsed().as_millis());
        }
        Ok(())
    }

    fn mouse_down(
        &mut self,
        x_px: i32,
        y_px: i32,
        viewport: Viewport,
    ) -> Result<TickResult, String> {
        // A range input under the pointer is handled by the host: js_core's
        // hit test resolves the point against its own layout of the snapshot,
        // which for class-styled flex pills disagrees with the engine's render
        // (a click on the slider reached the pause button). Drive the value
        // here and keep the gesture away from the page's other handlers.
        if let Some(hit) = self.range_input_at(x_px, y_px, viewport) {
            // Capture the key BEFORE the drag invalidates the cached layout:
            // range_input_at needs that cache, and a re-query after
            // cached_layout = None would return None -- leaving slider_drag
            // unset so the mouseup forwarded and the bridge synthesised a
            // click that js_core's hit test resolved to the pause button.
            let key = hit.key.clone();
            let tick = self.range_input_drag_to(x_px, y_px, viewport)?;
            self.slider_drag = Some(key);
            return Ok(tick);
        }
        js_host::forward_mouse(self, "mousedown", x_px, y_px);
        let Some(cached) = self
            .cached_layout
            .as_ref()
            .filter(|cached| cached.viewport == viewport)
        else {
            return Ok(TickResult::default());
        };

        let Some(href) = cached
            .link_regions
            .iter()
            .rev()
            .find(|region| {
                let hit_y_px = if region.is_fixed {
                    y_px
                } else {
                    y_px.saturating_add(self.scroll_y_px)
                };
                region.contains_point(x_px, hit_y_px)
            })
            .map(|region| region.href.clone())
        else {
            return Ok(TickResult::default());
        };

        self.navigate_href(href.as_ref())?;
        Ok(TickResult {
            needs_redraw: true,
            ready_for_screenshot: false,
            pending_resources: 0,
            pointer_locked: false,
        })
    }

    pub fn sticky_current(sticky_offsets: &[i32]) -> i32 {
    sticky_offsets.last().copied().unwrap_or(0)
}

pub fn mouse_wheel(&mut self, delta_y_px: i32, viewport: Viewport) -> Result<TickResult, String> {
        if delta_y_px == 0 {
            return Ok(TickResult {
                needs_redraw: false,
                ready_for_screenshot: true,
                pending_resources: 0,
            pointer_locked: false,
            });
        }

        let next_unclamped = self.scroll_y_px.saturating_add(delta_y_px).max(0);
        let max_scroll_y_px = self
            .cached_layout
            .as_ref()
            .filter(|cached| cached.viewport == viewport)
            .map(|cached| {
                cached
                    .document_height_px
                    .saturating_sub(viewport.height_px.max(0))
                    .max(0)
            })
            .unwrap_or(i32::MAX);
        let mut next = next_unclamped.min(max_scroll_y_px);
        // css-scroll-snap-1 section 5: after scrolling, snap to the nearest
        // snap point's scroll position (the point lands at the scrollport's
        // start; the center/end forms map to their offsets).
        if let Some(cached) = &self.cached_layout {
            if !cached.snap_points.is_empty() && !cached.scroll_snap_type_none {
                let viewport_height = viewport.height_px.max(1);
                // css-scroll-snap-1 section 6: the scrollport's snap
                // padding offsets the alignment position (the point lands at
                // the padded edge; the recorded scroll_padding_top feeds the
                // offset).
                let pad_top = cached.scroll_padding_top_px.unwrap_or(0);
                let targets: Vec<i32> = cached
                    .snap_points
                    .iter()
                    .map(|point| point.saturating_sub(pad_top).max(0))
                    .collect();
                // css-scroll-snap-1: a scroll-snap-stop: always point
                // between the previous and the next scroll position must be
                // landed on (the mandatory pass-through).
                if let Some(mandatory) = cached
                    .snap_points_mandatory
                    .iter()
                    .copied()
                    .find(|point| {
                        (*point - self.scroll_y_px) * (*point - next) <= 0
                    })
                {
                    next = mandatory.min(max_scroll_y_px);
                    self.scroll_y_px = next;
                    return Ok(TickResult {
                        needs_redraw: true,
                        ready_for_screenshot: true,
                        pending_resources: 0,
                        pointer_locked: false,
                    });
                }
                // Snap when the scroll lands within half a viewport of a
                // snap point (the proximity rule approximated for the wheel).
                let nearest = targets
                    .iter()
                    .copied()
                    .min_by_key(|point| (*point - next).abs())
                    .unwrap_or(next);
                if (nearest - next).abs() <= viewport_height / 2 {
                    next = nearest.min(max_scroll_y_px);
                }
            }
        }
        let changed = next != self.scroll_y_px;
        self.scroll_y_px = next;
        // cssom-view-1: the page scripts' window.scrollY mirrors the scroll.
        if changed {
            if let Some(js) = &self.js {
                js.set_scroll(0.0, self.scroll_y_px as f64);
            }
        }
        Ok(TickResult {
            needs_redraw: changed,
            ready_for_screenshot: true,
            pending_resources: 0,
            pointer_locked: false,
        })
    }
}


impl BrowserApp {
    fn maybe_push_history(&mut self, previous: Option<PageLocation>) {
        let Some(previous) = previous else {
            return;
        };
        if self
            .location
            .as_ref()
            .is_some_and(|current| current == &previous)
        {
            return;
        }
        self.history.push(previous);
    }

    fn navigate_to_location(&mut self, location: PageLocation) -> Result<(), String> {
        match location {
            PageLocation::Url(url) => self.begin_url_navigation(url),
            PageLocation::File(path) => self.load_file(&path),
        }
    }

    fn go_back(&mut self) -> Result<TickResult, String> {
        while let Some(location) = self.history.pop() {
            if self.navigate_to_location(location).is_ok() {
                return Ok(TickResult {
                    needs_redraw: true,
                    ready_for_screenshot: false,
                    pending_resources: 0,
            pointer_locked: false,
                });
            }
        }
        Ok(TickResult::default())
    }

    /// Mirrors the current :hover chain onto the host DOM as a transient
    /// attribute so the selector matcher's :hover branch can see it. The
    /// attribute is not part of a bridge snapshot; the pump/render re-applies it.
    fn apply_hover_markers(&mut self) {
        fn walk(element: &mut crate::dom::Element, next: &mut i32, chain: &[i32]) {
            if element.name == "__pseudo" {
                return;
            }
            let seq = *next;
            *next += 1;
            if chain.contains(&seq) {
                element
                    .attributes
                    .set("data-oab-hover", "1".to_owned());
            } else {
                element.attributes.remove("data-oab-hover");
            }
            for child in &mut element.children {
                match child {
                    crate::dom::Node::Element(child) => walk(child, next, chain),
                    crate::dom::Node::Text(_) => *next += 1,
                }
            }
        }
        let chain = self.hover_chain.clone();
        let mut next = 1;
        walk(&mut self.document.root, &mut next, &chain);
    }

    /// Recomputes the hover chain from a fresh set of element boxes. Returns
    /// true when the chain changed (markers were updated; a relayout is needed).
    fn refresh_hover_chain_from_rects(&mut self, rects: &[crate::layout::ElementRect]) -> bool {
        let chain = match self.last_pointer_px {
            Some((x, y)) => {
                hover_chain_at(rects, &self.document, self.scroll_y_px, x, y)
            }
            None => Vec::new(),
        };
        if chain == self.hover_chain {
            return false;
        }
        self.hover_chain = chain;
        self.apply_hover_markers();
        true
    }

    /// Scrolls to an in-page element (#fragment links).
    pub fn scroll_to_fragment(&mut self, fragment: &str) {
        if std::env::var_os("OAB_SEL_DIAG").is_some() {
            eprintln!("[fragdiag] called fragment={:?} cached_layout={}", fragment, self.cached_layout.is_some());
        }
        let target = if fragment.is_empty() {
            None
        } else {
            let mut next = 1;
            fragment_target_seq(&self.document.root, &mut next, fragment)
        };
        let Some(cached) = self.cached_layout.as_ref() else {
            return;
        };
        let target_y = target
            .and_then(|seq| {
                cached
                    .element_rects
                    .iter()
                    .find(|rect| rect.seq == seq)
                    .map(|rect| rect.rect.y)
            })
            .unwrap_or(0);
        let max_scroll = cached
            .document_height_px
            .saturating_sub(cached.viewport.height_px)
            .max(0);
        let scroll = if fragment.is_empty() {
            0
        } else {
            target_y.clamp(0, max_scroll)
        };
        if std::env::var_os("OAB_SEL_DIAG").is_some() {
            eprintln!("[fragdiag] fragment={:?} target_y={:?} scroll={} max={}", fragment, target_y, scroll, max_scroll);
        }
        if scroll != self.scroll_y_px {
            self.scroll_y_px = scroll;
            if let Some(js) = self.js.as_ref() {
                js.set_scroll(0.0, scroll as f64);
            }
            self.needs_redraw_after_hover = true;
        }
    }

    fn navigate_href(&mut self, href: &str) -> Result<(), String> {
        let href = href.trim();
        if href.is_empty() {
            return Ok(());
        }
        if let Some(fragment) = href.strip_prefix('#') {
            self.scroll_to_fragment(fragment);
            return Ok(());
        }

        let previous = self.location.clone();

        if href.starts_with("http://") || href.starts_with("https://") {
            let url = match Url::parse(href) {
                Ok(url) => url,
                Err(_) => {
                    if debug::enabled(debug::Target::Nav, debug::Level::Debug) {
                        let href = debug::shorten(href, 64);
                        debug::log(debug::Target::Nav, debug::Level::Debug, format_args!("href? {href}"));
                    }
                    return Ok(());
                }
            };
            self.begin_url_navigation(url)?;
            self.maybe_push_history(previous);
            return Ok(());
        }

        match (self.base.clone(), previous) {
            (Some(PageBase::Url(base)), previous) => {
                let Some(url) = base.resolve(href) else {
                    return Ok(());
                };
                self.begin_url_navigation(url)?;
                self.maybe_push_history(previous);
            }
            (Some(PageBase::FileDir(dir)), previous) => {
                let path = resolve_link_file_path(&dir, href);
                if let Err(_) = self.load_file(&path) {
                    return Ok(());
                }
                self.maybe_push_history(previous);
            }
            (None, _) => {}
        }

        Ok(())
    }

    fn begin_url_navigation(&mut self, url: Url) -> Result<(), String> {
        if debug::enabled(debug::Target::Nav, debug::Level::Info) {
            let url = debug::shorten(url.as_str(), 72);
            debug::log(debug::Target::Nav, debug::Level::Info, format_args!("nav url={url}"));
        }
        let loader = UrlLoader::new(url.clone())?;
        self.title = url.as_str().to_owned();
        self.base = Some(PageBase::Url(url.clone()));
        self.location = Some(PageLocation::Url(url.clone()));
        self.resources = Some(ResourceManager::from_url(url.clone()));
        self.document = crate::html::parse_document("<p>Loading...</p>");
        self.hover_chain.clear();
        self.last_pointer_px = None;
        self.transitions.borrow_mut().clear();
        self.styles = StyleComputer::empty();
        self.style_sources = Vec::new();
        self.styles_viewport = None;
        self.cached_layout = None;
        self.scroll_y_px = 0;
        self.url_loader = Some(loader);
        self.styles_dirty = false;
        self.last_stylesheet_change = None;
        // Stop pumping the previous page's JS while the new one loads; a new
        // page lifecycle starts in js_host::load_js_page once the HTML lands.
        self.js_page_started = None;
        Ok(())
    }

    fn load_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        let source = std::fs::read_to_string(path)
            .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
        if debug::enabled(debug::Target::Nav, debug::Level::Info) {
            let path_display = path.display().to_string();
            let path_display = debug::shorten(&path_display, 64);
            debug::log(
                debug::Target::Nav,
                debug::Level::Info,
                format_args!("nav file={path_display} bytes={}", source.len()),
            );
        }
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Browser")
            .to_owned();
        let base_dir = path
            .parent()
            .map(std::path::Path::to_owned)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let document = crate::html::parse_document(&source);
        let resource_base = ResourceBase::FileDir(base_dir.clone());
        let style_sources = collect_page_stylesheet_sources(&document, Some(&resource_base))?;

        self.title = title;
        self.document = document;
        self.hover_chain.clear();
        self.last_pointer_px = None;
        self.transitions.borrow_mut().clear();
        self.styles = StyleComputer::empty();
        self.style_sources = style_sources;
        self.styles_viewport = None;
        self.cached_layout = None;
        self.scroll_y_px = 0;
        self.url_loader = None;
        self.base = Some(PageBase::FileDir(base_dir));
        self.location = Some(PageLocation::File(path.to_owned()));
        self.resources = match &self.base {
            Some(PageBase::Url(url)) => Some(ResourceManager::from_url(url.clone())),
            Some(PageBase::FileDir(dir)) => Some(ResourceManager::from_file_dir(dir.clone())),
            None => None,
        };
        self.styles_dirty = false;
        self.last_stylesheet_change = None;
        {
            // Network stage 1: pass the page base so fetch/XHR/Worker
            // resolve relative paths on EVERY load path (the constructor
            // path already does via load_js_page_with_base).
            let rb = match &self.base {
                Some(PageBase::FileDir(dir)) => {
                    Some(ResourceBase::FileDir(dir.clone()))
                }
                _ => None,
            };
            js_host::load_js_page_with_base(self, rb.as_ref());
        }
        Ok(())
    }

    /// Test/diagnostic access to the live bridge (the same instance the pump
    /// drives): input events must go to the page's bridge, not a fresh attach.
    pub fn js_bridge(&self) -> Option<&crate::jsbridge::JsBridge> {
        self.js.as_ref()
    }

    fn ensure_styles_for_viewport(&mut self, viewport: Viewport) -> Result<(), String> {
        if self.styles_viewport == Some(viewport) {
            return Ok(());
        }

        let mut stylesheets = Vec::new();
        for source in &self.style_sources {
            if let Some(media) = source.media.as_deref() {
                if !crate::css_media::media_query_matches(media, viewport) {
                    continue;
                }
            }
            stylesheets.push(source.stylesheet.clone());
        }

        self.styles = StyleComputer::from_stylesheets(stylesheets);
        self.styles_viewport = Some(viewport);
        self.cached_layout = None;
        // Expand ::before/::after content into synthetic child elements so the
        // normal style/layout pipeline renders them. Idempotent per document.
        self.styles.expand_pseudo_elements(&mut self.document);
        if debug::enabled(debug::Target::Css, debug::Level::Debug) {
            debug::log(
                debug::Target::Css,
                debug::Level::Debug,
                format_args!(
                    "styles+ vw={} vh={} sheets={}",
                    viewport.width_px,
                    viewport.height_px,
                    self.style_sources.len()
                ),
            );
        }
        Ok(())
    }
}

enum ResourceBase {
    FileDir(std::path::PathBuf),
}

impl BrowserApp {
    fn from_html_with_base(
        title: &str,
        html_source: &str,
        base: Option<ResourceBase>,
    ) -> Result<Self, String> {
        let document = crate::html::parse_document(html_source);
        Self::from_document_with_base(title, document, base, None)
    }

    /// The constructor path with the viewport already known: the CLI parses
    /// --width/--height before the app exists, and page scripts read
    /// window.innerWidth/innerHeight while the document loads, so the size
    /// must be in place before `load_js_page` runs the scripts.
    pub fn from_html_with_viewport(
        title: &str,
        html_source: &str,
        viewport: Viewport,
    ) -> Result<Self, String> {
        let document = crate::html::parse_document(html_source);
        Self::from_document_with_base(title, document, None, Some(viewport))
    }

    fn from_document_with_base(
        title: &str,
        document: Document,
        base: Option<ResourceBase>,
        viewport: Option<Viewport>,
    ) -> Result<Self, String> {
        let style_sources = collect_page_stylesheet_sources(&document, base.as_ref())?;
        let styles = StyleComputer::empty();
        let mut app = Self {
            title: title.to_owned(),
            document,
            styles,
            style_sources,
            styles_viewport: None,
            cached_layout: None,
            scroll_y_px: 0,
            pending_fragment: None,
            tile_composite_cache: std::collections::HashMap::new(),
            url_loader: None,
            base: None,
            location: None,
            history: Vec::new(),
            resources: None,
            styles_dirty: false,
            last_stylesheet_change: None,
            js: None,
            opacity_transitions: HashMap::new(),
            bg_color_fades: HashMap::new(),
            animation_clocks: HashMap::new(),
            slider_overrides: HashMap::new(),
            slider_drag: None,
            slider_hover: None,
            needs_redraw_after_hover: false,
            last_pointer_px: None,
            hover_chain: Vec::new(),
            transitions: std::cell::RefCell::new(crate::layout::TransitionState::new()),
            canvas_frames: Vec::new(),
            js_page_started: None,
            last_canvas_probe: None,
            canvas_frames_dirty: false,
            canvas_readback_pool: Vec::new(),
            last_dom_json: None,
            js_stable: true,
            js_scripts_pending: false,
            style_cache: crate::layout::StyleCache::new(),
            wait_ms: 0,
            last_viewport: viewport.unwrap_or(Viewport { width_px: 1024, height_px: 768 }),
            paint_start: std::time::Instant::now(),
        };
        if let Some(vp) = viewport {
            app.set_viewport(vp);
        }
        js_host::load_js_page_with_base(&mut app, base.as_ref());
        Ok(app)
    }
}

#[derive(Clone, Debug)]
struct StylesheetSource {
    stylesheet: Arc<Stylesheet>,
    media: Option<String>,
}

fn collect_page_stylesheet_sources(
    document: &Document,
    base: Option<&ResourceBase>,
) -> Result<Vec<StylesheetSource>, String> {
    let mut out = Vec::new();
    collect_page_stylesheet_sources_from_element(&document.root, base, &mut out)?;
    Ok(out)
}

fn collect_page_stylesheet_sources_from_element(
    element: &crate::dom::Element,
    base: Option<&ResourceBase>,
    out: &mut Vec<StylesheetSource>,
) -> Result<(), String> {
    if element.name == "style" {
        let mut css = String::new();
        for child in &element.children {
            if let crate::dom::Node::Text(text) = child {
                css.push_str(text);
                css.push('\n');
            }
        }
        out.push(StylesheetSource {
            stylesheet: Arc::new(Stylesheet::parse(&css)),
            media: element.attributes.get("media").map(str::to_owned),
        });
    }

    if is_stylesheet_link(element) {
        if let Some(href) = element.attributes.get("href") {
            if let Some(css) = load_stylesheet_text(href, base)? {
                out.push(StylesheetSource {
                    stylesheet: Arc::new(Stylesheet::parse(&css)),
                    media: element.attributes.get("media").map(str::to_owned),
                });
            }
        }
    }

    for child in &element.children {
        if let crate::dom::Node::Element(el) = child {
            collect_page_stylesheet_sources_from_element(el, base, out)?;
        }
    }

    Ok(())
}

fn is_stylesheet_link(element: &crate::dom::Element) -> bool {
    if element.name != "link" {
        return false;
    }
    let Some(rel) = element.attributes.get("rel") else {
        return false;
    };
    rel.split_whitespace()
        .any(|token| token.eq_ignore_ascii_case("stylesheet"))
}

fn load_stylesheet_text(href: &str, base: Option<&ResourceBase>) -> Result<Option<String>, String> {
    let href = href.trim();
    if href.is_empty() {
        return Ok(None);
    }

    if href.starts_with("http://") || href.starts_with("https://") {
        return Ok(Some(crate::net::fetch_url_text(href)?));
    }

    // RFC 2397 data: URLs carry the CSS inline — acid2's preferred
    // stylesheet (.picture background:none) rides one.
    if let Some(payload) = href.strip_prefix("data:text/css,") {
        let bytes = payload.as_bytes();
        let mut decoded = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() + 1 {
                if let Ok(byte) = u8::from_str_radix(&payload[i + 1..i + 3].trim(), 16) {
                    decoded.push(byte as char);
                    i += 3;
                    continue;
                }
            }
            decoded.push(bytes[i] as char);
            i += 1;
        }
        return Ok(Some(decoded));
    }

    let Some(base) = base else {
        return Ok(None);
    };

    match base {
        ResourceBase::FileDir(dir) => {
            let path = resolve_stylesheet_file_path(dir, href);
            match std::fs::read_to_string(&path) {
                Ok(css) => Ok(Some(css)),
                Err(_) => Ok(None),
            }
        }
    }
}

fn resolve_stylesheet_file_path(base_dir: &std::path::Path, href: &str) -> std::path::PathBuf {
    let href = href
        .split('#')
        .next()
        .unwrap_or(href)
        .split('?')
        .next()
        .unwrap_or(href);

    if href.starts_with('/') {
        return std::path::PathBuf::from(href);
    }
    base_dir.join(href)
}

fn resolve_link_file_path(base_dir: &std::path::Path, href: &str) -> std::path::PathBuf {
    resolve_stylesheet_file_path(base_dir, href)
}


/// Applies a host-driven range-input value to the element with the given
/// fade key. The JS snapshot replaces the document every frame, so the
/// override must be re-applied to each fresh tree.
pub(crate) fn set_input_value_by_key(document: &mut Document, key: &str, value: f32) {
    fn walk(el: &mut crate::dom::Element, key: &str, attr: &str) -> bool {
        if crate::browser::element_fade_key_pub(el) == key {
            el.attributes.set("value", attr.to_string());
            return true;
        }
        for child in &mut el.children {
            if let crate::dom::Node::Element(child) = child {
                if walk(child, key, attr) {
                    return true;
                }
            }
        }
        false
    }
    let attr = format!("{value}");
    if let Some(root) = document.render_root_mut() {
        walk(root, key, &attr);
    }
}

/// Mirrors the pointer's range-input hover as a data attribute the paint
/// reads (the thumb enlarges); empty clears it.
pub(crate) fn set_input_hover_by_key(document: &mut Document, key: &str, hovered: bool) {
    fn walk(el: &mut crate::dom::Element, key: &str, attr: &str) -> bool {
        if crate::browser::element_fade_key_pub(el) == key {
            el.attributes.set("data-slider-hover", attr.to_string());
            return true;
        }
        for child in &mut el.children {
            if let crate::dom::Node::Element(child) = child {
                if walk(child, key, attr) {
                    return true;
                }
            }
        }
        false
    }
    let attr = if hovered { "1" } else { "" };
    if let Some(root) = document.render_root_mut() {
        walk(root, key, attr);
    }
}

impl BrowserApp {
    /// The painted range input under the pointer, if any. The pointer is in
    /// viewport CSS px; the rects are page-space, so the scroll applies.
    fn range_input_at(
        &self,
        x_px: i32,
        y_px: i32,
        viewport: Viewport,
    ) -> Option<&crate::layout::RangeInputHit> {
        let cached = self
            .cached_layout
            .as_ref()
            .filter(|cached| cached.viewport == viewport)?;
        let page_y = y_px.saturating_add(self.scroll_y_px);
        let x = x_px as f32;
        let y = page_y as f32;
        cached.range_inputs.iter().find(|hit| {
            x >= hit.rect.x as f32
                && x <= (hit.rect.x + hit.rect.width) as f32
                && y >= (hit.rect.y as f32 - 8.0)
                && y <= (hit.rect.y as f32 + hit.rect.height as f32 + 8.0)
        })
    }

    /// Tracks the pointer over a painted range input and mirrors it as a
    /// `data-slider-hover` attribute (the thumb enlarges). The JS snapshot
    /// wipes engine-side attributes every frame, so the pump re-applies.
    fn update_slider_hover(&mut self, x_px: i32, y_px: i32, viewport: Viewport) {
        let key = self
            .range_input_at(x_px, y_px, viewport)
            .map(|hit| hit.key.clone());
        if key == self.slider_hover {
            return;
        }
        if let Some(old_key) = &self.slider_hover {
            crate::browser::set_input_hover_by_key(&mut self.document, old_key, false);
        }
        if let Some(new_key) = &key {
            crate::browser::set_input_hover_by_key(&mut self.document, new_key, true);
        }
        self.slider_hover = key;
        self.cached_layout = None;
        self.needs_redraw_after_hover = true;
    }

    /// Drag (or click) the range input: value from the pointer's x within the
    /// track, honouring `step`, persisted as an override and applied to the
    /// document so the next layout moves the thumb.
    fn range_input_drag_to(
        &mut self,
        x_px: i32,
        _y_px: i32,
        viewport: Viewport,
    ) -> Result<TickResult, String> {
        let Some(hit) = self.range_input_at(x_px, _y_px, viewport) else {
            return Ok(TickResult {
                needs_redraw: false,
                ready_for_screenshot: false,
                pending_resources: 0,
                pointer_locked: false,
            });
        };
        let key = hit.key.clone();
        let rect = hit.rect;
        let min = hit.min;
        let max = hit.max;
        let thumb_d = 13.0f32;
        let travel = (rect.width as f32 - thumb_d).max(1.0);
        let frac = (((x_px as f32 - rect.x as f32) - thumb_d / 2.0) / travel).clamp(0.0, 1.0);
        let mut value = min + (max - min) * frac;
        if let Some(app) = self
            .document
            .find_first_element_by_name("input")
            .and_then(|el| el.attributes.get("step").and_then(|s| s.trim().parse::<f32>().ok()))
            .filter(|step| *step > 0.0)
        {
            let steps = ((value - min) / app).round();
            value = min + steps * app;
        }
        let value = value.clamp(min, max);
        self.slider_overrides.insert(key.clone(), value);
        // The bridge channel first: js_core's value updates and the page's
        // input listeners fire (speed labels). The attribute write stays as
        // the no-bridge fallback and matches whatever the snapshot returns.
        if let Some(id) = key.split('#').nth(1) {
            if !id.is_empty() {
                js_host::set_input_value(self, id, value);
            }
        }
        crate::browser::set_input_value_by_key(&mut self.document, &key, value);
        self.cached_layout = None;
        Ok(TickResult {
            needs_redraw: true,
            ready_for_screenshot: false,
            pending_resources: 0,
            pointer_locked: false,
        })
    }
}

impl crate::app::App for BrowserApp {
    fn tick(&mut self) -> Result<TickResult, String> {
        BrowserApp::tick(self)
    }

    fn render(&mut self, painter: &mut dyn Painter, viewport: Viewport) -> Result<(), String> {
        BrowserApp::render(self, painter, viewport)
    }

    fn set_viewport(&mut self, viewport: Viewport) {
        BrowserApp::set_viewport(self, viewport)
    }

    fn navigate_back(&mut self) -> Result<TickResult, String> {
        BrowserApp::go_back(self)
    }

    fn mouse_down(&mut self, x_px: i32, y_px: i32, viewport: Viewport) -> Result<TickResult, String> {
        BrowserApp::mouse_down(self, x_px, y_px, viewport)
    }

    fn mouse_up(&mut self, x_px: i32, y_px: i32, _viewport: Viewport) -> Result<TickResult, String> {
        if self.slider_drag.take().is_some() {
            return Ok(TickResult {
                needs_redraw: true,
                ready_for_screenshot: false,
                pending_resources: 0,
                pointer_locked: false,
            });
        }
        js_host::forward_mouse(self, "mouseup", x_px, y_px);
        Ok(TickResult::default())
    }

    fn mouse_move(&mut self, x_px: i32, y_px: i32, viewport: Viewport) -> Result<TickResult, String> {
        if self.slider_drag.is_some() {
            return BrowserApp::range_input_drag_to(self, x_px, y_px, viewport);
        }
        self.last_pointer_px = Some((x_px, y_px));
        let cached_rects = self
            .cached_layout
            .as_ref()
            .filter(|cached| cached.viewport == viewport)
            .map(|cached| cached.element_rects.clone());
        let hover_changed = cached_rects
            .map(|rects| self.refresh_hover_chain_from_rects(&rects))
            .unwrap_or(false);
        BrowserApp::update_slider_hover(self, x_px, y_px, viewport);
        if hover_changed {
            // The :hover-dependent pseudo rules (.nose div:hover :before)
            // match/unmatch with the chain: re-expand so the synthetic
            // pseudo elements' style attributes carry the hover rules.
            self.styles.expand_pseudo_elements(&mut self.document);
            // Let the page's getComputedStyle observer see the hover state too
            // (the layout paint already uses the hover computed style).
            self.sync_computed_styles();
            self.cached_layout = None;
            self.needs_redraw_after_hover = true;
        }
        js_host::forward_mouse(self, "mousemove", x_px, y_px);
        if hover_changed {
            return Ok(TickResult {
                needs_redraw: true,
                ..TickResult::default()
            });
        }
        Ok(TickResult::default())
    }

    fn key_down(&mut self, key: &str, code: &str) -> Result<TickResult, String> {
        js_host::forward_key(self, true, key, code);
        Ok(TickResult::default())
    }

    fn key_up(&mut self, key: &str, code: &str) -> Result<TickResult, String> {
        js_host::forward_key(self, false, key, code);
        Ok(TickResult::default())
    }

    fn mouse_wheel(&mut self, delta_y_px: i32, viewport: Viewport) -> Result<TickResult, String> {
        BrowserApp::mouse_wheel(self, delta_y_px, viewport)
    }
}

#[cfg(test)]
mod slider_host_tests {
    use super::*;
    use crate::geom::Color;
    use crate::image::Argb32Image;
    use crate::render::{FontMetricsPx, Painter, TextMeasurer, TextStyle};

    struct NoopPainter;

    impl TextMeasurer for NoopPainter {
        fn font_metrics_px(&self, _style: TextStyle) -> FontMetricsPx {
            FontMetricsPx { ascent_px: 8, descent_px: 2 }
        }

        fn text_width_px(&self, text: &str, _style: TextStyle) -> Result<i32, String> {
            Ok(text.len() as i32)
        }
    }

    impl Painter for NoopPainter {
        fn clear(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn push_opacity(&mut self, _opacity: u8) -> Result<(), String> {
            Ok(())
        }
        fn pop_opacity(&mut self, _opacity: u8) -> Result<(), String> {
            Ok(())
        }
        fn push_transform(&mut self, _matrix: &[f32; 6]) -> Result<(), String> {
            Ok(())
        }
        fn pop_transform(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn fill_rect(
            &mut self,
            _x_px: i32,
            _y_px: i32,
            _width_px: i32,
            _height_px: i32,
            _color: Color,
        ) -> Result<(), String> {
            Ok(())
        }
        fn fill_rounded_rect(
            &mut self,
            _x_px: i32,
            _y_px: i32,
            _width_px: i32,
            _height_px: i32,
            _radius_px: i32,
            _color: Color,
        ) -> Result<(), String> {
            Ok(())
        }
        fn stroke_rounded_rect(
            &mut self,
            _x_px: i32,
            _y_px: i32,
            _width_px: i32,
            _height_px: i32,
            _radius_px: i32,
            _border_width_px: i32,
            _color: Color,
        ) -> Result<(), String> {
            Ok(())
        }
        fn draw_text(
            &mut self,
            _x_px: i32,
            _y_px: i32,
            _text: &str,
            _style: TextStyle,
        ) -> Result<(), String> {
            Ok(())
        }
        fn draw_image(
            &mut self,
            _x_px: i32,
            _y_px: i32,
            _width_px: i32,
            _height_px: i32,
            _image: &Argb32Image,
            _opacity: u8,
        ) -> Result<(), String> {
            Ok(())
        }
        fn draw_svg(
            &mut self,
            _x_px: i32,
            _y_px: i32,
            _width_px: i32,
            _height_px: i32,
            _svg_xml: &str,
            _opacity: u8,
        ) -> Result<(), String> {
            Ok(())
        }
        fn flush(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    const SLIDER_VIEWPORT: Viewport = Viewport { width_px: 800, height_px: 300 };

    fn app_with_slider() -> BrowserApp {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/cases/slider-host.html");
        let mut app = BrowserApp::from_file_with_viewport(&path, Some(SLIDER_VIEWPORT))
            .expect("page loads");
        let mut painter = NoopPainter;
        app.render(&mut painter, SLIDER_VIEWPORT).expect("first render");
        app
    }

    fn input_value_attr(app: &BrowserApp) -> f32 {
        fn walk(el: &crate::dom::Element) -> Option<f32> {
            if el.name == "input" {
                return el
                    .attributes
                    .get("value")
                    .and_then(|v| v.trim().parse::<f32>().ok());
            }
            for child in &el.children {
                if let crate::dom::Node::Element(child) = child {
                    if let Some(found) = walk(child) {
                        return Some(found);
                    }
                }
            }
            None
        }
        walk(&app.document.root).expect("the input's value attribute")
    }

    #[test]
    fn layout_registers_range_input() {
        let app = app_with_slider();
        let cached = app.cached_layout.as_ref().expect("layout cached");
        assert_eq!(cached.range_inputs.len(), 1, "one painted range input");
        let hit = &cached.range_inputs[0];
        assert_eq!(hit.key, "input#speed");
        assert_eq!(hit.min, 0.0);
        assert_eq!(hit.max, 100.0);
        assert!((hit.value - 20.0).abs() < 0.01, "initial value 20");
        assert!(hit.rect.width > 100, "the CSS width applies");
    }

    #[test]
    fn drag_updates_value_attribute_and_override() {
        let mut app = app_with_slider();
        let (rect_x, rect_w) = {
            let cached = app.cached_layout.as_ref().expect("layout cached");
            let hit = &cached.range_inputs[0];
            (hit.rect.x, hit.rect.width)
        };
        let x = rect_x + (rect_w as f32 * 0.8) as i32;
        let tick = app.range_input_drag_to(x, 60, SLIDER_VIEWPORT).expect("drag");
        assert!(tick.needs_redraw, "the thumb moves: relayout");

        let override_value = *app
            .slider_overrides
            .get("input#speed")
            .expect("override stored");
        // The pointer at 80% of the track maps through the thumb inset
        // (travel = width - thumb_d): frac = (240 - 6.5) / 287 = 0.814.
        let expected_frac = (rect_w as f32 * 0.8 - 6.5) / (rect_w as f32 - 13.0);
        let expected = 0.0 + (100.0 - 0.0) * expected_frac;
        assert!(
            (override_value - expected).abs() < 0.5,
            "value {override_value} vs expected {expected}"
        );
        assert_eq!(
            input_value_attr(&app),
            override_value,
            "the attribute matches the override"
        );
    }

    #[test]
    fn drag_fires_input_event_through_bridge() {
        // Only meaningful with jsbridge.dll present (the host's set-value
        // channel lives there); skipped silently otherwise.
        let mut app = app_with_slider();
        if app.js.is_none() {
            return;
        }
        let (rect_x, rect_w) = {
            let cached = app.cached_layout.as_ref().expect("layout cached");
            let hit = &cached.range_inputs[0];
            (hit.rect.x, hit.rect.width)
        };
        let x = rect_x + (rect_w as f32 * 0.5) as i32;
        app.range_input_drag_to(x, 60, SLIDER_VIEWPORT).expect("drag");
        // Pump: the bridge's snapshot carries the page's reaction (the label
        // text the input listener wrote).
        for _ in 0..4 {
            let mut painter = NoopPainter;
            app.render(&mut painter, SLIDER_VIEWPORT).expect("render");
            std::thread::sleep(std::time::Duration::from_millis(30));
            let _ = BrowserApp::tick(&mut app);
        }
        let label = label_text(&app).unwrap_or_default();
        assert_eq!(
            label, "50.0\u{d7}",
            "the page's input listener must have fired with the dragged value"
        );
    }

    fn label_text(app: &BrowserApp) -> Option<String> {
        fn walk(el: &crate::dom::Element) -> Option<String> {
            if el.attributes.get("id") == Some("speedLabel") {
                let text: String = el
                    .children
                    .iter()
                    .filter_map(|c| match c {
                        crate::dom::Node::Text(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                return Some(text);
            }
            for child in &el.children {
                if let crate::dom::Node::Element(child) = child {
                    if let Some(found) = walk(child) {
                        return Some(found);
                    }
                }
            }
            None
        }
        walk(&app.document.root)
    }

    #[test]
    fn mouse_down_engages_drag_so_mouseup_is_suppressed() {
        // Regression: the drag key was re-queried AFTER the drag invalidated
        // the cached layout, so slider_drag stayed None and the mouseup was
        // forwarded -- the bridge synthesised a click that js_core's hit test
        // resolved to the pause button (the slider gesture paused the page).
        let mut app = app_with_slider();
        let (rect_x, rect_w, rect_y) = {
            let cached = app.cached_layout.as_ref().expect("layout cached");
            let hit = &cached.range_inputs[0];
            (hit.rect.x, hit.rect.width, hit.rect.y)
        };
        let x = rect_x + rect_w / 2;
        let y = rect_y + 4;
        BrowserApp::mouse_down(&mut app, x, y, SLIDER_VIEWPORT).expect("down");
        assert!(
            app.slider_drag.is_some(),
            "the down on a range input must engage the host drag"
        );
        let viewport = SLIDER_VIEWPORT;
        let up = <BrowserApp as crate::app::App>::mouse_up(
            &mut app,
            x,
            y,
            viewport,
        )
        .expect("up");
        assert!(app.slider_drag.is_none(), "the up ends the drag");
        assert!(up.needs_redraw, "the up repaints the settled thumb");
    }

    #[test]
    fn override_survives_document_replacement() {
        let mut app = app_with_slider();
        let (rect_x, rect_w) = {
            let cached = app.cached_layout.as_ref().expect("layout cached");
            let hit = &cached.range_inputs[0];
            (hit.rect.x, hit.rect.width)
        };
        let x = rect_x + (rect_w as f32 * 0.5) as i32;
        app.range_input_drag_to(x, 60, SLIDER_VIEWPORT).expect("drag");
        let expected = *app.slider_overrides.get("input#speed").expect("override");

        // A fresh parse stands in for a js snapshot: the value attribute is
        // gone, the re-application restores it.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/cases/slider-host.html");
        let mut fresh = BrowserApp::from_file_with_viewport(&path, Some(SLIDER_VIEWPORT))
            .expect("fresh parse");
        set_input_value_by_key(&mut fresh.document, "input#speed", expected);
        assert_eq!(input_value_attr(&fresh), expected, "re-applied");
    }
}
