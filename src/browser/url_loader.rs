use crate::css::Stylesheet;
use crate::dom::Document;
use crate::url::Url;
use std::sync::Arc;

pub(super) struct UrlLoader {
    pub(super) base_url: Url,
    pub(super) pool: crate::net::FetchPool,
    pub(super) html_request_id: crate::net::RequestId,
    pub(super) html_loaded: bool,
    pub(super) stylesheets: Vec<StylesheetSlot>,
    /// css-html §4.12: external scripts (async fetch, then inline the text
    /// so the bridge's SetDocument + RunScripts path executes them).
    pub(super) scripts: Vec<ScriptSlot>,
    /// The fetch URLs parallel to `scripts` (the DOM match key).
    pub(super) script_urls: Vec<String>,
}

/// One external `<script src>`: the request and the loaded text.
pub(super) struct ScriptSlot {
    pub(super) request_id: crate::net::RequestId,
    pub(super) loaded: Option<String>,
}

impl UrlLoader {
    pub(super) fn new(base_url: Url) -> Result<UrlLoader, String> {
        let mut pool = crate::net::FetchPool::new(8).with_label("page");
        let html_request_id = pool.fetch_bytes(base_url.as_str().to_owned())?;
        Ok(UrlLoader {
            base_url,
            pool,
            html_request_id,
            html_loaded: false,
            stylesheets: Vec::new(),
            scripts: Vec::new(),
            script_urls: Vec::new(),
        })
    }

    pub(super) fn fetch_stylesheets(&mut self, document: &Document) -> Result<Vec<StylesheetSlot>, String> {
        let mut refs = Vec::new();
        collect_stylesheet_refs(&document.root, &self.base_url, &mut refs)?;

        let mut slots = Vec::with_capacity(refs.len());
        for reference in refs {
            match reference {
                StylesheetRef::Inline { css, media } => slots.push(StylesheetSlot::Inline {
                    stylesheet: Arc::new(Stylesheet::parse(&css)),
                    media,
                }),
                StylesheetRef::External { url, media } => {
                    let id = self.pool.fetch_bytes(url.clone())?;
                    slots.push(StylesheetSlot::External {
                        request_id: id,
                        stylesheet: None,
                        media,
                    });
                }
            }
        }

        Ok(slots)
    }

    pub(super) fn ready_for_screenshot(&self) -> bool {
        if !self.html_loaded {
            return false;
        }
        self.stylesheets.iter().all(|slot| slot.is_loaded())
            && self.scripts.iter().all(|slot| slot.loaded.is_some())
    }

    /// Collects the external script srcs (http/https) and fetches them
    /// through the pool. Local files stay on the
    /// inline_local_script_sources path.
    pub(super) fn fetch_scripts(&mut self, document: &Document) -> Result<(), String> {
        let mut refs = Vec::new();
        collect_script_srcs(&document.root, &self.base_url, &mut refs);
        for url in refs {
            let id = self.pool.fetch_bytes(url.clone())?;
            self.scripts.push(ScriptSlot {
                request_id: id,
                loaded: None,
            });
            self.script_urls.push(url);
        }
        Ok(())
    }
}

pub(super) enum StylesheetSlot {
    Inline {
        stylesheet: Arc<Stylesheet>,
        media: Option<String>,
    },
    External {
        request_id: crate::net::RequestId,
        stylesheet: Option<Arc<Stylesheet>>,
        media: Option<String>,
    },
}

impl StylesheetSlot {
    pub(super) fn request_id(&self) -> Option<crate::net::RequestId> {
        match self {
            StylesheetSlot::Inline { .. } => None,
            StylesheetSlot::External { request_id, .. } => Some(*request_id),
        }
    }

    pub(super) fn set_stylesheet(&mut self, stylesheet: Arc<Stylesheet>) {
        match self {
            StylesheetSlot::Inline { .. } => {}
            StylesheetSlot::External {
                stylesheet: slot_sheet,
                ..
            } => {
                *slot_sheet = Some(stylesheet);
            }
        }
    }

    fn is_loaded(&self) -> bool {
        match self {
            StylesheetSlot::Inline { .. } => true,
            StylesheetSlot::External { stylesheet, .. } => stylesheet.is_some(),
        }
    }
}

pub(super) fn stylesheet_sources_from_loader(slots: &[StylesheetSlot]) -> Vec<super::StylesheetSource> {
    let mut out = Vec::new();
    for slot in slots {
        match slot {
            StylesheetSlot::Inline { stylesheet, media } => out.push(super::StylesheetSource {
                stylesheet: stylesheet.clone(),
                media: media.clone(),
            }),
            StylesheetSlot::External {
                stylesheet: Some(stylesheet),
                media,
                ..
            } => out.push(super::StylesheetSource {
                stylesheet: stylesheet.clone(),
                media: media.clone(),
            }),
            StylesheetSlot::External {
                stylesheet: None, ..
            } => {}
        }
    }
    out
}

enum StylesheetRef {
    Inline {
        css: String,
        media: Option<String>,
    },
    External {
        url: String,
        media: Option<String>,
    },
}

/// Collects the external script srcs (http/https only — local files stay
/// on the inline_local_script_sources path).
fn collect_script_srcs(element: &crate::dom::Element, base_url: &Url, out: &mut Vec<String>) {
    if element.name == "script" {
        let has_code = element.children.iter().any(|child| {
            matches!(child, crate::dom::Node::Text(text) if !text.trim().is_empty())
        });
        let src = element.attributes.get("src").map(|v| v.to_string());
        if let (false, Some(src)) = (has_code, src) {
            let lower = src.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                out.push(src);
            } else if let Some(resolved) = base_url.resolve(&src) {
                out.push(resolved.as_str().to_owned());
            }
        }
    }
    for child in &element.children {
        if let crate::dom::Node::Element(el) = child {
            collect_script_srcs(el, base_url, out);
        }
    }
}

/// Sets the text of the script elements at `paths` (the attribute walk the
/// fetch loop uses to match the loaded texts back to their elements).
pub(super) fn inline_script_texts(
    element: &mut crate::dom::Element,
    base_url: &Url,
    loaded: &[(String, String)],
) {
    if element.name == "script" && !loaded.is_empty() {
        let has_code = element.children.iter().any(|child| {
            matches!(child, crate::dom::Node::Text(text) if !text.trim().is_empty())
        });
        let src = element.attributes.get("src").map(|v| v.to_string());
        if let (false, Some(src)) = (has_code, src) {
            let resolved = if src.starts_with("http://") || src.starts_with("https://") {
                Some(src.clone())
            } else {
                base_url.resolve(&src).map(|u| u.as_str().to_owned())
            };
            if let Some(resolved) = resolved {
                if let Some((_, text)) = loaded.iter().find(|(url, _)| *url == resolved) {
                    element.children.push(crate::dom::Node::Text(text.clone()));
                }
            }
        }
        return;
    }
    for child in &mut element.children {
        if let crate::dom::Node::Element(el) = child {
            inline_script_texts(el, base_url, loaded);
        }
    }
}

fn collect_stylesheet_refs(
    element: &crate::dom::Element,
    base_url: &Url,
    out: &mut Vec<StylesheetRef>,
) -> Result<(), String> {
    if element.name == "style" {
        let mut css = String::new();
        for child in &element.children {
            if let crate::dom::Node::Text(text) = child {
                css.push_str(text);
                css.push('\n');
            }
        }
        out.push(StylesheetRef::Inline {
            css,
            media: element.attributes.get("media").map(str::to_owned),
        });
    }

    if super::is_stylesheet_link(element) {
        if let Some(href) = element.attributes.get("href") {
            let href = href.trim();
            if !href.is_empty() {
                // RFC 2397 data: URLs carry the CSS inline — acid2's
                // preferred stylesheet (.picture background:none) rides one.
                if let Some(css) = href.strip_prefix("data:text/css,") {
                    // Percent-decode the payload (the %XX escapes).
                    let bytes = css.as_bytes();
                    let mut decoded = String::new();
                    let mut i = 0;
                    while i < bytes.len() {
                        if bytes[i] == b'%' && i + 2 < bytes.len() + 1 {
                            if let Ok(byte) =
                                u8::from_str_radix(&css[i + 1..i + 3].trim(), 16)
                            {
                                decoded.push(byte as char);
                                i += 3;
                                continue;
                            }
                        }
                        decoded.push(bytes[i] as char);
                        i += 1;
                    }
                    out.push(StylesheetRef::Inline {
                        css: decoded,
                        media: element.attributes.get("media").map(str::to_owned),
                    });
                } else {
                    let url = if href.starts_with("http://")
                        || href.starts_with("https://")
                    {
                        href.to_owned()
                    } else {
                        base_url
                            .resolve(href)
                            .ok_or_else(|| {
                                format!("Failed to resolve stylesheet URL: {href}")
                            })?
                            .as_str()
                            .to_owned()
                    };
                    out.push(StylesheetRef::External {
                        url,
                        media: element.attributes.get("media").map(str::to_owned),
                    });
                }
            }
        }
    }

    for child in &element.children {
        if let crate::dom::Node::Element(el) = child {
            collect_stylesheet_refs(el, base_url, out)?;
        }
    }

    Ok(())
}

