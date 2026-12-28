use crate::debug;
use crate::net;
use crate::url::Url;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub trait ResourceLoader {
    fn load_bytes(&self, reference: &str) -> Result<Option<Arc<Vec<u8>>>, String>;

    /// Latest backing store of the document-order `<canvas>` with `index`.
    /// Only the app-level canvas view overrides this; plain image loaders
    /// keep the default None, which leaves canvases unpainted.
    fn load_canvas(&self, _index: usize) -> Option<Arc<crate::image::Argb32Image>> {
        None
    }
}

pub struct NoResources;

impl ResourceLoader for NoResources {
    fn load_bytes(&self, _reference: &str) -> Result<Option<Arc<Vec<u8>>>, String> {
        Ok(None)
    }
}

#[derive(Clone, Debug)]
pub enum ResourceBase {
    Url(Url),
    FileDir(PathBuf),
}

pub struct ResourceManager {
    base: ResourceBase,
    state: RefCell<ResourceState>,
}

impl ResourceManager {
    pub fn from_url(base: Url) -> Self {
        Self::new(ResourceBase::Url(base))
    }

    pub fn from_file_dir(base_dir: PathBuf) -> Self {
        Self::new(ResourceBase::FileDir(base_dir))
    }

    fn new(base: ResourceBase) -> Self {
        Self {
            base,
            state: RefCell::new(ResourceState::new()),
        }
    }

    pub fn tick(&self) -> ResourceTickResult {
        self.state.borrow_mut().drain_events()
    }

    pub fn pending_count(&self) -> usize {
        self.state.borrow().pending.len()
    }

    fn resolve_reference(&self, reference: &str) -> Option<ResolvedReference> {
        resolve_reference(&self.base, reference)
    }

    fn cache_file(&self, path: PathBuf) -> Option<Arc<Vec<u8>>> {
        let mut state = self.state.borrow_mut();
        let key = ResolvedReference::File(path.clone());

        if let Some(bytes) = state.cache_ok.get(&key) {
            return Some(Arc::clone(bytes));
        }
        if state.cache_fail.contains(&key) {
            return None;
        }

        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                if debug::enabled(debug::Target::Res, debug::Level::Warn) {
                    let path_display = path.display().to_string();
                    let path_display = debug::shorten(&path_display, 64);
                    let err = err.to_string();
                    let err = debug::shorten(&err, 48);
                    debug::log(
                        debug::Target::Res,
                        debug::Level::Warn,
                        format_args!("file! path={path_display} err={err}"),
                    );
                }
                state.cache_fail.insert(key);
                return None;
            }
        };

        if !crate::image::looks_like_supported_image(&bytes) {
            if debug::enabled(debug::Target::Res, debug::Level::Warn) {
                let path_display = path.display().to_string();
                let path_display = debug::shorten(&path_display, 64);
                debug::log(
                    debug::Target::Res,
                    debug::Level::Warn,
                    format_args!("file! path={path_display} err=unsupported_image"),
                );
            }
            state.cache_fail.insert(key);
            return None;
        }

        let bytes = Arc::new(bytes);
        state.cache_ok.insert(key, Arc::clone(&bytes));
        if debug::enabled(debug::Target::Res, debug::Level::Debug) {
            let path_display = path.display().to_string();
            let path_display = debug::shorten(&path_display, 64);
            debug::log(
                debug::Target::Res,
                debug::Level::Debug,
                format_args!("file+ path={path_display} ok bytes={}", bytes.len()),
            );
        }
        Some(bytes)
    }

    fn cache_url(&self, url: String) -> Result<Option<Arc<Vec<u8>>>, String> {
        let mut state = self.state.borrow_mut();
        let key = ResolvedReference::Url(url.clone());

        if let Some(bytes) = state.cache_ok.get(&key) {
            return Ok(Some(Arc::clone(bytes)));
        }
        if state.cache_fail.contains(&key) {
            return Ok(None);
        }

        if state.pending.contains_key(&key) {
            return Ok(None);
        }

        match state.pool.fetch_bytes(url) {
            Ok(request_id) => {
                state.pending.insert(key, request_id);
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }
}

impl ResourceLoader for ResourceManager {
    fn load_bytes(&self, reference: &str) -> Result<Option<Arc<Vec<u8>>>, String> {
        let Some(resolved) = self.resolve_reference(reference) else {
            return Ok(None);
        };

        match resolved {
            ResolvedReference::File(path) => Ok(self.cache_file(path)),
            ResolvedReference::Url(url) => self.cache_url(url),
            // css-values-3 §3.4: a data: URL decodes inline (no cache/pool).
            ResolvedReference::DataUrl(bytes) => {
                if bytes.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(Arc::new(bytes)))
                }
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ResourceTickResult {
    pub new_successes: usize,
}

struct ResourceState {
    pool: net::FetchPool,
    pending: HashMap<ResolvedReference, net::RequestId>,
    cache_ok: HashMap<ResolvedReference, Arc<Vec<u8>>>,
    cache_fail: HashSet<ResolvedReference>,
}

impl ResourceState {
    fn new() -> Self {
        Self {
            pool: net::FetchPool::new(8).with_label("res"),
            pending: HashMap::new(),
            cache_ok: HashMap::new(),
            cache_fail: HashSet::new(),
        }
    }

    fn drain_events(&mut self) -> ResourceTickResult {
        let mut new_successes = 0usize;

        while let Some(event) = self.pool.try_recv() {
            let key = ResolvedReference::Url(event.url);
            let Some(_) = self.pending.remove(&key) else {
                continue;
            };

            match event.result {
                Ok(bytes) => {
                    if crate::image::looks_like_supported_image(&bytes) {
                        self.cache_ok.insert(key, Arc::new(bytes));
                        new_successes = new_successes.saturating_add(1);
                    } else {
                        if debug::enabled(debug::Target::Res, debug::Level::Warn) {
                            let url = match &key {
                                ResolvedReference::Url(url) => debug::shorten(url, 64),
                                ResolvedReference::File(_) => debug::shorten("", 64),
                                ResolvedReference::DataUrl(_) => debug::shorten("data:", 64),
                            };
                            debug::log(
                                debug::Target::Res,
                                debug::Level::Warn,
                                format_args!(
                                    "url! id={} url={url} err=unsupported_image",
                                    event.id.as_u64()
                                ),
                            );
                        }
                        self.cache_fail.insert(key);
                    }
                }
                Err(err) => {
                    if debug::enabled(debug::Target::Res, debug::Level::Warn) {
                        let url = match &key {
                            ResolvedReference::Url(url) => debug::shorten(url, 64),
                            ResolvedReference::File(_) => debug::shorten("", 64),
                            ResolvedReference::DataUrl(_) => debug::shorten("data:", 64),
                        };
                        let err = debug::shorten(&err, 48);
                        debug::log(
                            debug::Target::Res,
                            debug::Level::Warn,
                            format_args!("url! id={} url={url} err={err}", event.id.as_u64()),
                        );
                    }
                    self.cache_fail.insert(key);
                }
            }
        }

        ResourceTickResult { new_successes }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ResolvedReference {
    Url(String),
    File(PathBuf),
    /// css-values-3 §3.4: a data: URL (base64 body decoded inline).
    DataUrl(Vec<u8>),
}

fn resolve_reference(base: &ResourceBase, reference: &str) -> Option<ResolvedReference> {
    let reference = reference.trim();
    if reference.is_empty() {
        return None;
    }

    if reference.starts_with("http://") || reference.starts_with("https://") {
        return Some(ResolvedReference::Url(reference.to_owned()));
    }

    // css-values-3 §3.4: data:[<mediatype>][;base64],<data> — decode inline.
    // The payload may carry percent-escapes (the HTTrack-mirrored pages
    // escape '/' and '=' inside the base64 body) — decode them first, or the
    // base64 decode fails on every escaped byte.
    if let Some(rest) = reference.strip_prefix("data:") {
        let percent_decode = |input: &str| -> Vec<u8> {
            let bytes = input.as_bytes();
            let mut out = Vec::with_capacity(bytes.len());
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'%' && i + 2 < bytes.len() {
                    if let Ok(byte) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                        out.push(byte);
                        i += 3;
                        continue;
                    }
                }
                out.push(bytes[i]);
                i += 1;
            }
            out
        };
        let mut parts = rest.splitn(2, ',');
        let meta = parts.next().unwrap_or("");
        let data = parts.next().unwrap_or("");
        if meta.to_ascii_lowercase().ends_with(";base64") {
            let decoded_payload = String::from_utf8_lossy(&percent_decode(data.trim()))
                .into_owned();
            if let Some(bytes) = crate::url::decode_base64(&decoded_payload) {
                return Some(ResolvedReference::DataUrl(bytes));
            }
        }
        return Some(ResolvedReference::DataUrl(percent_decode(data)));
    }

    match base {
        ResourceBase::Url(base) => {
            let url = base.resolve(reference)?.as_str().to_owned();
            Some(ResolvedReference::Url(url))
        }
        ResourceBase::FileDir(dir) => Some(ResolvedReference::File(resolve_file_reference(
            dir, reference,
        ))),
    }
}

fn resolve_file_reference(base_dir: &Path, reference: &str) -> PathBuf {
    let reference = reference
        .split('#')
        .next()
        .unwrap_or(reference)
        .split('?')
        .next()
        .unwrap_or(reference)
        .trim();

    if reference.starts_with('/') {
        return PathBuf::from(reference);
    }

    base_dir.join(reference)
}

// Decodes a `data:` image URL straight to pixels (WHATWG HTML section
// 4.8.6: the object's intrinsic size needs the natural image dimensions
// before layout can place the replaced box).
pub fn decode_data_uri_image(data: &str) -> Option<crate::image::Argb32Image> {
    let reference = data.trim();
    let rest = reference.strip_prefix("data:")?;
    let percent_decode = |input: &str| -> Vec<u8> {
        let bytes = input.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let Ok(byte) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        out
    };
    let mut parts = rest.splitn(2, ',');
    let meta = parts.next().unwrap_or("");
    let payload = parts.next().unwrap_or("");
    let bytes = if meta.to_ascii_lowercase().ends_with(";base64") {
        let owned_payload = percent_decode(payload.trim());
        let decoded_payload = String::from_utf8_lossy(&owned_payload).into_owned();
        crate::url::decode_base64(&decoded_payload)?
    } else {
        percent_decode(payload)
    };
    if !crate::image::looks_like_supported_image(&bytes) {
        return None;
    }
    crate::image::decode_image(&bytes).ok()
}
