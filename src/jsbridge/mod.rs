// jsbridge/mod.rs — dynamic bridge to the external C++ JS engine DLL.
//
// The DLL (jsbridge.dll, built from D:\browser\src\js\bridge) embeds the
// js_core engine plus a browser bridge layer (mini-DOM, canvas 2D rasterizer,
// timers, events). It is loaded at runtime with LoadLibraryW/GetProcAddress;
// when the DLL is missing every entry point degrades to the pre-bridge
// behavior (no JS execution, no canvas painting) and never panics.
//
// All JSB_* entry points of one handle must be called from the thread that
// created it (see jsbridge.h); BrowserApp runs on a single (main) thread,
// which satisfies that contract.

use crate::dom::Document;
use crate::image::Argb32Image;

pub use self::json::{document_from_json, serialize_document};

mod json;

const DLL_NAME: &str = "jsbridge.dll";
const DLL_FALLBACK_DIR: &str = r"D:\browser\build-jsbridge\Release";
const ENV_PATH_VAR: &str = "OAB_JSBIDGE";

const JSB_DIRTY_DOM: i32 = 1;
const JSB_DIRTY_CANVAS: i32 = 2;
const JSB_ANIM_ACTIVE: i32 = 4;
const JSB_SCRIPT_ERROR: i32 = 8;
const JSB_POINTER_LOCK: i32 = 16;

/// Bit flags reported by one pump round (see JSB_Pump in jsbridge.h).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PumpFlags {
    pub dom_changed: bool,
    pub canvas_changed: bool,
    pub anim_active: bool,
    pub script_error: bool,
    pub pointer_locked: bool,
}

impl PumpFlags {
    fn from_bits(bits: i32) -> Self {
        Self {
            dom_changed: bits & JSB_DIRTY_DOM != 0,
            canvas_changed: bits & JSB_DIRTY_CANVAS != 0,
            anim_active: bits & JSB_ANIM_ACTIVE != 0,
            script_error: bits & JSB_SCRIPT_ERROR != 0,
            pointer_locked: bits & JSB_POINTER_LOCK != 0,
        }
    }
}

/// Handle to the loaded JS bridge. `None` inside means the DLL is not
/// available and every operation degrades to a no-op.
pub struct JsBridge {
    inner: Option<imp::Loaded>,
}

impl JsBridge {
    /// Loads the DLL and creates the bridge handle. Returns None (with one
    /// debug log line) when the DLL cannot be found or initialized.
    pub fn attach() -> Option<JsBridge> {
        let inner = imp::attach()?;
        let bridge = JsBridge { inner: Some(inner) };
        // css-conditional-3 section 7.5: the supported-property table is
        // static for the process, so push it once at attach time.
        bridge.set_supported_properties(crate::style::KNOWN_PROPERTIES);
        Some(bridge)
    }

    /// Replaces the bridge DOM with the JSON snapshot of `doc`.
    /// Returns true when the DLL accepted the snapshot (0 from JSB_SetDocument).
    pub fn set_document(&self, doc: &Document) -> bool {
        let Some(inner) = &self.inner else {
            return false;
        };
        inner.set_document(doc)
    }

    /// Evaluates every collected `<script>` body. Returns true when the call
    /// succeeded; per-script errors reach us through the host log callback.
    pub fn run_scripts(&self) -> bool {
        let Some(inner) = &self.inner else {
            return false;
        };
        inner.run_scripts()
    }

    /// Sets the fetch/XHR file-resolution base (the document's directory).
    pub fn set_base_path(&self, path: &str) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_base_path(path)
    }

    /// cssom-view-1 section 4: pushes the loaded page URL to the bridge.
    pub fn set_document_url(&self, url: &str) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_document_url(url)
    }

    /// Runs due macro tasks (timers, rAF) without waiting.
    pub fn pump(&self, wait_ms: i32) -> Option<PumpFlags> {
        let Some(inner) = &self.inner else {
            return None;
        };
        inner.pump(wait_ms)
    }

    /// Fetches and frees the current bridge DOM JSON snapshot.
    pub fn take_document_json(&self) -> Option<String> {
        let Some(inner) = &self.inner else {
            return None;
        };
        inner.take_document_json()
    }

    /// Reports one element's computed style to the bridge (see
    /// JSB_SetComputedStyle). A no-op when the bridge is missing.
    pub fn set_computed_style(&self, seq: i32, json: &str) -> bool {
        let Some(inner) = &self.inner else {
            return false;
        };
        inner.set_computed_style(seq, json)
    }

    pub fn set_computed_style_by_hseq(&self, hseq: u32, json: &str) -> bool {
        let Some(inner) = &self.inner else {
            return false;
        };
        inner.set_computed_style_by_hseq(hseq, json)
}

    /// Backing store size (w, h) of the document-order canvas with `index`.
    pub fn canvas_info(&self, index: usize) -> Option<(i32, i32)> {
        let Some(inner) = &self.inner else {
            return None;
        };
        inner.canvas_info(index)
    }

    /// Copies the canvas backing store as premultiplied BGRA
    /// (exactly the host `Argb32Image` layout).
    /// Full-frame variant (allocates). The bool is `fresh`: false when the
    /// GPU copy had not landed and the returned image is NOT a real frame.
    pub fn canvas_pixels(&self, index: usize) -> Option<(Argb32Image, bool)> {
        let Some(inner) = &self.inner else {
            return None;
        };
        inner.canvas_pixels(index)
    }

    /// In-place variant for the compositor's per-frame readback: `buf` is
    /// reused when it already has the right size (no alloc, no zeroing).
    /// The third tuple element is `fresh`: false when the GPU copy had not
    /// landed and `buf` still holds the previous frame.
    pub fn canvas_pixels_into(&self, index: usize, buf: &mut Vec<u8>) -> Option<(u32, u32, bool)> {
        let Some(inner) = &self.inner else {
            return None;
        };
        inner.canvas_pixels_into(index, buf)
    }

    pub fn send_key(&self, keydown: bool, key: &str, code: &str) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.send_key(keydown, key, code);
    }

    /// `event`: "mousemove" | "mousedown" | "mouseup" | "click", in page CSS px.
    pub fn send_mouse(&self, event: &str, x: f64, y: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.send_mouse(event, x, y);
    }

    /// The host's range-gesture channel: sets the `<input id>`'s value and
    /// fires an `input` event, so the page's listeners react (speed labels).
    pub fn set_input_value(&self, id: &str, value: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_input_value(id, value);
    }

    /// While the pointer is locked the host recenters the cursor to the window
    /// centre; the bridge computes movementX/Y as the offset from that centre.
    pub fn set_pointer_lock_centre(&self, x: f64, y: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_pointer_lock_centre(x, y);
    }

    /// Publishes the layout rect of the document-order canvas with `index`.
    pub fn set_canvas_rect(&self, index: usize, x: f64, y: f64, w: f64, h: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_canvas_rect(index, x, y, w, h);
    }

    /// Publishes the viewport size for window.innerWidth/innerHeight.
    pub fn set_viewport(&self, w: f64, h: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_viewport(w, h);
    }

    /// cssom-view-1: publishes the scroll offsets for window.scrollX/Y.
    pub fn set_scroll(&self, x: f64, y: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_scroll(x, y);
    }

    /// Publishes page-space element rectangles for CSSOM hit testing.
    pub fn set_element_rects(&self, rects: &[crate::layout::ElementRect]) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_element_rects(rects);
    }

    /// css-conditional-3 section 7.5: pushes the supported-property table
    /// (CSS.supports / @supports leaf tests read it in the bridge).
    pub fn set_supported_properties(&self, properties: &[&str]) {
        let Some(inner) = &self.inner else {
            return;
        };
        inner.set_supported_properties(properties);
    }

    /// cssom-view-1: reads the pending scroll target and behavior from the bridge.
    pub fn get_scroll_state(&self) -> Option<(f64, i32)> {
        let Some(inner) = &self.inner else {
            return None;
        };
        inner.get_scroll_state()
    }
}

/// Number of `<canvas>` elements in the document, in document order.
pub fn count_canvas_elements(doc: &Document) -> usize {
    fn walk(element: &crate::dom::Element) -> usize {
        let mut count = usize::from(element.name == "canvas");
        for child in &element.children {
            if let crate::dom::Node::Element(child) = child {
                count += walk(child);
            }
        }
        count
    }
    walk(&doc.root)
}

/// Number of `<script>` elements in the document, in document order. The
/// screenshot-ready gate reports the page stable only once the deferred page
/// scripts have run; a document without scripts has nothing to wait for.
pub fn count_script_elements(doc: &Document) -> usize {
    fn walk(element: &crate::dom::Element) -> usize {
        let mut count = usize::from(element.name == "script");
        for child in &element.children {
            if let crate::dom::Node::Element(child) = child {
                count += walk(child);
            }
        }
        count
    }
    walk(&doc.root)
}

/// Maps a Win32 virtual key to the (KeyboardEvent.key, KeyboardEvent.code)
/// pair the bridge expects. Unmapped keys return None and are not forwarded.
pub fn vk_to_key_code(vk: u32) -> Option<(&'static str, &'static str)> {
    const VK_SHIFT: u32 = 0x10;
    const VK_RETURN: u32 = 0x0d;
    const VK_SPACE: u32 = 0x20;
    const VK_LEFT: u32 = 0x25;
    const VK_UP: u32 = 0x26;
    const VK_RIGHT: u32 = 0x27;
    const VK_DOWN: u32 = 0x28;
    const VK_ESCAPE: u32 = 0x1b;

    const DIGIT_KEYS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    const DIGIT_CODES: [&str; 10] = [
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
        "Digit9",
    ];
    const LETTER_KEYS: [&str; 26] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
        "s", "t", "u", "v", "w", "x", "y", "z",
    ];
    const LETTER_CODES: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];

    match vk {
        VK_LEFT => Some(("ArrowLeft", "ArrowLeft")),
        VK_UP => Some(("ArrowUp", "ArrowUp")),
        VK_RIGHT => Some(("ArrowRight", "ArrowRight")),
        VK_DOWN => Some(("ArrowDown", "ArrowDown")),
        VK_SPACE => Some((" ", "Space")),
        VK_RETURN => Some(("Enter", "Enter")),
        VK_SHIFT => Some(("Shift", "ShiftLeft")),
        VK_ESCAPE => Some(("Escape", "Escape")),
        0x30..=0x39 => {
            let index = (vk - 0x30) as usize;
            Some((DIGIT_KEYS[index], DIGIT_CODES[index]))
        }
        0x41..=0x5a => {
            let index = (vk - 0x41) as usize;
            Some((LETTER_KEYS[index], LETTER_CODES[index]))
        }
        _ => None,
    }
}

#[cfg(target_os = "windows")]
pub use imp::set_local_page_base;
mod imp {
    use core::ffi::{c_char, c_int, c_void};
    use std::ffi::{CStr, CString};
    use std::path::PathBuf;

    use super::{PumpFlags, DLL_FALLBACK_DIR, DLL_NAME, ENV_PATH_VAR};
    use crate::debug;
    use crate::dom::Document;
    use crate::image::Argb32Image;

    type BOOL = i32;
    type HMODULE = *mut c_void;

    /// Host callback table, matching JSB_Host in jsbridge.h (ctx, log, alert,
    /// on_title). The engine copies the struct; our trampoline functions are
    /// 'static and ctx stays null, so no lifetime management is needed.
    #[repr(C)]
    struct JsbHost {
        ctx: *mut c_void,
        log: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
        alert: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
        on_title: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
        parse_html: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char>,
        load_text_file: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char>,
    }

    unsafe extern "system" {
        fn LoadLibraryW(file_name: *const u16) -> HMODULE;
        fn GetProcAddress(module: HMODULE, name: *const c_char) -> *mut c_void;
        fn FreeLibrary(module: HMODULE) -> BOOL;
    }

    /// One live bridge: module handle, JSB handle, and the resolved entry points.
    pub(super) struct Loaded {
        jsb: *mut c_void,
        destroy_fn: unsafe extern "C" fn(*mut c_void),
        set_document_fn: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
        run_scripts_fn: unsafe extern "C" fn(*mut c_void) -> c_int,
        pump_fn: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
        get_document_json_fn: unsafe extern "C" fn(*mut c_void) -> *mut c_char,
        get_canvas_info_fn: unsafe extern "C" fn(*mut c_void, c_int, *mut c_int, *mut c_int) -> c_int,
        get_canvas_pixels_fn: unsafe extern "C" fn(*mut c_void, c_int, *mut u8, c_int) -> c_int,
        send_key_fn: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char),
        send_mouse_fn: unsafe extern "C" fn(*mut c_void, *const c_char, f64, f64),
        set_input_value_fn: unsafe extern "C" fn(*mut c_void, *const c_char, f64),
        set_pointer_lock_centre_fn: unsafe extern "C" fn(*mut c_void, f64, f64),
    set_base_path_fn: unsafe extern "C" fn(*mut c_void, *const c_char),
        set_document_url_fn: unsafe extern "C" fn(*mut c_void, *const c_char),
        set_canvas_rect_fn: unsafe extern "C" fn(*mut c_void, c_int, f64, f64, f64, f64),
        set_viewport_fn: unsafe extern "C" fn(*mut c_void, f64, f64),
        set_scroll_fn: unsafe extern "C" fn(*mut c_void, f64, f64),
        set_element_rects_fn: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
    set_supported_properties_fn: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
        get_scroll_state_fn: Option<unsafe extern "C" fn(*mut c_void, *mut f64, *mut c_int) -> c_int>,
        free_string_fn: unsafe extern "C" fn(*mut c_void, *mut c_char),
    set_computed_style_by_hseq_fn:
        Option<unsafe extern "C" fn(*mut c_void, u32, *const c_char) -> c_int>,
        set_computed_style_fn: Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char) -> c_int>,
    }

    thread_local! {
    /// The page base directory for the dynamic script reads (set per load).
    static LOCAL_PAGE_BASE: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Records the page base directory for `host_load_text_file`.
pub fn set_local_page_base(dir: Option<std::path::PathBuf>) {
    LOCAL_PAGE_BASE.with(|cell| *cell.borrow_mut() = dir);
}

pub(super) fn attach() -> Option<Loaded> {
        for path in candidate_paths() {
            if let Some(loaded) = try_load(&path) {
                return Some(loaded);
            }
        }
        if debug::enabled(debug::Target::Js, debug::Level::Debug) {
            debug::log(
                debug::Target::Js,
                debug::Level::Debug,
                format_args!("jsbridge- dll not found; running without JS"),
            );
        }
        None
    }

    fn candidate_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(value) = std::env::var_os(ENV_PATH_VAR) {
            if !value.is_empty() {
                paths.push(PathBuf::from(value));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                paths.push(dir.join(DLL_NAME));
            }
        }
        paths.push(PathBuf::from(DLL_FALLBACK_DIR).join(DLL_NAME));
        paths
    }

    fn try_load(path: &std::path::Path) -> Option<Loaded> {
        let Some(path_str) = path.to_str() else {
            return None;
        };
        let wide: Vec<u16> = path_str.encode_utf16().chain(std::iter::once(0)).collect();
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let loaded = resolve_and_create(module)?;
        if debug::enabled(debug::Target::Js, debug::Level::Debug) {
            let shown = debug::shorten(path_str, 72);
            debug::log(
                debug::Target::Js,
                debug::Level::Debug,
                format_args!("jsbridge+ dll={shown}"),
            );
        }
        Some(loaded)
    }

    /// Resolves every JSB_* symbol; on the first missing one frees the module
    /// and returns None.
    fn resolve_and_create(module: HMODULE) -> Option<Loaded> {
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let ptr = unsafe { GetProcAddress(module, $name.as_ptr().cast::<c_char>()) };
                if ptr.is_null() {
                    unsafe {
                        FreeLibrary(module);
                    }
                    return None;
                }
                // SAFETY: the DLL exports `$name` with exactly the C signature
                // of `$ty` (cdecl, matching jsbridge.h); `extern "C"` on x64.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) }
            }};
        }

        let destroy_fn = symbol!(b"JSB_Destroy\0", unsafe extern "C" fn(*mut c_void));
        let set_document_fn =
            symbol!(b"JSB_SetDocument\0", unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int);
        let run_scripts_fn = symbol!(b"JSB_RunScripts\0", unsafe extern "C" fn(*mut c_void) -> c_int);
        let pump_fn = symbol!(b"JSB_Pump\0", unsafe extern "C" fn(*mut c_void, c_int) -> c_int);
        let get_document_json_fn =
            symbol!(b"JSB_GetDocumentJson\0", unsafe extern "C" fn(*mut c_void) -> *mut c_char);
        let get_canvas_info_fn = symbol!(
            b"JSB_GetCanvasInfo\0",
            unsafe extern "C" fn(*mut c_void, c_int, *mut c_int, *mut c_int) -> c_int
        );
        let get_canvas_pixels_fn = symbol!(
            b"JSB_GetCanvasPixels\0",
            unsafe extern "C" fn(*mut c_void, c_int, *mut u8, c_int) -> c_int
        );
        let send_key_fn = symbol!(
            b"JSB_SendKey\0",
            unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char)
        );
        let send_mouse_fn =
            symbol!(b"JSB_SendMouse\0", unsafe extern "C" fn(*mut c_void, *const c_char, f64, f64));
        let set_input_value_fn = symbol!(
            b"JSB_SetInputValue\0",
            unsafe extern "C" fn(*mut c_void, *const c_char, f64)
        );
        let set_pointer_lock_centre_fn =
            symbol!(b"JSB_SetPointerLockCentre\0", unsafe extern "C" fn(*mut c_void, f64, f64));
        let set_base_path_fn =
            symbol!(b"JSB_SetBasePath\0", unsafe extern "C" fn(*mut c_void, *const c_char));
        let set_document_url_fn =
            symbol!(b"JSB_SetDocumentUrl\0", unsafe extern "C" fn(*mut c_void, *const c_char));
        let set_canvas_rect_fn =
            symbol!(b"JSB_SetCanvasRect\0", unsafe extern "C" fn(*mut c_void, c_int, f64, f64, f64, f64));
        let set_viewport_fn = symbol!(b"JSB_SetViewport\0", unsafe extern "C" fn(*mut c_void, f64, f64));
        let set_scroll_fn = symbol!(b"JSB_SetScroll\0", unsafe extern "C" fn(*mut c_void, f64, f64));
        let set_element_rects_fn = {
            let ptr = unsafe {
                GetProcAddress(module, b"JSB_SetElementRects\0".as_ptr().cast::<c_char>())
            };
            if ptr.is_null() {
                None
            } else {
                Some(unsafe {
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn(
                        *mut c_void,
                        *const c_char,
                    ) -> c_int>(ptr)
                })
            }
        };
        // Optional entry: an older DLL without it keeps the bridge alive
        // (the supported-property push just reports false and CSS.supports
        // degrades to unsupported for every declaration).
        let set_supported_properties_fn = {
            let ptr = unsafe {
                GetProcAddress(module, b"JSB_SetSupportedProperties\0".as_ptr().cast::<c_char>())
            };
            if ptr.is_null() {
                None
            } else {
                Some(unsafe {
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn(
                        *mut c_void,
                        *const c_char,
                    ) -> c_int>(ptr)
                })
            }
        };
        let get_scroll_state_fn = {
            let ptr = unsafe {
                GetProcAddress(module, b"JSB_GetScrollState\0".as_ptr().cast::<c_char>())
            };
            if ptr.is_null() {
                None
            } else {
                Some(unsafe {
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn(
                        *mut c_void,
                        *mut f64,
                        *mut c_int,
                    ) -> c_int>(ptr)
                })
            }
        };
        let free_string_fn =
            symbol!(b"JSB_FreeString\0", unsafe extern "C" fn(*mut c_void, *mut c_char));
            // Optional entry: an older DLL without it keeps the bridge alive
            // (the computed-style push just reports false).
            let set_computed_style_fn = {
                let ptr = unsafe {
                    GetProcAddress(module, b"JSB_SetComputedStyle\0".as_ptr().cast::<c_char>())
                };
                if ptr.is_null() {
                    None
                } else {
                    Some(unsafe {
                        std::mem::transmute::<*mut c_void, unsafe extern "C" fn(
                            *mut c_void,
                            c_int,
                            *const c_char,
                        ) -> c_int>(ptr)
                    })
                }
            };
let set_computed_style_by_hseq_fn = {
    let ptr = unsafe {
        GetProcAddress(module, b"JSB_SetComputedStyleByHSeq\0".as_ptr().cast::<c_char>())
    };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe {
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(
                *mut c_void,
                u32,
                *const c_char,
            ) -> c_int>(ptr)
        })
    }
};

        let version_fn = symbol!(b"JSB_Version\0", unsafe extern "C" fn() -> *const c_char);
        let create_fn =
            symbol!(b"JSB_Create\0", unsafe extern "C" fn(*const JsbHost) -> *mut c_void);

        let version_text = unsafe { lossy_cstr(version_fn()) };
        if debug::enabled(debug::Target::Js, debug::Level::Debug) {
            let version_text = debug::shorten(&version_text, 64);
            debug::log(
                debug::Target::Js,
                debug::Level::Debug,
                format_args!("jsbridge: version={version_text}"),
            );
        }

        // The DOMParser's host parser (the WHATWG HTML 8.5.1): the markup in,
// the document JSON out — the same serialization the SetDocument path
// uses. Allocated with the C allocator (the bridge frees it).
unsafe extern "C" fn host_parse_html(_ctx: *mut c_void, html: *const c_char) -> *mut c_char {
    if html.is_null() { return std::ptr::null_mut(); }
    let markup = std::ffi::CStr::from_ptr(html).to_string_lossy();
    let doc = crate::html::parse_document(&markup);
    let json = crate::jsbridge::json::serialize_document(&doc);
    match std::ffi::CString::new(json) {
        Ok(c) => c.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

// The dynamic <script src> file reader: resolves the reference against the
// page base directory and reads it as text (local files only; http/data:
// belong to the async resource loader). Allocated with the C allocator
// (the bridge frees it). Returns NULL when the file is unavailable.
unsafe extern "C" fn host_load_text_file(_ctx: *mut c_void, path: *const c_char) -> *mut c_char {
    if path.is_null() { return std::ptr::null_mut(); }
    let reference = std::ffi::CStr::from_ptr(path).to_string_lossy();
    let trimmed = reference.split('#').next().unwrap_or("").split('?').next().unwrap_or("").trim();
    if trimmed.is_empty() {
        return std::ptr::null_mut();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        // css-html 4.12: a dynamically inserted script with an http(s) src
        // fetches synchronously (the single-script blocking is the recorded
        // approximation; the async pool path covers the parse-time scripts).
        return match crate::net::fetch_url_text(trimmed) {
            Ok(text) => match std::ffi::CString::new(text) {
                Ok(c) => c.into_raw(),
                Err(_) => std::ptr::null_mut(),
            },
            Err(_) => std::ptr::null_mut(),
        };
    }
    if lower.starts_with("data:") {
        return std::ptr::null_mut();
    }
    let base = LOCAL_PAGE_BASE.with(|cell| cell.borrow().clone());
    let path = if trimmed.starts_with('/') {
        std::path::PathBuf::from(trimmed)
    } else {
        match &base {
            Some(dir) => dir.join(trimmed),
            None => std::path::PathBuf::from(trimmed),
        }
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => match std::ffi::CString::new(text) {
            Ok(c) => c.into_raw(),
            Err(_) => std::ptr::null_mut(),
        },
        Err(_) => std::ptr::null_mut(),
    }
}



let host = JsbHost {
            ctx: std::ptr::null_mut(),
            log: Some(host_log),
            alert: Some(host_alert),
            on_title: Some(host_on_title),
            // The host's HTML parser: until the host provides one, DOMParser
            // reports that no parser is available.
    parse_html: Some(host_parse_html),
    load_text_file: Some(host_load_text_file),
        };
        let jsb = unsafe { create_fn(&host) };
        if jsb.is_null() {
            unsafe {
                FreeLibrary(module);
            }
            return None;
        }

        Some(Loaded {
            jsb,
            destroy_fn,
            set_document_fn,
            run_scripts_fn,
            pump_fn,
            get_document_json_fn,
            get_canvas_info_fn,
            get_canvas_pixels_fn,
            send_key_fn,
            send_mouse_fn,
            set_input_value_fn,
            set_pointer_lock_centre_fn,
        set_base_path_fn,
            set_document_url_fn,
            set_canvas_rect_fn,
            set_viewport_fn,
            set_scroll_fn,
            set_element_rects_fn,
            set_supported_properties_fn,
            get_scroll_state_fn,
            free_string_fn,
            set_computed_style_fn,
            set_computed_style_by_hseq_fn,
        })
    }

    impl Loaded {
        pub(super) fn set_document(&self, doc: &Document) -> bool {
            let json = super::serialize_document(doc);
            let Ok(cjson) = CString::new(json) else {
                // Interior NUL in document text cannot round-trip through the
                // C API; treat the snapshot as malformed.
                return false;
            };
            let rc = unsafe { (self.set_document_fn)(self.jsb, cjson.as_ptr()) };
            rc == 0
        }

        pub(super) fn run_scripts(&self) -> bool {
            let rc = unsafe { (self.run_scripts_fn)(self.jsb) };
            rc >= 0
        }

        pub(super) fn pump(&self, wait_ms: i32) -> Option<PumpFlags> {
            let bits = unsafe { (self.pump_fn)(self.jsb, wait_ms) };
            Some(PumpFlags::from_bits(bits))
        }

        pub(super) fn take_document_json(&self) -> Option<String> {
            let ptr = unsafe { (self.get_document_json_fn)(self.jsb) };
            if ptr.is_null() {
                return None;
            }
            let text = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
            unsafe { (self.free_string_fn)(self.jsb, ptr) };
            Some(text)
        }

        /// Reports one element's computed style to the bridge (a JSON object
        /// of longhand name -> resolved value). Returns false when the bridge
        /// is missing or the element does not exist there.
        pub(super) fn set_computed_style(&self, seq: i32, json: &str) -> bool {
            let Some(push) = self.set_computed_style_fn else {
                return false;
            };
            let Ok(cjson) = CString::new(json) else {
                return false;
            };
            let rc = unsafe { (push)(self.jsb, seq, cjson.as_ptr()) };
            rc == 1
        }

    pub(super) fn set_computed_style_by_hseq(&self, hseq: u32, json: &str) -> bool {
        let Some(f) = self.set_computed_style_by_hseq_fn else {
            return false;
        };
        let Ok(cjson) = CString::new(json) else {
            return false;
        };
        let rc = unsafe { f(self.jsb, hseq, cjson.as_ptr()) };
if std::env::var_os("OAB_STYLE_DIAG").is_some() { eprintln!("[cs-wrap] hseq={} rc={}", hseq, rc); }
rc == 1
    }


        pub(super) fn canvas_info(&self, index: usize) -> Option<(i32, i32)> {
            let Ok(index) = c_int::try_from(index) else {
                return None;
            };
            let (mut width, mut height) = (0, 0);
            let rc = unsafe { (self.get_canvas_info_fn)(self.jsb, index, &mut width, &mut height) };
            if rc != 0 {
                return None;
            }
            Some((width, height))
        }

        pub(super) fn canvas_pixels(&self, index: usize) -> Option<(Argb32Image, bool)> {
            let (width, height) = self.canvas_info(index)?;
            if width <= 0 || height <= 0 {
                return None;
            }
            let width = width as usize;
            let height = height as usize;
            let len = width.checked_mul(height)?.checked_mul(4)?;
            let Ok(buf_bytes) = c_int::try_from(len) else {
                return None;
            };
            let mut buf = vec![0u8; len];
            let rc = unsafe {
                (self.get_canvas_pixels_fn)(self.jsb, index as c_int, buf.as_mut_ptr(), buf_bytes)
            };
            if rc < 0 || rc > 1 {
                return None;
            }
            // rc == 1: the copy had not landed; the zeroed buffer is NOT a
            // frame — the caller must substitute the displayed one (fresh=false).
            Argb32Image::new(width as u32, height as u32, buf)
                .ok()
                .map(|image| (image, rc == 0))
        }

        /// Compositor fast path: fills `buf` in place (no allocation, no
        /// zeroing — the bridge overwrites every byte on success). The caller
        /// reuses the previous frame's buffer through `Arc::get_mut`.
        /// Returns `fresh=false` when the GPU copy has not landed: buf keeps
        /// the previous frame and the caller must NOT rotate its frame pool
        /// (rotating would alternate two stale frames on screen).
        pub(super) fn canvas_pixels_into(&self, index: usize, buf: &mut Vec<u8>) -> Option<(u32, u32, bool)> {
            let (width, height) = self.canvas_info(index)?;
            if width <= 0 || height <= 0 {
                return None;
            }
            let len = (width as usize)
                .checked_mul(height as usize)?
                .checked_mul(4)?;
            let Ok(buf_bytes) = c_int::try_from(len) else {
                return None;
            };
            if buf.len() != len {
                *buf = vec![0u8; len];
            }
            let rc = unsafe {
                (self.get_canvas_pixels_fn)(self.jsb, index as c_int, buf.as_mut_ptr(), buf_bytes)
            };
            // 0 = fresh pixels, 1 = GPU copy not landed yet: buf keeps the
            // previous frame (the pooled buffer is reused verbatim), which the
            // compositor wants — the slot stays populated instead of nuking
            // the cached display list with a None frame.
            if rc < 0 || rc > 1 {
                return None;
            }
            Some((width as u32, height as u32, rc == 0))
        }

        pub(super) fn send_key(&self, keydown: bool, key: &str, code: &str) {
            let event_type = if keydown { "keydown" } else { "keyup" };
            let (Ok(event_type), Ok(key), Ok(code)) = (
                CString::new(event_type),
                CString::new(key),
                CString::new(code),
            ) else {
                return;
            };
            unsafe {
                (self.send_key_fn)(self.jsb, event_type.as_ptr(), key.as_ptr(), code.as_ptr());
            }
        }

        pub(super) fn send_mouse(&self, event: &str, x: f64, y: f64) {
            let Ok(event) = CString::new(event) else {
                return;
            };
            unsafe { (self.send_mouse_fn)(self.jsb, event.as_ptr(), x, y) };
        }

        /// The host's range-gesture channel: sets the input's value and fires
        /// an `input` event, so the page's listeners (speed labels) react.
        pub(super) fn set_input_value(&self, id: &str, value: f64) {
            let Ok(id) = CString::new(id) else {
                return;
            };
            unsafe { (self.set_input_value_fn)(self.jsb, id.as_ptr(), value) };
        }

        pub(super) fn set_pointer_lock_centre(&self, x: f64, y: f64) {
            unsafe { (self.set_pointer_lock_centre_fn)(self.jsb, x, y) };
        }

        pub(super) fn set_canvas_rect(&self, index: usize, x: f64, y: f64, w: f64, h: f64) {
            let Ok(index) = c_int::try_from(index) else {
                return;
            };
            unsafe { (self.set_canvas_rect_fn)(self.jsb, index, x, y, w, h) };
        }
        pub(super) fn set_viewport(&self, w: f64, h: f64) {
            unsafe { (self.set_viewport_fn)(self.jsb, w, h) };
        }

        pub(super) fn set_scroll(&self, x: f64, y: f64) {
            unsafe { (self.set_scroll_fn)(self.jsb, x, y) };
        }

        pub(super) fn set_supported_properties(&self, properties: &[&str]) {
            let Some(set) = self.set_supported_properties_fn else {
                return;
            };
            let mut json = String::from("[");
            for (index, name) in properties.iter().enumerate() {
                if index > 0 {
                    json.push(',');
                }
                json.push('"');
                json.push_str(name);
                json.push('"');
            }
            json.push(']');
            let _ = unsafe { set(self.jsb, json.as_ptr().cast::<c_char>()) };
        }

        pub(super) fn set_element_rects(&self, rects: &[crate::layout::ElementRect]) {
            let Some(set) = self.set_element_rects_fn else {
                return;
            };
            let mut json = String::from("[");
            for (index, entry) in rects.iter().enumerate() {
                if index > 0 {
                    json.push(',');
                }
                json.push_str(&format!(
                    "{{\"seq\":{},\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"z\":{},\"hit\":{},\"fixed\":{}}}",
                    entry.seq,
                    entry.rect.x,
                    entry.rect.y,
                    entry.rect.width,
                    entry.rect.height,
                    entry.z_index,
                    if entry.hit_test { "true" } else { "false" },
                    if entry.is_fixed { "true" } else { "false" },
                ));
            }
            json.push(']');
            let Ok(cjson) = CString::new(json) else {
                return;
            };
            unsafe { set(self.jsb, cjson.as_ptr()) };
        }

        pub(super) fn get_scroll_state(&self) -> Option<(f64, i32)> {
            let get = self.get_scroll_state_fn?;
            let mut target = 0.0;
            let mut behavior = 0;
            let rc = unsafe { get(self.jsb, &mut target, &mut behavior) };
            if rc == 0 { Some((target, behavior)) } else { None }
        }

        /// Sets the fetch/XHR file-resolution base (the document's directory).
        pub(super) fn set_base_path(&self, path: &str) {
            let f = self.set_base_path_fn;
            let c = std::ffi::CString::new(path).unwrap_or_default();
            unsafe { f(self.jsb, c.as_ptr()) };
        }

        /// cssom-view-1 section 4: pushes the loaded page URL so the
        /// bridge's location.href/document.URL reflect it.
        pub(super) fn set_document_url(&self, url: &str) {
            let f = self.set_document_url_fn;
            let c = std::ffi::CString::new(url).unwrap_or_default();
            unsafe { f(self.jsb, c.as_ptr()) };
        }
    }

    impl Drop for Loaded {
        fn drop(&mut self) {
            // The engine's heap teardown is O(heap): a page that parsed a
            // large script (three.min.js) spends 20-60+ seconds of 100% CPU
            // in destroy_fn AFTER the window is gone — the user reads this as
            // "exe not responding" on every close. The bridge holds worker
            // threads and thread-affine JS state, so the destroy cannot be
            // moved to a helper thread either (it deadlocks there). The
            // process is exiting regardless, so SKIP the teardown: the OS
            // reclaims the whole heap at process exit, which is imminent
            // (the module itself is deliberately not freed either — see the
            // comment below).
            eprintln!("[teardown] skipped destroy");
            let _ = (self.destroy_fn, self.jsb);
            // The module is deliberately NOT freed: the bridge keeps worker
            // threads alive past the last handle, and unloading the code under
            // them crashed at process exit (jsbridge.dll_unloaded access
            // violations in the crash log). The OS reclaims everything when
            // the process exits, which is always imminent for a dropped
            // handle.
        }
    }

    unsafe extern "C" fn host_log(_ctx: *mut c_void, msg: *const c_char) {
        if debug::enabled(debug::Target::Js, debug::Level::Debug) {
            let text = unsafe { lossy_cstr(msg) };
            let text = debug::shorten(&text, 96);
            debug::log(debug::Target::Js, debug::Level::Debug, format_args!("log {text}"));
        }
    }

    unsafe extern "C" fn host_alert(_ctx: *mut c_void, msg: *const c_char) {
        if debug::enabled(debug::Target::Js, debug::Level::Info) {
            let text = unsafe { lossy_cstr(msg) };
            let text = debug::shorten(&text, 96);
            debug::log(debug::Target::Js, debug::Level::Info, format_args!("alert {text}"));
        }
    }

    unsafe extern "C" fn host_on_title(_ctx: *mut c_void, title: *const c_char) {
        if debug::enabled(debug::Target::Js, debug::Level::Debug) {
            let text = unsafe { lossy_cstr(title) };
            let text = debug::shorten(&text, 96);
            debug::log(debug::Target::Js, debug::Level::Debug, format_args!("title {text}"));
        }
    }

    unsafe fn lossy_cstr(ptr: *const c_char) -> String {
        if ptr.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{PumpFlags};
    use crate::dom::Document;
    use crate::image::Argb32Image;

    /// The JS bridge DLL is a Windows (MSVC) artifact; other platforms stay
    /// on the pre-bridge path.
    pub(super) struct Loaded;

    pub(super) fn attach() -> Option<Loaded> {
        None
    }

    impl Loaded {
        pub(super) fn set_document(&self, _doc: &Document) -> bool {
            false
        }

        pub(super) fn run_scripts(&self) -> bool {
            false
        }

        pub(super) fn pump(&self, _wait_ms: i32) -> Option<PumpFlags> {
            None
        }

        pub(super) fn take_document_json(&self) -> Option<String> {
            None
        }

        pub(super) fn canvas_info(&self, _index: usize) -> Option<(i32, i32)> {
            None
        }

        pub(super) fn canvas_pixels(&self, _index: usize) -> Option<Argb32Image> {
            None
        }

        pub(super) fn send_key(&self, _keydown: bool, _key: &str, _code: &str) {}

        pub(super) fn send_mouse(&self, _event: &str, _x: f64, _y: f64) {}

        pub(super) fn set_input_value(&self, _id: &str, _value: f64) {}

        pub(super) fn set_canvas_rect(&self, _index: usize, _x: f64, _y: f64, _w: f64, _h: f64) {}

        pub(super) fn set_viewport(&self, _w: f64, _h: f64) {}
        pub(super) fn set_scroll(&self, _x: f64, _y: f64) {}
        pub(super) fn set_supported_properties(&self, _properties: &[&str]) {}
        pub(super) fn set_element_rects(&self, _rects: &[crate::layout::ElementRect]) {}
        pub(super) fn get_scroll_state(&self) -> Option<(f64, i32)> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{Element, Node};

    fn element(name: &str) -> Element {
        Element {
            name: name.to_owned(),
            attributes: Default::default(),
            children: Vec::new(),
        }
    }

    #[test]
    fn vk_map_covers_cursor_and_typing_keys() {
        assert_eq!(vk_to_key_code(0x25), Some(("ArrowLeft", "ArrowLeft")));
        assert_eq!(vk_to_key_code(0x26), Some(("ArrowUp", "ArrowUp")));
        assert_eq!(vk_to_key_code(0x27), Some(("ArrowRight", "ArrowRight")));
        assert_eq!(vk_to_key_code(0x28), Some(("ArrowDown", "ArrowDown")));
        assert_eq!(vk_to_key_code(0x20), Some((" ", "Space")));
        assert_eq!(vk_to_key_code(0x0d), Some(("Enter", "Enter")));
        assert_eq!(vk_to_key_code(0x41), Some(("a", "KeyA")));
        assert_eq!(vk_to_key_code(0x5a), Some(("z", "KeyZ")));
        assert_eq!(vk_to_key_code(0x30), Some(("0", "Digit0")));
        assert_eq!(vk_to_key_code(0x39), Some(("9", "Digit9")));
        assert_eq!(vk_to_key_code(0x10), Some(("Shift", "ShiftLeft")));
        assert_eq!(vk_to_key_code(0x09), None);
        assert_eq!(vk_to_key_code(0x1b), Some(("Escape", "Escape")));
        assert_eq!(vk_to_key_code(u32::MAX), None);
    }

    #[test]
    fn dom_json_roundtrip() {
        let mut root = element("#document");
        let mut div = element("div");
        div.attributes.insert("id".to_owned(), "x".to_owned());
        div.attributes.insert("class".to_owned(), "a b".to_owned());
        div.attributes.insert("style".to_owned(), "color:red".to_owned());
        div.attributes.insert("width".to_owned(), "320".to_owned());
        div.attributes.insert("data-x".to_owned(), "quotes \" and \\ backslash".to_owned());
        div.children.push(Node::Text("text with 😀 and 中文".to_owned()));
        let mut script = element("script");
        script.children.push(Node::Text("if (a < b && c > d) run();".to_owned()));
        let mut body = element("body");
        body.children.push(Node::Element(div));
        body.children.push(Node::Element(script));
        root.children.push(Node::Element(body));
        let doc = Document { root };

        let json = serialize_document(&doc);
        let parsed = document_from_json(&json).expect("roundtrip parse");
        assert_eq!(parsed, doc);
    }

    #[test]
    fn serializer_escapes_control_characters() {
        let mut root = element("#document");
        root.children.push(Node::Text("\u{0001}\u{001f}中文".to_owned()));
        let doc = Document { root };

        let json = serialize_document(&doc);
        assert!(json.contains("\\u0001"));
        assert!(json.contains("\\u001f"));
        assert!(json.contains("中文"));
        let parsed = document_from_json(&json).expect("parse escaped text");
        assert_eq!(parsed, doc);
    }

    #[test]
    fn parser_handles_unicode_escapes_and_surrogate_pairs() {
        let parsed = document_from_json(
            "{\"tag\":\"#document\",\"attrs\":{},\"children\":[\"\\u4e2d\\uD83D\\uDE00\"]}",
        )
        .expect("parse unicode escapes");
        assert_eq!(parsed.root.children, vec![Node::Text("中😀".to_owned())]);
    }

    #[test]
    fn parser_rejects_malformed_json() {
        assert!(document_from_json("{").is_none());
        assert!(document_from_json("{\"tag\":\"#document\"} extra").is_none());
        assert!(document_from_json("[]").is_none());
        assert!(document_from_json("{\"children\":[]}").is_none());
    }

    #[test]
    fn count_canvas_elements_walks_document_order() {
        let mut root = element("#document");
        let mut body = element("body");
        body.children.push(Node::Element(element("canvas")));
        let mut div = element("div");
        div.children.push(Node::Element(element("canvas")));
        div.children.push(Node::Text("x".to_owned()));
        body.children.push(Node::Element(div));
        body.children.push(Node::Element(element("img")));
        root.children.push(Node::Element(body));
        let doc = Document { root };

        assert_eq!(count_canvas_elements(&doc), 2);
    }
}
