use super::builder::{MatchedRule, StyleBuilder};
use super::{CssAnimation, ComputedStyle, Display, RawAnimation, TransformFn};
use crate::css::{CompoundSelector, Declaration, PseudoElement, Stylesheet};
use crate::dom::{Document, Element, Node};
use crate::render::Viewport;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub struct StyleComputer {
    stylesheets: Vec<Arc<Stylesheet>>,
    rules: Vec<RuleRef>,
    index: SelectorIndex,
    keyframes: HashMap<String, Vec<(f32, Vec<Declaration>)>>,
    /// The cascade root's computed font size, recorded when the root element
    /// is computed; 0 until then. `rem` resolves against it (CSS Values and
    /// Units Level 3 section 5.1.1).
    root_font_size_px: std::cell::Cell<i32>,
}

impl StyleComputer {
    /// Whether any stylesheet declared @keyframes: CSS animations are
    /// possible on this page, so screenshot capture should wait out the
    /// --wait-ms deadline instead of freezing phase ≈ 0.
    /// css-counter-styles-3: the @counter-style lookup by name.
    pub fn counter_style(&self, name: &str) -> Option<crate::css::CounterStyleRule> {
        self.stylesheets
            .iter()
            .find_map(|sheet| {
                sheet
                    .counter_styles
                    .iter()
                    .find(|style| style.name == name)
                    .cloned()
            })
    }

    pub fn has_keyframes(&self) -> bool {
        !self.keyframes.is_empty()
    }

    pub fn empty() -> StyleComputer {
        StyleComputer {
            stylesheets: Vec::new(),
            rules: Vec::new(),
            index: SelectorIndex::default(),
            keyframes: HashMap::new(),
            root_font_size_px: std::cell::Cell::new(0),
        }
    }

    pub fn from_css(css_source: &str) -> StyleComputer {
        let sheet = Arc::new(Stylesheet::parse(css_source));
        StyleComputer::from_stylesheets(vec![sheet])
    }

    pub fn from_stylesheets(stylesheets: Vec<Arc<Stylesheet>>) -> StyleComputer {
        let (rules, index) = build_rule_index(&stylesheets);
        if std::env::var_os("OAB_SEL_DIAG").is_some() {
            eprintln!(
                "[idxdiag] sheets={} rules={}",
                stylesheets.len(),
                rules.len()
            );
        }
        let mut keyframes = HashMap::new();
        for sheet in &stylesheets {
            for kf in &sheet.keyframes {
                keyframes.insert(kf.name.to_ascii_lowercase(), kf.stops.clone());
            }
        }
        StyleComputer {
            stylesheets,
            rules,
            index,
            keyframes,
            root_font_size_px: std::cell::Cell::new(0),
        }
    }

    pub fn from_document(document: &Document) -> StyleComputer {
        let mut css_source = String::new();
        collect_style_text(&document.root, &mut css_source);
        StyleComputer::from_css(&css_source)
    }

    pub fn compute_style(
        &self,
        element: &Element,
        parent: &ComputedStyle,
        ancestors: &[&Element],
    ) -> ComputedStyle {
        self.compute_style_impl(element, parent, ancestors, None)
    }

    pub fn compute_style_in_viewport(
        &self,
        element: &Element,
        parent: &ComputedStyle,
        ancestors: &[&Element],
        viewport_width_px: i32,
        viewport_height_px: i32,
    ) -> ComputedStyle {
        self.compute_style_impl(
            element,
            parent,
            ancestors,
            Some((viewport_width_px.max(0), viewport_height_px.max(0))),
        )
    }

    fn compute_style_impl(
        &self,
        element: &Element,
        parent: &ComputedStyle,
        ancestors: &[&Element],
        viewport: Option<(i32, i32)>,
    ) -> ComputedStyle {
        let display = default_display_for_element(element);
        let style = ComputedStyle::inherit_from(parent, display);
        let root_font_size_px = match self.root_font_size_px.get() {
            0 => 16,
            size => size,
        };
        let mut builder = StyleBuilder::new(style, parent.float, viewport, root_font_size_px);
        builder.set_parent_border_colors(parent);

        // The hint pass needs the parent's tag for the rules that depend on
        // it (e.g. `rp` inside `ruby` represents nothing).
        let parent_tag = ancestors.last().map(|el| el.name.as_str());
        builder.apply_presentational_hints(element, parent_tag);

        let matched = self.match_rules(element, ancestors, viewport);
        if std::env::var_os("OAB_SEL_DIAG").is_some() && element.name == "p" {
            let anc_names: Vec<String> =
                ancestors.iter().map(|a| a.name.clone()).collect();
            let sel_desc: Vec<String> = matched
                .iter()
                .map(|m| {
                    m.rule
                        .selectors
                        .first()
                        .map(|sel| {
                            let names: Vec<String> = sel
                                .parts
                                .iter()
                                .map(|part| {
                                    part.tag.clone().unwrap_or_else(|| {
                                        part.id.clone().unwrap_or_else(|| {
                                            part.classes.first().cloned().unwrap_or_default()
                                        })
                                    })
                                })
                                .collect();
                            names.join(">")
                        })
                        .unwrap_or_default()
                })
                .collect();
            eprintln!(
                "[matchdiag] p matched={} anc=[{}] rules=[{}]",
                matched.len(),
                anc_names.join(","),
                sel_desc.join(" | ")
            );
        }
        if std::env::var_os("OAB_SEL_DIAG").is_some() && element.name == "div" {
            for m in &matched {
                let sel = m
                    .rule
                    .selectors
                    .first()
                    .map(|s| s.parts.iter().map(|p| p.tag.clone().unwrap_or_else(|| p.classes.first().cloned().unwrap_or_default())).collect::<Vec<_>>().join(">"))
                    .unwrap_or_default();
                eprintln!(
                    "[cascdiag] el=div sel={} spec=({},{},{}) order={}",
                    sel,
                    m.specificity.ids,
                    m.specificity.classes,
                    m.specificity.tags,
                    m.order
                );
            }
        }
        builder.apply_matched_custom_properties(&matched);
        builder.apply_inline_style_custom_properties(element);
        builder.finalize_custom_properties();
        builder.apply_matched_styles(&matched);
        builder.apply_inline_style(element);

        let mut style = builder.finish();
        // css-display-3 section 2.7 (computed-value fixup): an absolutely
        // positioned or floated box blockifies its display type.
        if style.float != crate::style::Float::None
            || matches!(
                style.position,
                crate::style::Position::Absolute | crate::style::Position::Fixed
            )
        {
            style.display = match style.display {
                Display::Inline | Display::InlineBlock => Display::Block,
                other => other,
            };
        }
        // The cascade root's computed font size is the `rem` basis for every
        // other element.
        if ancestors.is_empty() {
            self.root_font_size_px.set(style.font_size_px);
        }
        if let Some(raw) = style.animation_raw.take() {
            style.animation = self.resolve_animation(&raw, viewport);
            // The longhand pauses independently of the shorthand: a class
            // rule usually carries only `animation-play-state: paused`.
            if style.animation_play_state_paused {
                if let Some(anim) = &mut style.animation {
                    anim.paused = true;
                }
            }
        }
        style
    }

    /// Resolves an `animation` shorthand against the stylesheet's @keyframes
    /// into transform-only stops. Stops without a transform are skipped; the
    /// paint pass interpolates between the remaining ones.
    fn resolve_animation(
        &self,
        raw: &RawAnimation,
        viewport: Option<(i32, i32)>,
    ) -> Option<CssAnimation> {
        let stops = self.keyframes.get(&raw.name.to_ascii_lowercase())?;
        let mut frames: Vec<(f32, Vec<TransformFn>)> = Vec::new();
        let mut animates_left = false;
        let mut animates_top = false;
        let (vw, vh) = viewport.unwrap_or((0, 0));
        for (percent, declarations) in stops {
            let mut fns: Vec<TransformFn> = Vec::new();
            for decl in declarations {
                match decl.name.as_str() {
                    "transform" => {
                        if let Some(parsed) =
                            super::declarations::parse_css_transform_with_viewport(&decl.value, viewport)
                        {
                            fns.extend(parsed);
                        }
                    }
                    // `left`/`top` keyframes animate the box position. The
                    // static left/top already anchors the box, so the frame's
                    // value converts to an equivalent translate: percentages
                    // resolve against the containing block (the viewport here),
                    // exactly as the layout's own left/top resolution does —
                    // never against the element's own size.
                    "left" | "top" => {
                        if decl.name == "left" {
                            animates_left = true;
                        } else {
                            animates_top = true;
                        }
                        if let Some(px) = super::parse::parse_css_position_length_px(
                            &decl.value,
                            Some(vw),
                            Some(vh),
                        ) {
                            fns.push(if decl.name == "left" {
                                TransformFn::Translate {
                                    x: px as f32,
                                    y: 0.0,
                                    x_percent: false,
                                    y_percent: false,
                                }
                            } else {
                                TransformFn::Translate {
                                    x: 0.0,
                                    y: px as f32,
                                    x_percent: false,
                                    y_percent: false,
                                }
                            });
                        }
                    }
                    _ => {}
                }
            }
            if !fns.is_empty() {
                frames.push((*percent, fns));
            }
        }
        // A single-stop `@keyframes x { to { transform: ... } }` is valid
        // CSS: the implicit 0% stop is the element's basic value (identity
        // for transform), which `neutralized_from` already models as an
        // empty list. Rejecting it dropped the animation entirely — a
        // `to`-only wheel/spin rule never moved.
        if frames.len() == 1 {
            frames.push((0.0, Vec::new()));
        }
        if frames.len() < 2 {
            return None;
        }
        frames.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Some(CssAnimation {
            frames,
            duration_s: raw.duration_s,
            delay_s: raw.delay_s,
            timing: raw.timing.clone(),
            animates_left,
            animates_top,
            paused: raw.paused,
            timeline: raw.timeline,
        })
    }

    fn match_rules<'a>(
        &'a self,
        element: &Element,
        ancestors: &[&Element],
        viewport: Option<(i32, i32)>,
    ) -> Vec<MatchedRule<'a>> {
        let mut seen = HashSet::<usize>::new();
        let mut matched = Vec::<MatchedRule<'a>>::new();
        let viewport = viewport.map(|(width_px, height_px)| Viewport {
            width_px,
            height_px,
        });

        let mut consider = |rule_id: usize| {
            if !seen.insert(rule_id) {
                return;
            }
            let Some(rule_ref) = self.rules.get(rule_id) else {
                return;
            };
            let Some(sheet) = self.stylesheets.get(rule_ref.sheet_index) else {
                return;
            };
            let Some(rule) = sheet.rules.get(rule_ref.rule_index) else {
                return;
            };
            if let Some(media) = rule.media.as_deref() {
                let Some(viewport) = viewport else {
                    return;
                };
                if !crate::css_media::media_query_matches(media, viewport) {
                    return;
                }
            }
            let Some((specificity, _)) = super::selectors::match_rule(rule, element, ancestors)
            else {
                return;
            };
            matched.push(MatchedRule {
                rule,
                specificity,
                order: rule_ref.order,
                layer_rank: rule_ref.layer_rank,
            });
        };

        for &rule_id in &self.index.universal {
            consider(rule_id);
        }

        if let Some(id) = element.attributes.id.as_deref() {
            if let Some(rule_ids) = self.index.by_id.get(id) {
                for &rule_id in rule_ids {
                    consider(rule_id);
                }
            }
        }

        for class in &element.attributes.classes {
            if let Some(rule_ids) = self.index.by_class.get(class) {
                for &rule_id in rule_ids {
                    consider(rule_id);
                }
            }
        }

        if let Some(rule_ids) = self.index.by_tag.get(element.name.as_str()) {
            for &rule_id in rule_ids {
                consider(rule_id);
            }
        }

        // Synthetic pseudo-element nodes carry no ids/classes/tags of their
        // own: the rules that style them are indexed under the identifiers
        // of the ORIGIN element and its ANCESTORS (the rule's compound
        // chain may reference any of them — the acid2's
        // `.nose div:hover :before` is indexed under the "nose" class,
        // three compounds up the chain).
        if element.attributes.get("__pseudo").is_some() {
            for origin_like in ancestors.iter().rev() {
                if let Some(id) = origin_like.attributes.id.as_deref() {
                    if let Some(rule_ids) = self.index.by_id.get(id) {
                        for &rule_id in rule_ids {
                            consider(rule_id);
                        }
                    }
                }
                for class in &origin_like.attributes.classes {
                    if let Some(rule_ids) = self.index.by_class.get(class) {
                        for &rule_id in rule_ids {
                            consider(rule_id);
                        }
                    }
                }
                if let Some(rule_ids) = self.index.by_tag.get(origin_like.name.as_str()) {
                    for &rule_id in rule_ids {
                        consider(rule_id);
                    }
                }
            }
        }

        // css-cascade-4 section 6.4: same-origin normal declarations
        // compete by SPECIFICITY first, then by document order — the
        // engine previously sorted by (layer, order) only, so a later
        // stylesheet rule with a LOWER specificity overwrote a
        // higher-specificity one (the acid2's `.nose div:hover :before`
        // was clobbered by the later base rule).
        matched.sort_by(|a, b| {
            a.layer_rank
                .cmp(&b.layer_rank)
                .then(a.specificity.ids.cmp(&b.specificity.ids))
                .then(a.specificity.classes.cmp(&b.specificity.classes))
                .then(a.specificity.tags.cmp(&b.specificity.tags))
                .then(a.order.cmp(&b.order))
        });
        matched
    }

    /// Expands `::before` / `::after` rules into synthetic child elements so
    /// the normal style/layout/paint pipeline renders them. Idempotent: an
    /// origin that already carries the matching synthetic child is skipped.
    pub fn expand_pseudo_elements(&self, document: &mut Document) {
        let mut pseudo_rules: Vec<PseudoRule> = Vec::new();
        for sheet in &self.stylesheets {
            for rule in &sheet.rules {
                for selector in &rule.selectors {
                    if selector.parts.is_empty() {
                        continue;
                    }
                    // css-content-3: the pseudo-element of a compound
                    // selector - the right-most compound carries the
                    // ::before/::after; the full selector (the combinator
                    // chain) is matched against the tree with ancestors.
                    let last = selector.parts.len() - 1;
                    let Some(pe) = selector.parts[last].pseudo_element else {
                        continue;
                    };
                    let style = rule
                        .declarations
                        .iter()
                        .map(|d| format!("{}: {};", d.name, d.value))
                        .collect::<String>();
                    let content = rule
                        .declarations
                        .iter()
                        .rev()
                        .find(|d| d.name == "content")
                        .and_then(|d| parse_content_value(&d.value));
                    pseudo_rules.push(PseudoRule {
                        pe,
                        selector: selector.clone(),
                        style,
                        content,
                    });
                }
            }
        }
        if pseudo_rules.is_empty() {
            return;
        }
        // Two phases: the immutable match walk collects the pseudo insertions
// (path-qualified); the mutable apply walk inserts them (the deepest
// first so earlier insertions never shift pending paths).
let mut found: Vec<(Vec<usize>, PseudoElement, String, Option<String>)> = Vec::new();
collect_pseudo_matches(&document.root, &pseudo_rules, &mut Vec::new(), &mut Vec::new(), &mut found);
apply_pseudo_matches(&mut document.root, &mut Vec::new(), &found);
    }
}

struct PseudoRule {
    pe: PseudoElement,
    selector: crate::css::Selector,
    style: String,
    content: Option<String>,
}


/// The cascade's rule identity: which stylesheet holds the rule, which
/// rule within it, the document order (the cascade tie-break) and the
/// cascade layer rank.
pub(super) struct RuleRef {
    pub sheet_index: usize,
    pub rule_index: usize,
    pub order: u32,
    pub layer_rank: u32,
}

/// The selector index: the right-most compound's identifiers map to the
/// rule ids; the universal bucket collects the rules whose last compound
/// carries no tag/id/class (e.g. `*`, `:root`).
#[derive(Default)]
pub(super) struct SelectorIndex {
    universal: Vec<usize>,
    by_id: HashMap<String, Vec<usize>>,
    by_class: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, Vec<usize>>,
}

/// Indexes every stylesheet rule by the right-most compound's identifiers
/// so `match_rules` only considers selectors that can possibly match.
fn build_rule_index(
    stylesheets: &[Arc<Stylesheet>],
) -> (Vec<RuleRef>, SelectorIndex) {
    let mut rules: Vec<RuleRef> = Vec::new();
    let mut index = SelectorIndex::default();
    let mut order = 0u32;
    for (sheet_index, sheet) in stylesheets.iter().enumerate() {
        for (rule_index, rule) in sheet.rules.iter().enumerate() {
            let rule_id = rules.len();
            rules.push(RuleRef {
                sheet_index,
                rule_index,
                order,
                layer_rank: 0,
            });
            order += 1;
            for selector in &rule.selectors {
                let Some(last) = selector.parts.last() else {
                    continue;
                };
                let keyed = last.tag.is_some()
                    || last.id.is_some()
                    || !last.classes.is_empty();
                if !keyed {
                    index.universal.push(rule_id);
                    continue;
                }
                if let Some(tag) = &last.tag {
                    index
                        .by_tag
                        .entry(tag.to_ascii_lowercase())
                        .or_default()
                        .push(rule_id);
                }
                if let Some(id) = &last.id {
                    index.by_id.entry(id.clone()).or_default().push(rule_id);
                }
                for class in &last.classes {
                    index
                        .by_class
                        .entry(class.clone())
                        .or_default()
                        .push(rule_id);
                }
            }
        }
    }
    (rules, index)
}

/// Collects the text of every `<style>` element in document order (the
/// inline stylesheets concatenate before the cascade).
fn collect_style_text(element: &Element, out: &mut String) {
    if element.name == "style" {
        for child in &element.children {
            if let Node::Text(text) = child {
                out.push_str(text);
                out.push('\n');
            }
        }
    }
    for child in &element.children {
        if let Node::Element(el) = child {
            collect_style_text(el, out);
        }
    }
}

/// The UA display defaults (css2.1 appendix D): the head and the
/// non-rendered elements are none; the phrasing elements are inline;
/// the list items are list-item; everything else is block.
fn default_display_for_element(element: &Element) -> Display {
    match element.name.as_str() {
        "head" | "script" | "style" | "meta" | "link" | "title" | "noscript"
        | "template" | "datalist" => Display::None,
        "a" | "abbr" | "b" | "bdi" | "bdo" | "br" | "cite" | "code" | "data"
        | "dfn" | "em" | "i" | "img" | "kbd" | "label" | "mark" | "q" | "s"
        | "samp" | "small" | "span" | "strong" | "sub" | "sup" | "time"
        | "u" | "var" | "wbr" | "button" | "input" | "select" | "textarea"
        | "canvas" | "picture" | "source" | "track" | "audio" | "video"
        | "iframe" | "object" | "embed" => Display::Inline,
        "li" => Display::ListItem,
        // css2.1 appendix D: the table model defaults (the display:table
        // root fixes restored the engine's table generation).
        "table" => Display::Table,
        "tr" => Display::TableRow,
        "td" | "th" => Display::TableCell,
        "tbody" | "thead" | "tfoot" => Display::TableRow,
        _ => Display::Block,
    }
}

/// `content` accepts quoted strings (concatenated, with \n/\t/\" escapes)
/// or `none`/`normal`. Other forms (attr(), counters) yield no box.
fn parse_content_value(value: &str) -> Option<String> {
    let v = value.trim();
    if v.is_empty() || v == "none" || v == "normal" {
        return None;
    }
    // css2.1 section 12.3: the quote keywords encode to the sentinel
    // markers (\u{1}OQ\u{1} ...), which inline.rs resolves against the
    // element's quotes pairs and the running quote depth.
    match v {
        "open-quote" => return Some("\u{1}OQ\u{1}".to_string()),
        "close-quote" => return Some("\u{1}CQ\u{1}".to_string()),
        "no-open-quote" => return Some("\u{1}NO\u{1}".to_string()),
        "no-close-quote" => return Some("\u{1}NC\u{1}".to_string()),
        _ => {}
    }
    let bytes = v.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    let mut any_string = false;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c == '"' || c == '\'' {
            // css-syntax-3: shared reader decodes escapes (including hex).
            if let Some((decoded, next)) = super::parse::read_css_string(v, i) {
                out.push_str(&decoded);
                i = next;
                any_string = true;
            } else {
                break;
            }
        } else if c.is_whitespace() {
            i += 1;
        } else {
            // attr()/counter() and friends: no box is generated.
            break;
        }
    }
    if any_string {
        Some(out)
    } else {
        None
    }
}

fn collect_pseudo_matches<'a>(
    element: &'a Element,
    rules: &[PseudoRule],
    ancestors: &mut Vec<&'a Element>,
    path: &mut Vec<usize>,
    found: &mut Vec<(Vec<usize>, PseudoElement, String, Option<String>)>,
) {
    for rule in rules {
        // The pseudo-element rule targets the ORIGIN element's generated
        // box: selector_matches rejects the pseudo-element compounds for
        // elements (they style only the synthetic node), so the collect
        // strips the pseudo-element marker and matches the origin.
        let mut sel = rule.selector.clone();
        if let Some(last) = sel.parts.last_mut() {
            last.pseudo_element = None;
        }
        if !super::selectors::selector_matches(&sel, element, ancestors) {
            continue;
        }
        // Rules without a content declaration (the acid2's hover rule
        // `.nose div:hover :before { border-bottom-color: inherit }`)
        // still restyle the EXISTING synthetic box when their selector
        // matches — only the INSERTION needs the content text.
        found.push((
            path.clone(),
            rule.pe,
            rule.style.clone(),
            rule.content.clone(),
        ));
    }
    ancestors.push(element);
    for (ci, child) in element.children.iter().enumerate() {
        if let Node::Element(el) = child {
            path.push(ci);
            collect_pseudo_matches(el, rules, ancestors, path, found);
            path.pop();
        }
    }
    ancestors.pop();
}

fn apply_pseudo_matches(
    element: &mut Element,
    path: &mut Vec<usize>,
    found: &[(Vec<usize>, PseudoElement, String, Option<String>)],
) {
    // The deepest paths first: the parent-level insertions never shift
    // an already-applied child path.
    let max_depth = found.iter().map(|(p, _, _, _)| p.len()).max().unwrap_or(0);
    if path.len() < max_depth {
        for (ci, child) in element.children.iter_mut().enumerate() {
            if let Node::Element(el) = child {
                path.push(ci);
                apply_pseudo_matches(el, path, found);
                path.pop();
            }
        }
    }
    // The found rules combine per marker at this path (the cascade: the
    // later declarations win). The :hover-dependent rules match/unmatch as
    // the hover chain changes, so the synthetic's style attribute is
    // RE-CONSTRUCTED on every expansion pass (the acid2's nose hover:
    // `.nose div:hover :before { border-bottom-color: inherit }` joins the
    // base declarations only while the parent is hovered).
    let mut combined: Vec<(&str, String)> = Vec::new();
    for (p, pe, style, _content) in found.iter() {
        if p.len() != path.len() || p[..path.len()] != path[..] {
            continue;
        }

        let marker = match pe {
            PseudoElement::Before => "before",
            PseudoElement::After => "after",
        };
        if let Some(entry) = combined.iter_mut().find(|(m, _)| *m == marker) {
            entry.1.push(' ');
            entry.1.push_str(style);
        } else {
            combined.push((marker, style.clone()));
        }
    }
    // The synthetic pseudo-element's style comes from the CASCADE (the
    // origin's `.x y:before` rules match the synthetic node through the
    // pseudo-element matching path), never from an inline style
    // attribute — an inline attribute would outrank the hover rule and
    // freeze the base colors (the acid2's nose hover must turn blue).
    for (marker, _style) in &combined {
        if element.children.iter().any(|ch| {
            matches!(ch, Node::Element(e) if e.name == "__pseudo"
                && e.attributes.get("__pseudo") == Some(marker.as_ref()))
        }) {
            continue;
        }
        // The content lookup must skip the content-less entries: the
        // acid2's hover rule (`.nose div:hover :before`, no content)
        // matches the same origin BEFORE the base rule in the stylesheet
        // order, and a first-match lookup would shadow the base rule's
        // content:'' and skip the insertion entirely.
        let content = found
            .iter()
            .find(|(p, pe, _, c)| {
                p.len() == path.len()
                    && p[..path.len()] == path[..]
                    && match pe {
                        PseudoElement::Before => *marker == "before",
                        PseudoElement::After => *marker == "after",
                    }
                    && c.is_some()
            })
            .and_then(|(_, _, _, c)| c.clone());
        // A pseudo rule without any content declaration generates no box.
        let Some(content) = content else {
            continue;
        };
        let mut pseudo = Element {
            name: "__pseudo".to_owned(),
            attributes: Default::default(),
            children: vec![Node::Text(content)],
        };
        pseudo
            .attributes
            .insert("__pseudo".to_owned(), marker.to_string());
        let node = Node::Element(pseudo);
        if std::env::var("OAB_TRACE").is_ok() {
            eprintln!("[pseudo] {}::{} inserted", element.name, marker);
        }
        if *marker == "before" {
            element.children.insert(0, node);
        } else {
            element.children.push(node);
        }
    }
}
