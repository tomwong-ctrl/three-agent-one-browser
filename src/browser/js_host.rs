// js_host.rs — glue between BrowserApp and the JS engine bridge DLL.
//
// Everything here degrades to the pre-bridge behavior when the DLL is
// missing: `load_js_page` returns without touching app state and `pump`
// reports a stable page with no redraw.

use super::BrowserApp;
use crate::debug;
use crate::dom::Document;
use crate::geom::Rect;
use crate::image::Argb32Image;
use crate::resources::ResourceLoader;
use std::sync::Arc;
use std::time::Instant;

/// Resource view over the base loader plus the latest canvas frames, so the
/// layout engine can paint `<canvas>` like any other replaced element.
pub(super) struct CanvasResourceLoader<'a> {
    pub(super) inner: &'a dyn ResourceLoader,
    pub(super) canvas_frames: &'a [Option<Arc<Argb32Image>>],
}

impl ResourceLoader for CanvasResourceLoader<'_> {
    fn load_bytes(&self, reference: &str) -> Result<Option<Arc<Vec<u8>>>, String> {
        self.inner.load_bytes(reference)
    }

    fn load_canvas(&self, index: usize) -> Option<Arc<Argb32Image>> {
        self.canvas_frames.get(index)?.clone()
    }
}

/// Result of one JS pump round for the tick loop.
pub(super) struct JsPump {
    pub(super) needs_redraw: bool,
    pub(super) page_stable: bool,
    pub(super) pointer_locked: bool,
}

/// Inlines local `<script src>` files into their elements' text. The bridge
/// collects scripts from the DOM snapshot it is handed and evaluates each
/// script's text content — an external script without inlined text is an
/// empty program (the iceman-games pages load three.js this way). Remote
/// (http) script sources need the async loader and are deferred.
fn inline_local_script_sources(
    app: &mut BrowserApp,
    resource_base: Option<&super::ResourceBase>,
) {
    let base_dir = match (&app.base, resource_base) {
        (Some(super::PageBase::FileDir(dir)), _) => dir.clone(),
        (None, Some(super::ResourceBase::FileDir(dir))) => dir.clone(),
        _ => return,
    };
    inline_scripts_in(&mut app.document.root, &base_dir);
}

fn inline_scripts_in(element: &mut crate::dom::Element, base_dir: &std::path::Path) {
    if element.name == "script" {
        let has_code = element.children.iter().any(|child| {
            matches!(child, crate::dom::Node::Text(text) if !text.trim().is_empty())
        });
        let src = element.attributes.get("src").map(|v| v.to_string());
        if let (false, Some(src)) = (has_code, src) {
            if let Some(code) = read_local_text(base_dir, &src) {
                element.children.push(crate::dom::Node::Text(code));
            }
        }
        return; // scripts have no element children worth walking
    }
    for child in &mut element.children {
        if let crate::dom::Node::Element(child) = child {
            inline_scripts_in(child, base_dir);
        }
    }
}

/// Resolves `src` against the page's directory and reads it as text.
/// Non-file references (http URLs, data:) return None — the async resource
/// loader owns those, and script fetching through it is deferred.
fn read_local_text(base_dir: &std::path::Path, src: &str) -> Option<String> {
    let src = src.split('#').next()?.split('?').next()?.trim();
    if src.is_empty() {
        return None;
    }
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return None;
    }
    let path = if src.starts_with('/') {
        std::path::PathBuf::from(src)
    } else {
        base_dir.join(src)
    };
    std::fs::read_to_string(&path).ok()
}

/// Feeds the current document to the JS bridge, attaching the DLL on first
/// use, and starts a fresh JS page lifecycle. Without the DLL this is a
/// no-op and everything keeps the pre-bridge behavior.
/// Constructor path: the page base lives in ResourceBase until the first
/// navigation commits it to app.base.
pub(super) fn load_js_page_with_base(
    app: &mut BrowserApp,
    resource_base: Option<&super::ResourceBase>,
) {
    eprintln!("[net-host] load_js_page_with_base entered");
    inline_local_script_sources(app, resource_base);
    // The dynamic <script src> reads resolve against the page base dir.
    {
        let base_dir = match (&app.base, resource_base) {
            (Some(super::PageBase::FileDir(dir)), _) => Some(dir.clone()),
            (None, Some(super::ResourceBase::FileDir(dir))) => Some(dir.clone()),
            _ => None,
        };
        crate::jsbridge::set_local_page_base(base_dir);
    }
    app.js_scripts_pending = false;
    // The page lifecycle starts when the document loads, bridge or not: the
    // screenshot-ready gate measures the --wait-ms animation deadline from
    // this timestamp, and a page with @keyframes but no DLL must still reach
    // the deadline instead of waiting forever.
    let started_at = Some(Instant::now());

    if app.js.is_none() {
        match crate::jsbridge::JsBridge::attach() {
            Some(js) => app.js = Some(js),
            None => {
                app.js_page_started = started_at;
                app.js_stable = false;
                return;
}
}
}

    // cssom-view-1 section 4: push the loaded page URL so location.href
    // and document.URL reflect the actual document — BEFORE any script
    // evaluation (the error stacks and navigation need the real URL).
    if let Some(js) = app.js.as_ref() {
        let url = match &app.location {
            Some(super::PageLocation::Url(u)) => u.as_str().to_owned(),
            Some(super::PageLocation::File(p)) => {
                let mut s = String::from("file:///");
                if let Some(ps) = p.to_str() {
                    s.push_str(&ps.replace('\\', "/"));
                }
                s
            }
            _ => String::new(),
        };
        if !url.is_empty() {
        eprintln!("[net-host] set_document_url={:?}", url);
            js.set_document_url(&url);
        }
    }


    // The bridge executes a <script>'s TEXT content; an external
    // `<script src>` arrives with empty text, so local script files must be
    // read and inlined before the snapshot reaches the bridge.
    inline_local_script_sources(app, None);

    let set_ok = match app.js.as_ref() {
        Some(js) => js.set_document(&app.document),
        None => false,
    };
    if !set_ok {
        if debug::enabled(debug::Target::Js, debug::Level::Warn) {
            debug::log(
                debug::Target::Js,
                debug::Level::Warn,
                format_args!("jsbridge: SetDocument rejected; page stays static"),
            );
        }
        app.js_page_started = started_at;
        app.js_stable = false;
        return;
    }

    // Network/cssom: the author stylesheet rules must be loaded into the
    // StyleComputer BEFORE the pre-script sync (the sync computes from
    // the rules; without this the sync stores the UA-only values and the
    // page scripts read zeros). Must precede the js borrow (the ensure
    // needs &mut self).
    {
        let vp = app.last_viewport;
        let _ = app.ensure_styles_for_viewport(vp);
    }
    let mut scripts_pending = false;
    if let Some(js) = app.js.as_ref() {
        // Page scripts read window.innerWidth/innerHeight while they run
        // (canvas pages size themselves from it), and the first layout has
        // not happened yet — seed the bridge with the host's viewport.
        js.set_viewport(
            app.last_viewport.width_px.max(0) as f64,
            app.last_viewport.height_px.max(0) as f64,
        );
        // cssom-view-1: the page scripts read window.scrollX/Y.
        js.set_scroll(0.0, app.scroll_y_px as f64);
        // Network stage 1: fetch/XHR resolve relative paths against the page
        // base — the ResourceBase parameter carries the document's directory
        // (app.base is not committed yet at this point).
        if let Some(super::ResourceBase::FileDir(dir)) = resource_base {
            if let Some(s) = dir.to_str() {
                eprintln!("[net-host] set_base_path={}", s);
                js.set_base_path(s);
            }
        }
}
        if let Some(js) = app.js.as_ref() {
            // Network/cssom: the computed styles must be in the bridge
            // BEFORE the page scripts run (a script's getComputedStyle
            // reads them at execution time, before the first layout).
            app.sync_computed_styles_with(js);
        }
        // Page scripts read getBoundingClientRect/screen coordinates while
        // they run at parse time. The bridge can only know coordinates the
        // host has laid out, and construction has no painter (no real text
        // measurer), so defer the scripts to the first render: it lays the
        // document out and pushes the rects before running them. A document
        // without scripts has nothing to defer: marking it pending would pin
        // the page-stable gate false until a render that the ready gate
        // itself waits on (a caller ticking without rendering deadlocked).
        scripts_pending = crate::jsbridge::count_script_elements(&app.document) > 0;
    app.js_scripts_pending = scripts_pending;

    let canvas_count = crate::jsbridge::count_canvas_elements(&app.document);
    app.canvas_frames = vec![None; canvas_count];
    app.cached_layout = None;
    app.js_page_started = started_at;
    app.js_stable = false;
}

/// Runs one non-blocking pump round and applies the reported changes:
/// DOM snapshot updates, canvas frame refresh, redraw and stability flags.
pub(super) fn pump(app: &mut BrowserApp) -> JsPump {
    if app.js.is_none() || app.js_page_started.is_none() {
        return JsPump {
            needs_redraw: false,
            page_stable: true,
            pointer_locked: false,
        };
    }

    let flags = match app.js.as_ref() {
        Some(js) => {
            let t0 = std::time::Instant::now();
            let f = js.pump(0);
            if std::env::var("OAB_TRACE").is_ok() {
                eprintln!("TRACE pump {}ms", t0.elapsed().as_millis());
            }
            f
        }
        None => None,
    };
    let Some(flags) = flags else {
        return JsPump {
            needs_redraw: false,
            page_stable: app.js_stable,
            pointer_locked: false,
        };
    };

    if app.js_scripts_pending {
        // The page scripts have not run yet (they start in the first render,
        // after layout): never report the page stable before they execute.
        return JsPump {
            needs_redraw: true,
            page_stable: false,
            pointer_locked: false,
        };
    }

    // cssom-view-1: apply pending scrollTo/scrollBy state. Instant targets are
    // applied in one step; smooth targets approach by 32px per host tick.
    let scroll_redraw = if let Some(js) = app.js.as_ref() {
        if let Some((target, behavior)) = js.get_scroll_state() {
            let current = app.scroll_y_px;
            let next = if behavior == 2 {
                current + ((target as i32) - current).clamp(-32, 32)
            } else {
                target as i32
            };
            if next != current {
                app.scroll_y_px = next;
                js.set_scroll(0.0, next as f64);
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };
    let mut needs_redraw = scroll_redraw;

    // Crash bisect: with OAB_NO_DOMSNAP the DOM snapshot chain is
    // skipped entirely (the layout keeps the last tree) — isolates the
    // heap corruption to the JS/engine side vs the snapshot churn.
    if flags.dom_changed && std::env::var_os("OAB_NO_DOMSNAP").is_none() {
        let dom_t0 = std::time::Instant::now();
        let snapshot = app.js.as_ref().and_then(|js| js.take_document_json());
        let json_ms = dom_t0.elapsed().as_millis();
        // Identical-snapshot gate: game HUDs rewrite the same textContent and
        // inline-style values every tick, which folds into a byte-identical
        // snapshot. Parsing + replacing the tree + invalidating the layout
        // cache for nothing measured ~25 ms of every frame; skip the whole
        // chain and let the paint replay the cached display list.
        let snapshot = snapshot.filter(|json| app.last_dom_json.as_deref() != Some(json.as_str()));
        let parsed = snapshot.map(|json| (crate::jsbridge::document_from_json(&json), json));
        match parsed {
            Some((Some(document), json)) => {
                app.last_dom_json = Some(json);
                // transition: opacity — detect per-element opacity changes
                // between the previous and the new tree (order-indexed) and
                // record a fade so the paint interpolates instead of jumping.
                crate::browser::detect_opacity_transitions(
                    &app.document,
                    &document,
                    &mut app.opacity_transitions,
                );
                // css-transitions-1: background-color changes start color
                // fades the same way.
                crate::browser::detect_bg_color_transitions(
                    &app.document,
                    &document,
                    &mut app.bg_color_fades,
                );
                app.document = document;
                // The bridge snapshot has no host-side :hover marker: restore
                // the chain onto the fresh tree before the next layout.
                app.apply_hover_markers();
                // The style cache is keyed by (bridge seq, attribute-content
                // hash), so it survives the snapshot replacement: unchanged
                // elements keep their computed cascade across frames, and a
                // node whose class/style writes changed re-hashes to a new
                // key. Clearing here used to force the full cascade every
                // frame (~20 ms on animated pages). Stylesheet changes still
                // clear it (browser.rs).
                app.cached_layout = None;
                // The fresh tree carries no ::before/::after synthetic nodes
                // (the bridge's JSON snapshot has none), so they must be
                // expanded again — otherwise every pseudo element (rotating
                // wheels, decorative dots) disappears after the first JS DOM
                // update. expand_pseudo_elements is idempotent per tree.
                app.styles.expand_pseudo_elements(&mut app.document);
                // Re-apply the host-driven slider values: the fresh tree came
                // from js_core without them (the host owns range gestures).
                if !app.slider_overrides.is_empty() {
                    let overrides = app.slider_overrides.clone();
                    for (key, value) in overrides {
                        crate::browser::set_input_value_by_key(
                            &mut app.document,
                            &key,
                            value,
                        );
                    }
                }
                if let Some(hover_key) = app.slider_hover.clone() {
                    crate::browser::set_input_hover_by_key(
                        &mut app.document,
                        &hover_key,
                        true,
                    );
                }
                if std::env::var_os("OAB_DUMP_DOM").is_some() {
                    // Full body text: pages whose fail() writes a message are
                    // diagnosable from the log without pixel reading.
                    fn collect_text(el: &crate::dom::Element, out: &mut String) {
                        for child in &el.children {
                            match child {
                                crate::dom::Node::Text(text) => {
                                    out.push_str(text.trim());
                                    out.push(' ');
                                }
                                crate::dom::Node::Element(child) => {
                                    collect_text(child, out);
                                }
                            }
                        }
                    }
                    let mut body_text = String::new();
                    collect_text(&app.document.render_root(), &mut body_text);
                    eprintln!("[dump-dom] body text: {}", body_text.trim());
                    // The overlay/hide diagnosis: print every element whose id
                    // matches a known overlay + its inline style attribute.
                    fn dump_overlay(el: &crate::dom::Element, depth: usize) {
                        if depth > 6 {
                            return;
                        }
                        if el.name == "div" {
                            if let Some(style) = el.attributes.get("style") {
                                if style.contains("display") {
                                    eprintln!(
                                        "[dump-dom] div style={}" ,
                                        style
                                    );
                                }
                            }
                        }
                        for child in &el.children {
                            if let crate::dom::Node::Element(child) = child {
                                dump_overlay(child, depth + 1);
                            }
                        }
                    }
                    dump_overlay(&app.document.render_root(), 0);
                    fn find_controls(el: &crate::dom::Element) -> Option<&crate::dom::Element> {
                        if el.attributes.has_class("controls") {
                            return Some(el);
                        }
                        for child in &el.children {
                            if let crate::dom::Node::Element(child) = child {
                                if let Some(found) = find_controls(child) {
                                    return Some(found);
                                }
                            }
                        }
                        None
                    }
                    if let Some(controls) = find_controls(&app.document.render_root()) {
                        let children: Vec<String> = controls
                            .children
                            .iter()
                            .map(|child| match child {
                                crate::dom::Node::Element(el) => {
                                    format!(
                                        "{}.{}",
                                        el.name,
                                        el.attributes.classes.join(",")
                                    )
                                }
                                crate::dom::Node::Text(_) => "text".to_owned(),
                            })
                            .collect();
                        eprintln!(
                            "[dump-dom] controls children={} {:?}",
                            children.len(),
                            children
                        );
                    } else {
                        eprintln!("[dump-dom] controls NOT FOUND");
                    }
                }
                needs_redraw = true;
            }
            Some((None, _)) => {
                if debug::enabled(debug::Target::Js, debug::Level::Warn) {
                    debug::log(
                        debug::Target::Js,
                        debug::Level::Warn,
                        format_args!("jsbridge: DOM snapshot parse failed"),
                    );
                }
            }
            None => {
                // Identical snapshot: the display list and the style cache
                // stay exactly as they are.
            }
        }
        if std::env::var("OAB_TRACE").is_ok() {
            eprintln!("TRACE dom {}ms (json {}ms)", dom_t0.elapsed().as_millis(), json_ms);
        }
    }

    // Canvas readback throttle: a full-frame GPU readback per tick is the
    // dominant cost on animated full-window canvases; cap it at ~30 fps.
    const CANVAS_PROBE_MIN_INTERVAL_US: u64 = 33_000;
    let probe_allowed = flags.canvas_changed
        && app
            .last_canvas_probe
            .is_none_or(|t| t.elapsed().as_micros() as u64 >= CANVAS_PROBE_MIN_INTERVAL_US);
    if probe_allowed {
        app.last_canvas_probe = Some(std::time::Instant::now());
    }
    if flags.canvas_changed && probe_allowed {
        let pt0 = std::time::Instant::now();
        let mut pool = std::mem::take(&mut app.canvas_readback_pool);
        let frames =
            app.js
                .as_ref()
                .map(|js| probe_canvas_frames(js, &mut pool, &app.canvas_frames));
        app.canvas_readback_pool = pool;
        if std::env::var("OAB_TRACE").is_ok() {
            eprintln!("TRACE probe {}ms", pt0.elapsed().as_millis());
        }
        if let Some(frames) = frames {
            app.canvas_frames = frames;
            // The refreshed frames are patched into the cached display list at
            // render time; only a missing canvas slot falls back to relayout.
            app.canvas_frames_dirty = true;
            needs_redraw = true;
        }
    }

    if flags.script_error {
        if debug::enabled(debug::Target::Js, debug::Level::Warn) {
            debug::log(
                debug::Target::Js,
                debug::Level::Warn,
                format_args!("jsbridge: script error reported"),
            );
        }
    }

    if flags.anim_active {
        needs_redraw = true;
    }

    // While the pointer is locked, tell the bridge where the recentre point is
    // (window centre in page CSS px): movementX/Y become the offset from it.
    if flags.pointer_locked {
        if let Some(js) = app.js.as_ref() {
            if let Some(vp) = app.styles_viewport {
                js.set_pointer_lock_centre(vp.width_px as f64 / 2.0, vp.height_px as f64 / 2.0);
            }
        }
    }

    // A running animation keeps the page unstable until the --wait-ms budget
    // (measured from page load) is exhausted; only then screenshots proceed.
    let deadline_elapsed = app.wait_ms == 0
        || app.js_page_started.is_some_and(|started| {
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX) >= app.wait_ms
        });
    let page_stable = !flags.anim_active || deadline_elapsed;
    app.js_stable = page_stable;

    JsPump {
        needs_redraw,
        page_stable,
        pointer_locked: flags.pointer_locked,
    }
}

/// Upper bound while probing JSB_GetCanvasInfo so a misbehaving DLL cannot
/// spin the refresh loop forever.
const MAX_PROBED_CANVASES: usize = 256;

/// Per-canvas readback buffers, two frames deep: by the next probe the display
/// list has replaced its clone of the N-2 frame, so that slot's strong count
/// is 1 and `Arc::get_mut` can refill it in place — no 4.9 MB alloc + zero.
fn probe_canvas_frames(
    js: &crate::jsbridge::JsBridge,
    pool: &mut Vec<(Option<Arc<Argb32Image>>, Option<Arc<Argb32Image>>)>,
    prev: &[Option<Arc<Argb32Image>>],
) -> Vec<Option<Arc<Argb32Image>>> {
    let mut frames = Vec::new();
    for index in 0..MAX_PROBED_CANVASES {
        let Some((_width, _height)) = js.canvas_info(index) else {
            break;
        };
        // Oldest slot first: its display-list clone was already replaced, so
        // its strong count should be 1 and it can be refilled in place.
        let mut reused = None;
        if let Some(pair) = pool.get_mut(index) {
            for slot in [&mut pair.1, &mut pair.0] {
                if let Some(img) = slot.take() {
                    if Arc::strong_count(&img) == 1 {
                        reused = Some(img);
                        break;
                    }
                    *slot = Some(img);
                }
            }
        }
        frames.push(match reused {
            Some(mut img) => {
                let inner = Arc::get_mut(&mut img).expect("strong count 1");
                match js.canvas_pixels_into(index, &mut inner.data) {
                    Some((w, h, fresh)) => {
                        inner.width = w;
                        inner.height = h;
                        // GPU copy not landed: the buffer holds the previous
                        // frame. Keep the currently DISPLAYED image (never
                        // rotate the pool here — swapping the two slots would
                        // alternate a stale frame with the current one, which
                        // read as "the view swings back to the initial angle
                        // and the enemies flicker between old/new positions").
                        if !fresh {
                            if let Some(shown) = prev.get(index) {
                                if let Some(shown) = shown {
                                    *inner = (**shown).clone();
                                }
                            }
                        }
                        Some(img)
                    }
                    None => None,
                }
            }
            None => js.canvas_pixels(index).map(|(image, fresh)| {
                // Fresh-allocation path: a skipped read leaves the zeroed
                // buffer black — show the currently displayed frame instead.
                if !fresh {
                    if let Some(Some(shown)) = prev.get(index) {
                        return (**shown).clone();
                    }
                }
                image
            }).map(Arc::new),
        });
    }
    // Rotate: slot0 keeps the fresh frame, slot1 the one before it.
    for (index, frame) in frames.iter().enumerate() {
        let entry = if index >= pool.len() {
            pool.push((None, None));
            pool.last_mut().expect("just pushed")
        } else {
            &mut pool[index]
        };
        entry.1 = entry.0.take();
        entry.0 = frame.clone();
    }
    frames
}

/// Forwards a mouse event to JS in viewport CSS coordinates (clientX/clientY).
/// The bridge adds the scroll itself for pageX/pageY and for page-space hit
/// testing of flow boxes; fixed boxes use the viewport pair directly.
pub(super) fn forward_mouse(app: &mut BrowserApp, event: &'static str, x_css_px: i32, y_css_px: i32) {
    let Some(js) = app.js.as_ref() else {
        return;
    };
    js.send_mouse(event, x_css_px as f64, y_css_px as f64);
}

/// The host's range-gesture channel: sets the `<input id>`'s value and fires
/// an `input` event, so the page's listeners (speed labels, handlers) react.
pub(super) fn set_input_value(app: &mut BrowserApp, id: &str, value: f32) {
    if let Some(js) = app.js.as_ref() {
        js.set_input_value(id, f64::from(value));
    }
}

pub(super) fn forward_key(app: &mut BrowserApp, keydown: bool, key: &str, code: &str) {
    if let Some(js) = app.js.as_ref() {
        js.send_key(keydown, key, code);
    }
}

/// Rects can only be published when the layout painted exactly the canvases
/// the document contains; otherwise the document-order indices would shift.
pub(super) fn canvas_rects_match_document(document: &Document, canvas_rects: &[Rect]) -> bool {
    canvas_rects.len() == crate::jsbridge::count_canvas_elements(document)
}
