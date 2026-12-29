mod background;
pub(crate) use background::corner_gradient_angle;
pub use background::{RadialExtent, RadialSize};
pub use crate::render::TextDecorStyle;

/// The snap alignment edge (css-scroll-snap-1 section 6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollSnapAlign {
    /// The item's start edge aligns with the scrollport's start.
    Start,
    /// The item's center aligns with the scrollport's center.
    Center,
    /// The item's end edge aligns with the scrollport's end.
    End,
}

impl ScrollSnapAlign {
    fn from_name(name: &str) -> ScrollSnapAlign {
        match name {
            "center" => ScrollSnapAlign::Center,
            "end" => ScrollSnapAlign::End,
            _ => ScrollSnapAlign::Start,
        }
    }
}

/// A grid track size (css-grid-1 section 7.2): a fixed px, the content
/// maximum (auto), or a flexible fraction.
#[derive(Clone, Copy, Debug, PartialEq)]

pub enum GridTrack {
    Px(f32),
    Auto,
    Fr(f32),
    /// css-grid-1 section 7.2.3.2: repeat(auto-fit | auto-fill, ...).
    /// The track count depends on the container width, so the layout expands
    /// it at layout time; min_px is the minmax floor, max_px/fr the ceiling.
    AutoRepeat {
        fit: bool,
        min_px: f32,
        max_px: Option<f32>,
        fr: f32,
    },
    /// css-grid-2 section 9: a subgridded track list defers its track
    /// sizing to the parent grid. The engine renders it as auto tracks
    /// (the spec's fallback for UAs without full subgrid layout).
    Subgrid,
}

/// Renders `value` per the counter style name (css-counter-styles-3
/// section 3: the built-in decimal/lower-alpha/upper-alpha/roman forms;
/// custom styles fall back to their system).
/// css-counter-styles-3: renders the value per a custom @counter-style's
/// system and symbols (the subset: symbolic, numeric, alphabetic).
/// css-conditional-3: the engine's declaration table (the @supports leaf
/// test and the CSS.supports() property lookup both read this list).
pub const KNOWN_PROPERTIES: &[&str] = &[
    "display", "position", "float", "clear", "clip", "visibility", "opacity",
    "unicode-bidi",
    "z-index",
    "overflow", "color", "background-color", "background-image",
    "background-repeat", "background-size", "background-position", "border",
    "border-width", "border-color", "border-style", "border-radius",
    "border-collapse", "margin", "margin-top", "margin-right",
    "margin-bottom", "margin-left", "padding", "padding-top",
    "padding-right", "padding-bottom", "padding-left", "width", "height",
    "min-width", "min-height", "max-width", "max-height", "font-family",
    "font-size", "font-weight", "font-style", "font-stretch", "line-height",
    "letter-spacing", "text-align", "text-decoration",
    "text-decoration-line", "text-decoration-color", "text-decoration-style",
    "text-indent", "text-transform", "text-overflow", "white-space",
    "word-break", "overflow-wrap", "vertical-align", "flex", "flex-grow",
    "flex-shrink", "flex-basis", "flex-direction", "flex-wrap",
    "justify-content", "align-items", "align-self", "align-content",
    "justify-items", "justify-self", "place-items", "place-content",
    "place-self", "gap", "row-gap", "grid-template-columns",
    "grid-template-rows", "grid-column", "grid-row", "column-count",
    "column-width", "column-gap", "list-style", "list-style-type",
    "list-style-position", "list-style-image", "box-sizing", "transform",
    "transform-origin", "transition", "transition-property",
    "transition-duration", "animation", "animation-name",
    "animation-duration", "will-change", "content", "counter-reset",
    "counter-increment", "outline", "outline-width", "outline-color",
    "outline-style", "contain", "scroll-snap-align", "scrollbar-width",
    "scrollbar-color", "clip-path", "filter", "object-fit", "inset", "top",
    "right", "bottom", "left",
];

/// css-conditional-3: whether the engine's declaration table handles a
/// property (the @supports leaf test).
pub fn is_known_property(name: &str) -> bool {
    KNOWN_PROPERTIES.contains(&name)
}

pub fn render_custom_counter(
    value: i32,
    system: &str,
    symbols: &[String],
) -> String {
    if value <= 0 || symbols.is_empty() {
        return value.to_string();
    }
    match system {
        // symbolic: the symbol repeated value times.
        "symbolic" => {
            let sym = &symbols[((value - 1) as usize) % symbols.len()];
            sym.repeat(value as usize)
        }
        // numeric: the base-len positional digits (the last symbol = 0).
        "numeric" => {
            let base = symbols.len();
            let mut digits: Vec<usize> = Vec::new();
            let mut v = value as usize;
            while v > 0 {
                digits.push(v % base);
                v /= base;
            }
            digits
                .iter()
                .rev()
                .map(|&d| symbols[d % symbols.len()].clone())
                .collect()
        }
        // cyclic: the symbols cycle (value-1 % len); the negative wrap
        // uses the additive fallback — the engine renders the cycle.
        "cyclic" => {
            symbols[((value - 1) as usize) % symbols.len()].clone()
        }
        // fixed: the first len values render from the symbols; the rest
        // fall back to decimal.
        "fixed" => {
            if (value as usize) <= symbols.len() {
                symbols[value as usize - 1].clone()
            } else {
                value.to_string()
            }
        }
        // additive: the descending place-value sums (the roman pattern).
        "additive" => {
            if symbols.len() < 2 {
                value.to_string()
            } else {
                let mut out = String::new();
                let mut v = value as usize;
                // The pairs walk the symbols big-endian; each place takes
                // the largest count that fits (the roman model).
                let base = symbols.len();
                let mut place = base - 1;
                while v > 0 && place > 0 {
                    let unit = 1usize << place.saturating_sub(1);
                    let count = v / unit;
                    if count > 0 {
                        let sym = &symbols[place.saturating_sub(1)];
                        for _ in 0..count.min(3) {
                            out.push_str(sym);
                        }
                        v -= count.min(3) * unit;
                    }
                    place -= 1;
                }
                if v > 0 {
                    value.to_string()
                } else {
                    out
                }
            }
        }
        // alphabetic: the 1-based base conversion (no zero digit).
        "alphabetic" => {
            let base = symbols.len();
            let mut out = String::new();
            let mut v = value as usize;
            while v > 0 {
                let rem = (v - 1) % base;
                out = symbols[rem].clone() + &out;
                v = (v - 1) / base;
            }
            out
        }
        _ => render_counter_value(value, system),
    }
}

pub fn render_counter_value(value: i32, style_name: &str) -> String {
    if value <= 0 {
        return value.to_string();
    }
    match style_name {
        "lower-alpha" | "lower-latin" => {
            let mut out = String::new();
            let mut v = value;
            while v > 0 {
                let rem = (v - 1) % 26;
                out.insert(0, (b'a' + rem as u8) as char);
                v = (v - 1) / 26;
            }
            out
        }
        "upper-alpha" | "upper-latin" => {
            let mut out = String::new();
            let mut v = value;
            while v > 0 {
                let rem = (v - 1) % 26;
                out.insert(0, (b'A' + rem as u8) as char);
                v = (v - 1) / 26;
            }
            out
        }
        "lower-roman" => {
            const TABLE: &[(&str, i32)] = &[
                ("m", 1000), ("cm", 900), ("d", 500), ("cd", 400), ("c", 100),
                ("xc", 90), ("l", 50), ("xl", 40), ("x", 10), ("ix", 9),
                ("v", 5), ("iv", 4), ("i", 1),
            ];
            let mut out = String::new();
            let mut v = value;
            for (sym, val) in TABLE {
                while v >= *val {
                    out.push_str(sym);
                    v -= val;
                }
            }
            out
        }
        "upper-roman" => render_counter_value(value, "lower-roman").to_uppercase(),
        // decimal (the default) and any unknown style.
        _ => value.to_string(),
    }
}

/// The wrapped-lines cross distribution (css-flexbox-1, the align-content
/// property).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlexAlignContent {
    /// Pack the lines at the cross start (the default; the current
    /// behavior).
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    /// css-align-3: stretch — the lines grow to fill the free cross space
    /// (the Start-like approximation; the per-line growth is the follow-up).
    Stretch,
}

/// The box edges for background-clip/origin (css-backgrounds-3 sections
/// 2.7/2.8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundBox {
    /// The border box (the clip default).
    #[default]
    BorderBox,
    /// The padding box (the origin default).
    PaddingBox,
    /// The content box.
    ContentBox,
}

/// The background-size values (css-backgrounds-3 section 2.9).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BackgroundSize {
    /// The image's natural size (the default).
    #[default]
    Auto,
    /// Scale to cover the box (preserving the ratio).
    Cover,
    /// Scale to fit inside the box (preserving the ratio).
    Contain,
    /// Explicit (width, height) in px; a negative value is invalid.
    Explicit(f32, f32),
    /// Percentages of the background positioning area (section 2.9).
    Percent(f32, f32),
}

/// The outline patterns (css-ui-3 section 4.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutlineStyle {
    /// No outline (the default).
    #[default]
    None_,
    /// A solid stroke.
    Solid,
    /// A dashed stroke (painted as solid; the pattern records intent).
    Dashed,
    /// A dotted stroke (painted as solid).
    Dotted,
}

/// css-writing-modes-3 / css-logical: the text's inline direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

/// css-writing-modes-3 section 2.2: the unicode-bidi embedding modes.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum UnicodeBidi {
    #[default]
    Normal,
    Embed,
    Isolate,
    BidiOverride,
    IsolateOverride,
    Plaintext,
}

/// css-writing-modes-3 section 3.2: the block flow direction.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum WritingMode {
    #[default]
    HorizontalTb,
    VerticalRl,
    VerticalLr,
    /// css-writing-modes-4 section 3.1: the sideways line directions —
    /// sideways-rl lays lines top-to-bottom with glyphs rotated 90°
    /// clockwise, sideways-lr bottom-to-top counter-clockwise.
    SidewaysRl,
    SidewaysLr,
}

/// css-writing-modes-3 section 5.1: the glyph orientation in vertical modes.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum TextOrientation {
    #[default]
    Mixed,
    Upright,
    Sideways,
}

/// css-writing-modes-3 section 9.1: horizontal-in-vertical composition.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum TextCombineUpright {
    #[default]
    None,
    All,
}

/// css-ui-3 section 5.2: the overflow rendering at the line end edge.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum TextOverflow {
    #[default]
    Clip,
    Ellipsis,
}

/// css-text-decor-3 section 2.5: the underline position keywords.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum UnderlinePosition {
    #[default]
    Auto,
    FromFont,
    Under,
    UnderLeft,
    UnderRight,
    Left,
    Right,
}

/// The list marker kinds (css-lists-3 section 3.4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ListStyleType {
    /// A filled bullet (the ul default).
    #[default]
    Disc,
    /// A hollow bullet.
    Circle,
    /// A filled square.
    Square,
    /// A numbered marker (1., 2., ...).
    Decimal,
    /// css-counter-styles-3 section 3: the built-in alphabetic/roman forms.
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,

    /// No marker.
    None_,
    /// css-counter-styles-3 section 6: a custom @counter-style name; the
    /// marker renders per the registry's system/symbols.
    Named(String),
}

/// The marker position (css-lists-3 section 3.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListStylePosition {
    /// Outside the content box (the default).
    #[default]
    Outside,
    /// Inside, as the first inline content.
    Inside,
}

/// The font-style values (css-fonts-3 section 3.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// The word-break modes (css-text-3 section 5.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WordBreak {
    /// Break at the customary points (the default).
    #[default]
    Normal,
    /// Break between any two letters.
    BreakAll,
    /// Suppress breaks within words (CJK stays whole; no effect on this
    /// engine's space-only breaking for Latin text).
    KeepAll,
}

/// css-text-3 section 5.3: the line breaking strictness. `Anywhere` allows
/// a soft wrap between every typographic character unit (the spaces still
/// follow the white-space rules).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineBreakStyle {
    #[default]
    Auto,
    Loose,
    Normal,
    Strict,
    Anywhere,
}

/// The overflow-wrap modes (css-text-3 section 5.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverflowWrap {
    /// Break only at allowed points (the default).
    #[default]
    Normal,
    /// Break an overflowing unbreakable string at an arbitrary point.
    BreakWord,
    /// As break-word, and the break opportunities count toward min-content.
    Anywhere,
}

/// The background-repeat modes (css-backgrounds-3; the css-images-3 url()
/// background tiles per this mode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundRepeat {
    /// Tile both axes (the CSS default).
    #[default]
    Repeat,
    NoRepeat,
    RepeatX,
    RepeatY,
}

/// css-backgrounds-3 section 5: the border image state (the source URL +
/// the slice/width/outset edges + the tiling). Gradient sources are the
/// recorded follow-up (the slice rasterization lives in the paint pass).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BorderImageState {
    /// The resolved source URL (the resource loader resolves it).
    pub source_url: Option<String>,
    /// slice: top/right/bottom/left as PIXELS (numbers x the image size
    /// handled at parse via percentages), plus the `fill` keyword.
    pub slice: (f32, f32, f32, f32, bool),
    /// The edge tiling: (horizontal, vertical).
    pub repeat: (BorderImageRepeat, BorderImageRepeat),
}

/// css-backgrounds-3 section 5.5: the border-image edge tiling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderImageRepeat {
    #[default]
    Stretch,
    Repeat,
    Round,
    Space,
}

/// css-backgrounds-3 section 2.5: the affixing mode (fixed = the
/// viewport-anchored painting is the recorded follow-up).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundAttachment {
    #[default]
    Scroll,
    Fixed,
    Local,
}

/// The keyword sizing values for the width axis (css-sizing-3 section 3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeKeyword {
    /// Fill the containing block (section 4.2).
    Stretch,
    /// The shrink-to-fit minimum (the widest unbreakable piece).
    MinContent,
    /// The fit-content maximum (the widest the content can be).
    MaxContent,
    /// min(max-content, max(min-content, stretch)).
    FitContent,
}

/// The object-fit property (css-images-3 section 4.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObjectFit {
    /// Stretch to the box (the default).
    #[default]
    Fill,
    /// Scale to fit inside, preserving the aspect ratio.
    Contain,
    /// Scale to cover, preserving the aspect ratio (crops).
    Cover,
    /// Natural size, centered.
    None_,
    /// min(none, contain).
    ScaleDown,
}
mod builder;
mod computer;
mod custom_properties;
mod declarations;
mod length;
mod parse;
mod selectors;

use crate::geom::{Color, Edges};
use std::borrow::Cow;

pub use background::{
    GradientDirection, GradientStop, GradientStopPos, LinearGradient, RadialGradient,
};
pub use computer::StyleComputer;
pub use custom_properties::CustomProperties;
pub use length::CssLength;
pub use parse::parse_css_color;
use builder::{CascadePriority, Cascaded, LetterSpacing, StyleBuilder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    Flex,
    Table,
    TableRow,
    TableCell,
    /// css-grid-1 section 3: a block-level grid container.
    Grid,
    /// css-display-3 section 2: an inline-level flex container (laid out
    /// as flex; the inline-level box).
    InlineFlex,
    /// `display: contents` (css-display-3 section 2.5): the element generates
    /// no box; its children participate in the parent's layout.
    Contents,
    /// css-display-3: `list-item` (the li default; the marker
    /// generation is the follow-up — renders as block for now).
    ListItem,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    /// css-position-3 section 6: scrolls with the flow until the sticky
    /// threshold, then pins within its container.
    Sticky,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
}

/// css2.1 section 9.5.2: the 'clear' property's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    None_,
    Left,
    Right,
    Both,
}

/// css-contain-2: content-visibility's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentVisibility {
    Visible,
    Hidden,
    Auto,
}

/// css-contain-3: container-type's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerType {
    /// The inline-size containment (the inline axis' query).
    InlineSize,
    /// The full size containment.
    Size,
}

/// css-multicol-1: column-fill's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnFill {
    Balance,
    Auto,
}

/// css-shapes-1: the supported basic shapes for shape-outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeOutside {
    /// inset(<length>): the wrap rect shrinks by this on each edge.
    Inset(i32),
    /// circle(<length>): the radius; the wrap area is the inscribed
    /// circle (per-y chord widths).
    Circle(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    SansSerif,
    Serif,
    Monospace,
    /// css-fonts-4: a named family passed through to the platform font
    /// system (the name is interned; the id resolves via
    /// font_family_name).
    Named(u32),
}

/// The intern table for the named font families (keeps FontFamily Copy).
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
static FONT_NAME_INTERN: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
static FONT_NAME_NEXT: AtomicU32 = AtomicU32::new(1);
static FONT_NAME_LIST: Mutex<Option<Vec<String>>> = Mutex::new(None);

pub fn intern_font_name(name: &str) -> u32 {
    let key = name.trim().to_string();
    let mut guard = FONT_NAME_INTERN.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some(id) = map.get(&key) {
        return *id;
    }
    let id = FONT_NAME_NEXT.fetch_add(1, Ordering::SeqCst);
    map.insert(key.clone(), id);
    let mut list = FONT_NAME_LIST.lock().unwrap();
    list.get_or_insert_with(Vec::new).push(key);
    id
}

pub fn font_family_name(id: u32) -> String {
    let list = FONT_NAME_LIST.lock().unwrap();
    list.as_ref()
        .and_then(|l| l.get(id.saturating_sub(1) as usize))
        .cloned()
        .unwrap_or_default()
}

/// The document language, used by the text backend to pick the font fallback
/// for scripts the primary family lacks. DirectWrite resolves a missing CJK
/// glyph differently for `en-us` and `zh-cn` (different fallback fonts with
/// different metrics), so a Chinese page rendered as `en-us` does not match
/// the browser reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextLocale {
    EnUs,
    ZhCn,
    JaJp,
    KoKr,
    DeDe,
    FrFr,
    Other,
}

impl TextLocale {
    /// The locale name the text backend is given.
    pub fn name(self) -> &'static str {
        match self {
            TextLocale::EnUs => "en-us",
            TextLocale::ZhCn => "zh-cn",
            TextLocale::JaJp => "ja-jp",
            TextLocale::KoKr => "ko-kr",
            TextLocale::DeDe => "de-de",
            TextLocale::FrFr => "fr-fr",
            TextLocale::Other => "en-us",
        }
    }

    /// Maps an HTML `lang` attribute (or BCP-47 tag) to a locale.
    pub fn from_lang(lang: &str) -> TextLocale {
        let tag = lang.trim().to_ascii_lowercase();
        let primary = tag.split(['-', '_']).next().unwrap_or("");
        match primary {
            "zh" => match tag.split('-').nth(1) {
                Some("tw") | Some("hk") | Some("hant") => TextLocale::Other,
                _ => TextLocale::ZhCn,
            },
            "ja" => TextLocale::JaJp,
            "ko" => TextLocale::KoKr,
            "de" => TextLocale::DeDe,
            "fr" => TextLocale::FrFr,
            _ => TextLocale::EnUs,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    /// css-text-3 section 2.1: capitalize (each word's first letter).
    Capitalize,
}

impl TextTransform {
    pub fn apply<'a>(self, input: &'a str) -> Cow<'a, str> {
        match self {
            TextTransform::None => Cow::Borrowed(input),
            TextTransform::Uppercase => Cow::Owned(input.chars().flat_map(|ch| ch.to_uppercase()).collect()),
            TextTransform::Lowercase => Cow::Owned(input.chars().flat_map(|ch| ch.to_lowercase()).collect()),
            TextTransform::Capitalize => {
                // css-text-3 section 2.1: each word's first letter uppercased
                // (the word boundary = the whitespace).
                let mut out = String::with_capacity(input.len());
                let mut at_word_start = true;
                for ch in input.chars() {
                    if ch.is_whitespace() {
                        at_word_start = true;
                        out.push(ch);
                    } else if at_word_start {
                        out.extend(ch.to_uppercase());
                        at_word_start = false;
                    } else {
                        out.push(ch);
                    }
                }
                Cow::Owned(out)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Px(i32),
    Number(f32),
}

impl LineHeight {
    pub fn resolve_px(self, font_size_px: i32) -> Option<i32> {
        let font_size_px = font_size_px.max(0);
        match self {
            LineHeight::Normal => None,
            LineHeight::Px(px) => Some(px.max(0)),
            LineHeight::Number(multiplier) => {
                let px = (multiplier * (font_size_px as f32)).round() as i32;
                Some(px.max(0))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    /// css-flexbox-1 section 5.1: the main axis runs right-to-left.
    RowReverse,
    Column,
    /// css-flexbox-1 section 5.1: the main axis runs bottom-to-top.
    ColumnReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    /// css-flexbox-1: wrap-reverse (the lines' cross reversal).
    WrapReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexJustifyContent {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexAlignItems {
    Start,
    Center,
    End,
    /// `align-items: stretch` / grid `justify-items` default: cross-axis
    /// children fill the line (a column child takes the container width,
    /// the block-flow look). Only reachable through an explicit declaration;
    /// the flex default stays Start so existing flex pages are unaffected.
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformFn {
    /// translate(x, y) / translateX / translateY: percentages resolve against
    /// the element's border box at layout time.
    Translate { x: f32, y: f32, x_percent: bool, y_percent: bool },
    Scale { x: f32, y: f32 },
    Rotate { radians: f32 },
    Matrix { a: f32, b: f32, c: f32, d: f32, e: f32, f: f32 },
}

/// The raw `animation` shorthand: the keyframes name plus timing, resolved
/// against the stylesheet's @keyframes by the style computer.
/// css-scroll-driven-1: the scroll-driven timeline's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollTimelineKind {
    /// The page's scroll progress drives the phase.
    Scroll,
    /// The element's viewport visibility drives the phase.
    View,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawAnimation {
    pub name: String,
    pub duration_s: f32,
    pub delay_s: f32,
    pub timing: TimingFunction,
    /// `animation-play-state: paused` — the shorthand and the longhand both
    /// land here (v1: any `paused` in a comma list pauses the animation).
    pub paused: bool,
    /// css-scroll-driven-1: the timeline kind (None = the clock;
    /// Scroll = the page scroll; View = the element's viewport visibility).
    pub timeline: Option<ScrollTimelineKind>,
}

/// One `box-shadow` layer (px values; `inset` shadows are skipped at parse).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    pub x_px: f32,
    pub y_px: f32,
    pub blur_px: f32,
    pub spread_px: f32,
    pub color: Color,
}

/// A resolved CSS animation: transform-only stops sorted by percent, plus the
/// timing. The paint pass evaluates the phase from a monotonic clock.
#[derive(Clone, Debug)]
pub struct CssAnimation {
    /// (stop percent 0-100, transform list), sorted by percent.
    pub frames: Vec<(f32, Vec<TransformFn>)>,
    pub duration_s: f32,
    pub delay_s: f32,
    /// css-scroll-driven-1: the timeline kind (None = the clock).
    pub timeline: Option<ScrollTimelineKind>,
    /// Named timing function applied to the phase before interpolation.
    pub timing: TimingFunction,
    /// The keyframes animate `left`/`top`: they REPLACE the box's static
    /// offset for that axis (layout must not also apply the static
    /// left/top on the same axis, or the position double-counts). The
    /// interpolated translate then carries the absolute offset. Each axis
    /// is independent — a `left`-only animation must leave `top` alone.
    pub animates_left: bool,
    /// The keyframes animate `top` (see `animates_left`).
    pub animates_top: bool,
    /// Whether the animation is currently paused.
    pub paused: bool,
}

/// CSS timing functions as cubic-bezier control points (x1, y1, x2, y2).
#[derive(Clone, Debug, PartialEq)]
pub enum TimingFunction {
    Linear,
    /// css-easing-1 section 2.2: linear(a b%, c d%, ...) — the (input,
    /// output) stops (the output in 0..1; the input in 0..1 or inferred).
    LinearStops(Vec<(f32, f32)>),
    CubicBezier(f32, f32, f32, f32),
    /// steps(<integer>, <step-position>) (css-easing-1 section 2.3).
    Steps {
        steps: i32,
        position: StepPosition,
    },
}

/// The step position (css-easing-1 section 2.3); start/end are aliases of
/// jump-start/jump-end for parsing (serialization distinguishes them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepPosition {
    JumpStart,
    JumpEnd,
    JumpNone,
    JumpBoth,
}

impl TimingFunction {
    /// Maps linear progress `t` (0..1) through the timing curve.
    pub fn ease(self, t: f32) -> f32 {
        self.ease_with_before(t, false)
    }

    /// The full easing with the before flag (css-easing-1 section 2.3.1).
    pub fn ease_with_before(self, t: f32, before: bool) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            TimingFunction::Linear => t,
            TimingFunction::LinearStops(stops) => {
                // css-easing-1 section 2.2: the piecewise linear
                // interpolation across the (input, output) stops; the
                // stops' inputs are inferred when omitted (the evenly
                // spaced).
                if stops.is_empty() {
                    return t;
                }
                // The monotone inputs: the omitted inputs infer evenly.
                let mut points: Vec<(f32, f32)> = Vec::new();
                for (k, (input, output)) in stops.iter().enumerate() {
                    let input = if *input >= 0.0 {
                        *input
                    } else {
                        k as f32 / (stops.len() as f32 - 1.0).max(1.0)
                    };
                    points.push((input, *output));
                }
                if t <= points[0].0 {
                    return points[0].1;
                }
                for w in points.windows(2) {
                    let (x0, y0) = w[0];
                    let (x1, y1) = w[1];
                    if t >= x0 && t <= x1 && x1 > x0 {
                        let f = (t - x0) / (x1 - x0);
                        return y0 + (y1 - y0) * f;
                    }
                }
                points.last().map(|p| p.1).unwrap_or(t)
            }
            TimingFunction::Steps { steps, position } => {
                // The spec's output algorithm: floor(input * steps), the
                // jump adjustments, clamping, then current / jumps.
                let steps_f = steps as f32;
                let mut current = (t * steps_f).floor();
                match position {
                    StepPosition::JumpStart | StepPosition::JumpBoth => {
                        current += 1.0;
                    }
                    _ => {}
                }
                if before && (t * steps_f) % 1.0 == 0.0 {
                    current -= 1.0;
                }
                if t >= 0.0 && current < 0.0 {
                    current = 0.0;
                }
                let jumps = match position {
                    StepPosition::JumpNone => (steps - 1).max(1) as f32,
                    StepPosition::JumpBoth => (steps + 1) as f32,
                    _ => steps_f,
                };
                if t >= 1.0 && current > jumps {
                    current = jumps;
                }
                current / jumps
            }
            TimingFunction::CubicBezier(..) if t <= 0.0 => 0.0,
            TimingFunction::CubicBezier(..) if t >= 1.0 => 1.0,
            TimingFunction::CubicBezier(x1, y1, x2, y2) => {
                // Solve bezier_x(u) = t for u (the curve is monotonic in x for
                // all CSS timing functions), then return bezier_y(u).
                let at = |u: f32| -> f32 {
                    // (1-u)^3 p0 + 3(1-u)^2 u p1 + 3(1-u) u^2 p2 + u^3 p3
                    let v = 1.0 - u;
                    3.0 * v * v * u * x1 + 3.0 * v * u * u * x2 + u * u * u
                };
                let mut lo = 0.0f32;
                let mut hi = 1.0f32;
                let mut u = t;
                for _ in 0..24 {
                    u = (lo + hi) / 2.0;
                    if at(u) < t {
                        lo = u;
                    } else {
                        hi = u;
                    }
                }
                let v = 1.0 - u;
                3.0 * v * v * u * y1 + 3.0 * v * u * u * y2 + u * u * u
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ComputedStyle {
    pub display: Display,
    /// The parent's computed border colours at inherit_from time: the
    /// border-*-color: inherit chain reads these (border colours are
    /// non-inherited, so the ordinary fields carry only the defaults).
    pub parent_border_side_colors: [Option<crate::geom::Color>; 4],
    pub parent_border_color: crate::geom::Color,
    pub visibility: Visibility,
    pub position: Position,
    pub float: Float,
    pub clear: Clear,
    /// css2.1 section 12.3: the 'quotes' property's string pairs (inherited).
    pub quotes: Vec<(String, String)>,
    /// css2.1 section 11.1.2: the 'clip' property's rect offsets
    /// (top/right/bottom/left px; None = auto, the respective border box
    /// edge). Applies to absolutely positioned elements.
    pub clip_rect: Option<[Option<i32>; 4]>,
    pub custom_properties: CustomProperties,
    pub top_px: Option<CssLength>,
    pub right_px: Option<CssLength>,
    pub bottom_px: Option<CssLength>,
    pub left_px: Option<CssLength>,
    pub opacity: u8,
    pub color: Color,
    pub background_color: Option<Color>,
    pub background_gradient: Option<LinearGradient>,
    pub background_radial: Option<RadialGradient>,
    pub font_family: FontFamily,
    /// Document language (from `<html lang>`), inherited: it selects the
    /// font fallback for scripts the family does not cover.
    pub locale: TextLocale,
    pub font_size_px: i32,
    pub letter_spacing_px: i32,
    pub bold: bool,
    /// Numeric CSS font-weight (100-900); the text backend uses it to pick
    /// the matching face (`800` is heavier than `700`).
    pub font_weight: u16,
/// css-writing-modes-3: the inline direction (the [dir] mapping).
pub direction: Direction,
    /// css-writing-modes-3 section 2.2 (not inherited).
    pub unicode_bidi: UnicodeBidi,
    /// css-writing-modes-3 section 3.2 (inherited).
    pub writing_mode: WritingMode,
    /// css-writing-modes-3 section 5.1 (inherited).
    pub text_orientation: TextOrientation,
    /// css-writing-modes-3 section 9.1 (inherited).
    pub text_combine_upright: TextCombineUpright,
    /// css-ui-3 section 5.2 (not inherited).
    pub text_overflow: TextOverflow,
    /// css-text-decor-3 section 2.5 (inherited).
    pub underline_position: UnderlinePosition,
    /// css-text-decor-3 section 3: the emphasis mark character(s)
    /// (None = none); the resolved <string> or shape glyph.
    pub text_emphasis_mark: Option<String>,
    /// css-text-decor-3 section 3.2 (inherited); None = currentcolor.
    pub text_emphasis_color: Option<Color>,
    /// css-text-decor-3 section 3.4: true = under (the default is over).
    pub text_emphasis_under: bool,
    pub underline: bool,
    /// CSS `text-decoration-line: overline` (css-text-decor-3 section 2.1).
    pub overline: bool,
    /// The decoration line color (section 2.3); None = the text color.
    pub decoration_color: Option<Color>,
    /// The decoration line pattern (section 2.2).
    pub decoration_style: TextDecorStyle,
    /// CSS `text-decoration: line-through`.
    pub line_through: bool,
    pub text_align: TextAlign,
    pub text_transform: TextTransform,
    pub line_height: LineHeight,
    /// The margin as declared: px/percent/calc components resolve against the
    /// containing block's width at used-value time (css-box-3 section 3.1).
    pub margin: CssEdges,
    /// A background image URL (css-images-3 section 2.1), loaded through the
    /// same resource pipeline as <img>.
    pub background_image_url: Option<String>,
    /// background-position as percentages of the leftover space
    /// (css-backgrounds-3 section 2.6; keywords map to 0/50/100).
    pub background_position: (f32, f32),
    /// The <length> components of the position (css-backgrounds-3 §2.6):
    /// an exact offset from the origin edge, applied at paint time (the
    /// percentage part stays separate — the acid2's `fixed 1px 0` checker
    /// interleave depends on the exact 1px).
    pub background_position_px: (f32, f32),
    /// background-size (css-backgrounds-3 section 2.9): Auto (the natural
    /// size), Cover, Contain, or explicit (width, height) in px.
    pub background_size: BackgroundSize,
    /// The painting area (css-backgrounds-3 section 2.7).
    pub background_clip: BackgroundBox,
    /// The positioning area (css-backgrounds-3 section 2.8).
    pub background_origin: BackgroundBox,
    /// The background-repeat mode for the background image.
    pub background_repeat: BackgroundRepeat,
/// The affixing mode (css-backgrounds-3 section 2.5).
pub background_attachment: BackgroundAttachment,
/// css-break-3 section 3.3: the line-break constraints (orphans = the
/// minimum lines left at the bottom; widows = at the top).
pub orphans: i32,
pub widows: i32,
/// css-fonts-3 section 6: the recorded font-feature layer values (the
/// system-font synthesis cannot apply the OpenType features; the computed
/// layer carries them for getComputedStyle).
pub font_variant: String,
pub font_kerning: String,
pub font_feature_settings: String,
pub font_synthesis: String,
pub font_size_adjust: String,
/// css-break-3 section 5.4: how the decoration breaks across fragments.
pub box_decoration_clone: bool,
/// css-backgrounds-3 section 5: the border image (None = the plain
/// border paints).
pub border_image: Option<BorderImageState>,
    /// The keyword value of width, when declared (css-sizing-3 section 3.2).
    pub width_keyword: Option<SizeKeyword>,
    /// The keyword value of min-width.
    pub min_width_keyword: Option<SizeKeyword>,
    /// The keyword value of max-width.
    pub max_width_keyword: Option<SizeKeyword>,
    /// CSS font-style (css-fonts-3 section 3.4): italic/oblique render with
    /// the italic face.
    pub font_style: FontStyle,
    /// CSS font-stretch as a percentage (css-fonts-3 section 3.3).
    pub font_stretch_pct: u16,
    /// CSS word-spacing in px (css-text-3 section 7.1).
    pub word_spacing_px: i32,
    /// css-text-3 section 7.1: the percentage part (of the word separator's
    /// advance; resolved at used-value time).
    pub word_spacing_percent: Option<f32>,
    /// css-grid-1 section 7: the column/row track definitions (px, auto,
    /// fr); None = the default single-column flow.
    pub grid_template_columns: Option<Vec<GridTrack>>,
    /// css-multicol-1 section 3: the column count (None = the single-column
    /// flow); column-gap reuses flex_gap_px.
    pub column_count: Option<i32>,
    /// css-scroll-snap-1 section 6: this element is a snap alignment point.
    pub scroll_snap_align: Option<crate::style::ScrollSnapAlign>,
    /// css-scroll-snap-1: scroll-snap-stop: always (the snap must not be
    /// passed over).
    pub scroll_snap_stop_always: bool,
    /// css-multicol-1: column-rule (the column separators' line).
    pub column_rule_width: i32,
    pub column_rule_color: Option<crate::geom::Color>,
    /// css-scroll-anchoring-1: overflow-anchor: none (the element opts out
    /// of the scroll anchoring).
    pub overflow_anchor_none: bool,
    /// css-multicol-1: column-fill (Balance = the default even fill; Auto =
    /// the first column fills before the next).
    pub column_fill: Option<crate::style::ColumnFill>,
    /// css-flexbox-1: the row-gap (the wrapped lines' spacing; the
    /// column-gap stays in flex_gap_px).
    pub flex_row_gap_px: Option<i32>,
    /// css-scroll-snap-1: scroll-margin-top (the snap target's margin).
    pub scroll_margin_top_px: i32,
    /// css-scroll-snap-1: scroll-snap-type: none (the container opts out
    /// of snapping).
    pub scroll_snap_type_none: bool,
    /// css-contain-3: container-type (None = normal; the size/inline-size
    /// containment makes this element a query container).
    pub container_type: Option<crate::style::ContainerType>,
    /// css-contain-3: container-name (the query's name selector).
    pub container_name: Option<String>,
    /// css-grid-1: grid-auto-rows/columns (the implicit tracks' heights
    /// in px; the auto-placed rows beyond the template use them).
    pub grid_auto_row_px: Option<i32>,
    /// css-transforms-2: the individual transform properties.
    pub individual_translate: Option<(i32, i32)>,
    pub individual_rotate: Option<f32>,
    pub individual_scale: Option<(f32, f32)>,
    pub grid_auto_column_px: Option<i32>,
/// css-grid-1 section 7.7: the automatic placement axis (false = row,
/// true = column) and the dense packing flag.
pub grid_auto_flow_column: bool,
pub grid_auto_flow_dense: bool,
    /// css-text-decor-4: text-underline-offset (px; the underline's y
    /// shift from its default).
    pub text_underline_offset: Option<i32>,
    /// css-text-decor-4: text-decoration-thickness (px; the line's height).
    pub text_decoration_thickness: Option<i32>,
    /// css-anchor-position-1: the element's anchor-name (the dashed ident).
    pub anchor_name: Option<String>,
    /// css-anchor-position-1: the element's position-anchor (the anchor it
    /// positions against).
    pub position_anchor: Option<String>,
    /// css-contain-2: content-visibility (Hidden skips the subtree's
    /// layout; Auto records; Visible = the default).
    pub content_visibility: Option<ContentVisibility>,
    /// css-motion-1: offset-path (the path's points in px, flattened; None
    /// = no path) and offset-distance (px along the path).
    pub offset_path: Option<Vec<(f32, f32)>>,
    pub offset_distance_px: f32,
    /// css-will-change-1 section 2: the hinted property names (lowercase;
    /// empty = auto/none).
    pub will_change: Vec<String>,
/// css-view-transitions-1 section 2.1: the element's view transition
/// name (None = none).
pub view_transition_name: Option<String>,
    /// css-scrollbars-1 section 3: the scrollbar thickness hint (None =
    /// auto; the engine draws no scrollbar UI, so this is informational).
    pub scrollbar_width: Option<i32>,
    /// css-counter-styles-3: counter-reset name/value pairs (document
    /// order).
    pub counter_reset: Vec<(String, i32)>,
    /// css-shapes-1: shape-outside on a float (the wrap area shrinks):
    /// Inset(px) shrinks each edge; Circle(px) is the radius.
    pub shape_outside: Option<ShapeOutside>,
    /// css-ui-4: the cursor keyword (the hover cursor's shape; the engine's
    /// hit-testing records it).
    pub cursor: Option<String>,
    /// css-ui-4: user-select (the text selection gating).
    pub user_select: Option<bool>,
    /// css-ui-4: caret-color (the text input caret's color).
    pub caret_color: Option<crate::geom::Color>,
    /// css-ui-4: resize (the element resize affordance; recorded).
    pub resize: Option<String>,
    /// css-break-3: break-inside: avoid (the element prefers not to split
    /// across fragmentation columns).
    pub break_inside_avoid: bool,
    /// css-counter-styles-3: counter-increment name/amount pairs.
    pub counter_increment: Vec<(String, i32)>,
    /// css-scrollbars-1 section 4: the scrollbar colors (thumb, track).
    pub scrollbar_color: Option<(crate::geom::Color, crate::geom::Color)>,
    /// css-contain-1 section 3: the containment bits.
    pub contain_layout: bool,
    pub contain_style: bool,
    pub contain_paint: bool,
    pub contain_size: bool,
    pub grid_template_rows: Option<Vec<GridTrack>>,
    /// css-grid-1 section 8: the explicit placement (1-based line numbers;
    /// None = auto).
    pub grid_column_start: Option<i32>,
    pub grid_column_span: Option<i32>,
    pub grid_row_start: Option<i32>,
    pub grid_row_span: Option<i32>,
/// The wrapped-lines cross distribution (css-flexbox-1, the align-content
/// property).
    /// percentages resolve against the content width at layout time).
    pub text_indent: Option<CssLength>,
    /// The overflow-wrap mode (css-text-3 section 5.4).
    pub overflow_wrap: OverflowWrap,
    /// The flex/item reordering (css-display-3 section 3; default 0).
    pub order: i32,
    /// The outline (css-ui-3 section 4): a stroke outside the border edge
    /// that does not affect layout.
    pub outline_width_px: i32,
    pub outline_style: OutlineStyle,
    pub outline_color: Color,
    pub outline_offset_px: i32,
    /// The list marker kind (css-lists-3 section 3.4).
    pub list_style_type: ListStyleType,
    /// The list marker position (css-lists-3 section 3.5).
    pub list_style_position: ListStylePosition,
    /// The flex/item reordering (css-display-3 section 3; default 0).
    /// The word-break mode (css-text-3 section 5.1). `break-word` (the
    /// legacy value) maps to `overflow_wrap: BreakWord` at parse time.
    pub word_break: WordBreak,
    pub line_break: LineBreakStyle,
    /// CSS tab-size in px (css-text-3 section 4.2; the length form).
    pub tab_size_px: i32,
    /// CSS tab-size as a count of space advances (the number form); resolved
    /// against the space advance when the text style is built.
    pub tab_size_count: Option<i32>,
    /// The keyword value of height. Only `stretch` is honoured (section 3.2:
    /// min/max-content on the block axis behave as auto).
    pub height_keyword: Option<SizeKeyword>,
    /// How a replaced element's content maps into its box (css-images-3
    /// section 4.5).
    pub object_fit: ObjectFit,
    /// The object-position percentages (css-images-3 section 4.6).
    pub object_position: (f32, f32),
    pub margin_auto: AutoEdges,
    pub border_width: Edges,
    pub border_style: BorderStyle,
    pub border_color: Color,
    /// css-backgrounds-3 section 3.1: per-side border colours (the
    /// four-colour borders create the CSS triangles; a None side falls
    /// back to border_color).
    pub border_side_colors: [Option<Color>; 4],
    /// css-backgrounds-3 section 3.2: per-side border styles (None when
    /// falling back to border_style).
    pub border_side_styles: [Option<crate::style::BorderStyle>; 4],
    pub border_radius_px: i32,
    /// Percentage border radius (`border-radius: 50%`), resolved at paint time
    /// against the smaller of the border box's width and height.
    pub border_radius_percent: Option<f32>,
    /// CSS `aspect-ratio` (width / height). When the height is auto and the
    /// used width is definite, the border height becomes width / ratio.
    pub aspect_ratio: Option<f32>,
    /// Raw `animation` shorthand from the declarations, resolved against
    /// @keyframes by the style computer into `animation`.
    pub animation_raw: Option<RawAnimation>,
    /// `animation-play-state: paused` — cascades independently of the
    /// shorthand (a class rule often carries only the longhand).
    pub animation_play_state_paused: bool,
    /// `accent-color`: tints form controls (range track fill + thumb).
    pub accent_color: Option<Color>,
    /// CSS `fill` on an SVG element (inherited). Overrides the presentation
    /// attribute when the SVG subtree is serialised (SVG cascade rule).
    pub svg_fill: Option<Color>,
    /// CSS `stroke` on an SVG element (inherited).
    pub svg_stroke: Option<Color>,
    /// CSS `stroke-width` on an SVG element (inherited, user units).
    pub svg_stroke_width: Option<f32>,
    /// Parsed box-shadow layers (painted behind the element background).
    pub box_shadows: Vec<BoxShadow>,
    /// backdrop-filter: blur(Npx) radius; None = no backdrop effect.
    pub backdrop_blur_px: Option<f32>,
    /// \pointer-events: none\ 鈥?the element (and subtree) is not clickable.
    pub pointer_events_none: bool,
    /// CSS z-index (positioned elements only; 0 = auto).
    pub z_index: i32,
    /// \white-space: nowrap\ 鈥?the inline text does not wrap.
    pub white_space_nowrap: bool,
    pub white_space_pre: bool,
    /// css-text-3 section 4.1.3: break-spaces — the spaces are preserved
    /// (like pre) AND the line wraps (like normal; each space is a break
    /// opportunity).
    pub white_space_break_spaces: bool,
    /// `box-sizing`: which box the width/height properties describe.
    pub box_sizing: BoxSizing,
    /// \	ransition: opacity <dur>s\ duration; drives the opacity fade speed.
    pub transition_opacity_s: f32,
    /// Whether `transition-property` includes opacity (css-transitions-1
    /// section 2.1; default true — the engine fades opacity only).
    pub transition_opacity: bool,
    /// css-transitions-1: background-color participates in transitions (the
    /// layout interpolates the resolved color while a fade runs).
    pub transition_bg_color: bool,
    /// css-transitions-1: color / transform / box-shadow participate in
    /// transitions (applied by the layout's TransitionState while a fade runs).
    pub transition_color: bool,
    pub transition_transform: bool,
    pub transition_box_shadow: bool,
    /// The declared timing function for the opacity transition.
    pub transition_timing: TimingFunction,
    /// The declared delay in seconds (css-transitions-1 section 2.4).
    pub transition_delay_s: f32,
    /// \overflow: hidden\ 鈥?the subtree is clipped to the content box.
    pub overflow_hidden: bool,
    /// css-overflow-3: scroll/auto requested (the scrollable overflow —
    /// the engine tracks it for getComputedStyle; the scrollbar is the
    /// follow-up).
    pub overflow_scroll: bool,
    /// css-overflow-3: the per-axis override (None = follow
    /// overflow_hidden); x = the horizontal axis.
    pub overflow_x_hidden: Option<bool>,
    pub overflow_y_hidden: Option<bool>,
    /// Resolved transform animation: per-frame transforms + timing.
    pub animation: Option<CssAnimation>,
    pub padding: CssEdges,
    pub width_px: Option<CssLength>,
    pub min_width_px: Option<CssLength>,
    pub max_width_px: Option<CssLength>,
    pub height_px: Option<i32>,
    /// Percentage height (`height:100%`), resolved against the containing
    /// block's content height during layout.
    pub height_percent: Option<f32>,
    pub min_height_px: Option<CssLength>,
    pub max_height_px: Option<CssLength>,
    pub flex_justify_content: FlexJustifyContent,
    pub flex_align_items: FlexAlignItems,
    /// css-flexbox-1 section 4.3-adjacent: the per-item cross-axis override
    /// (None = inherit the container's align-items).
    pub flex_align_self: Option<FlexAlignItems>,
    /// css-align-3: the per-item inline-axis override (the grid's
    /// justify-self; None = the container's justify-items).
    pub flex_justify_self: Option<FlexJustifyContent>,
    /// css-flexbox-1 section 5.3-adjacent: the cross-axis distribution of
    /// the wrapped lines (no effect on a single line).
    pub flex_align_content: FlexAlignContent,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: i32,
    pub flex_shrink: i32,
    pub flex_basis_px: Option<i32>,
    pub flex_gap_px: i32,
    /// CSS `transform` function list (parsed left to right). Empty = none.
    /// Percentages resolve against the element's border box at layout time.
    pub transform: Vec<TransformFn>,
    /// CSS `transform-origin` (x, y) resolved against the border box.
    /// Defaults to 50% 50% (the border-box centre).
    pub transform_origin: (CssLength, CssLength),
    /// CSS `transform-box`: which reference box transform-origin resolves
    /// against. SVG elements default to `view-box` (the nearest viewport's
    /// viewBox), HTML boxes to `border-box`.
    pub transform_box: TransformBox,
    /// CSS `clip-path: polygon(...)`: the vertex list, unresolved. Percent
    /// coordinates resolve against the element's border box at paint time;
    /// `none` (or an unsupported shape) stays None.
    pub clip_path: Option<Vec<ClipPathVertex>>,
}

/// A `clip-path: polygon()` vertex, in either percentage of the reference
/// box or absolute CSS px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipPathVertex {
    Percent(f32),
    Px(f32),
}

/// Resolves `bolder`/`lighter` from an inherited numeric weight (CSS Fonts 3
/// §3.2's table). Any other keyword returns `normal` (400).
pub fn resolve_relative_font_weight(inherited: u16, relative: &str) -> u16 {
    match (inherited, relative) {
        (100..=200, "bolder") => 400,
        (300..=500, "bolder") => 700,
        (600..=700, "bolder") => 900,
        (800..=900, "bolder") => 900,
        (100..=300, "lighter") => 100,
        (400..=500, "lighter") => 100,
        (600..=700, "lighter") => 400,
        (800..=900, "lighter") => 700,
        _ => 400,
    }
}

/// The `transform-box` reference box (CSS Transforms 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformBox {
    /// `border-box` (the HTML default).
    BorderBox,
    /// `content-box`: transform-origin offsets resolve against the
    /// content box. `fill-box` maps here for CSS boxes (css-box-3 2.3).
    ContentBox,
    /// `fill-box` — the element's own object bounding box.
    FillBox,
    /// `view-box` — the nearest SVG viewport's viewBox (the SVG default).
    ViewBox,
}

/// `box-sizing` (CSS UI 4): which box `width`/`height` describe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

impl ComputedStyle {
    pub fn root_defaults() -> ComputedStyle {
        ComputedStyle {
            display: Display::Block,
            parent_border_side_colors: [None, None, None, None],
            parent_border_color: crate::geom::Color {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            visibility: Visibility::Visible,
            position: Position::Static,
            float: Float::None,
        clear: Clear::None_,
        quotes: vec![("\"".to_owned(), "\"".to_owned())],
        clip_rect: None,
            custom_properties: CustomProperties::default(),
            top_px: None,
            right_px: None,
            bottom_px: None,
            left_px: None,
            opacity: 255,
            color: Color::BLACK,
            background_color: None,
            background_gradient: None,
            background_radial: None,
            font_family: FontFamily::SansSerif,
            locale: TextLocale::EnUs,
            font_size_px: 16,
            letter_spacing_px: 0,
            bold: false,
            font_weight: 400,
direction: crate::style::Direction::Ltr,
            unicode_bidi: crate::style::UnicodeBidi::Normal,
            writing_mode: crate::style::WritingMode::HorizontalTb,
            text_orientation: crate::style::TextOrientation::Mixed,
            text_combine_upright: crate::style::TextCombineUpright::None,
            overflow_scroll: false,
            text_overflow: crate::style::TextOverflow::Clip,
            underline_position: crate::style::UnderlinePosition::Auto,
            text_emphasis_mark: None,
            text_emphasis_color: None,
            text_emphasis_under: false,            underline: false,
            overline: false,
            decoration_color: None,
            decoration_style: crate::style::TextDecorStyle::Solid,
            line_through: false,
            text_align: TextAlign::Left,
            text_transform: TextTransform::None,
            line_height: LineHeight::Normal,
            margin: CssEdges::ZERO,
            margin_auto: AutoEdges::NONE,
            border_width: Edges::ZERO,
            border_style: BorderStyle::None,
            border_color: Color::BLACK,
border_side_colors: [None; 4],
        border_side_styles: [None; 4],
            border_radius_px: 0,
            border_radius_percent: None,
            aspect_ratio: None,
            animation_raw: None,
            animation_play_state_paused: false,
            accent_color: None,
            svg_fill: None,
            svg_stroke: None,
            svg_stroke_width: None,
            box_shadows: Vec::new(),
            backdrop_blur_px: None,
            pointer_events_none: false,
            z_index: 0,
            overflow_hidden: false,
            overflow_x_hidden: None,
            overflow_y_hidden: None,
            white_space_nowrap: false,
            white_space_pre: false,
            white_space_break_spaces: false,
            box_sizing: BoxSizing::ContentBox,
            transition_opacity_s: 1.0,
            transition_bg_color: false,
            transition_opacity: true,
            transition_color: false,
            transition_transform: false,
            transition_box_shadow: false,
            transition_timing: TimingFunction::CubicBezier(0.25, 0.1, 0.25, 1.0),
            transition_delay_s: 0.0,
            animation: None,
            padding: CssEdges::ZERO,
            width_px: None,
            min_width_px: None,
            max_width_px: None,
            height_px: None,
            height_percent: None,
            min_height_px: None,
        max_height_px: None,
            flex_justify_content: FlexJustifyContent::Start,
            flex_align_items: FlexAlignItems::Start,
            flex_align_self: None,
            flex_justify_self: None,
            flex_align_content: crate::style::FlexAlignContent::Start,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0,
            flex_shrink: 1,
            flex_basis_px: None,
            flex_gap_px: 0,
            width_keyword: None,
            min_width_keyword: None,
            max_width_keyword: None,
            font_style: crate::style::FontStyle::Normal,
            font_stretch_pct: 100,
            order: 0,
            outline_width_px: 0,
            outline_style: crate::style::OutlineStyle::None_,
            outline_color: crate::geom::Color::BLACK,
            outline_offset_px: 0,
            list_style_type: crate::style::ListStyleType::Disc,
            list_style_position: crate::style::ListStylePosition::Outside,
            word_spacing_px: 0,
            word_spacing_percent: None,
            text_indent: None,
            grid_template_columns: None,
            grid_template_rows: None,
            column_count: None,
            scroll_snap_align: None,
            scroll_snap_stop_always: false,
            column_rule_width: 0,
            column_rule_color: None,
            overflow_anchor_none: false,
            column_fill: None,
            flex_row_gap_px: None,
            scroll_margin_top_px: 0,
            scroll_snap_type_none: false,
            container_type: None,
            container_name: None,
            grid_auto_row_px: None,
            individual_translate: None,
            individual_rotate: None,
            individual_scale: None,
            grid_auto_column_px: None,
grid_auto_flow_column: false,
grid_auto_flow_dense: false,
            text_underline_offset: None,
            text_decoration_thickness: None,
            anchor_name: None,
            content_visibility: None,
            offset_path: None,
            offset_distance_px: 0.0,
            position_anchor: None,
            will_change: Vec::new(),
view_transition_name: None,
            scrollbar_width: None,
            counter_reset: Vec::new(),
            shape_outside: None,
            cursor: None,
            user_select: None,
            caret_color: None,
            resize: None,
            break_inside_avoid: false,
            counter_increment: Vec::new(),
            scrollbar_color: None,
            contain_layout: false,
            contain_style: false,
            contain_paint: false,
            contain_size: false,
            grid_column_start: None,
            grid_column_span: None,
            grid_row_start: None,
            grid_row_span: None,
            overflow_wrap: crate::style::OverflowWrap::Normal,
            word_break: crate::style::WordBreak::Normal,
            line_break: LineBreakStyle::Auto,
            tab_size_px: 0,
            tab_size_count: None,
            height_keyword: None,
            background_image_url: None,
            background_position: (0.0, 0.0),
    background_position_px: (0.0, 0.0),
            background_size: crate::style::BackgroundSize::Auto,
            background_clip: crate::style::BackgroundBox::BorderBox,
            background_origin: crate::style::BackgroundBox::PaddingBox,
            background_repeat: crate::style::BackgroundRepeat::Repeat,
            background_attachment: crate::style::BackgroundAttachment::Scroll,
            border_image: None,
            orphans: 2,
            font_variant: String::new(),
            font_kerning: String::new(),
            font_feature_settings: String::new(),
            font_synthesis: String::new(),
            font_size_adjust: String::new(),
            widows: 2,
            box_decoration_clone: false,
            object_fit: crate::style::ObjectFit::Fill,
            object_position: (50.0, 50.0),
            transform: Vec::new(),
            transform_origin: (CssLength::Percent(50.0), CssLength::Percent(50.0)),
            transform_box: TransformBox::BorderBox,
            clip_path: None,
        }
    }

    pub fn inherit_from(parent: &ComputedStyle, display: Display) -> ComputedStyle {
        ComputedStyle {
            display,
            parent_border_side_colors: parent.border_side_colors,
            parent_border_color: parent.border_color,
            visibility: Visibility::Visible,
            position: Position::Static,
            float: Float::None,
        clear: Clear::None_,
        quotes: parent.quotes.clone(),
        clip_rect: None,
            custom_properties: parent.custom_properties.clone(),
            // `pointer-events: none` inherits down the tree; a hit region
            // inside it is not clickable.
            pointer_events_none: parent.pointer_events_none,
            top_px: None,
            right_px: None,
            bottom_px: None,
            left_px: None,
            opacity: 255,
            color: parent.color,
            background_color: None,
            background_gradient: None,
            background_radial: None,
            font_family: parent.font_family,
            locale: parent.locale,
            font_size_px: parent.font_size_px,
            letter_spacing_px: parent.letter_spacing_px,
            bold: parent.bold,
            font_weight: parent.font_weight,
direction: parent.direction,
            unicode_bidi: crate::style::UnicodeBidi::Normal,
            writing_mode: parent.writing_mode,
            text_orientation: parent.text_orientation,
            text_combine_upright: parent.text_combine_upright,
            text_overflow: crate::style::TextOverflow::Clip,
            underline_position: parent.underline_position,
            text_emphasis_mark: parent.text_emphasis_mark.clone(),
            text_emphasis_color: parent.text_emphasis_color,
            text_emphasis_under: parent.text_emphasis_under,            underline: parent.underline,
            overline: false,
            decoration_color: parent.decoration_color,
            decoration_style: parent.decoration_style,
            line_through: parent.line_through,
            text_align: parent.text_align,
            text_transform: parent.text_transform,
            line_height: parent.line_height,
            margin: CssEdges::ZERO,
            margin_auto: AutoEdges::NONE,
            border_width: Edges::ZERO,
            border_style: BorderStyle::None,
            border_color: parent.color,
border_side_colors: [None; 4],
        border_side_styles: [None; 4],
            border_radius_px: 0,
            border_radius_percent: None,
            aspect_ratio: None,
            animation_raw: None,
            animation_play_state_paused: false,
            accent_color: None,
            svg_fill: None,
            svg_stroke: None,
            svg_stroke_width: None,
            box_shadows: Vec::new(),
            backdrop_blur_px: None,
            animation: None,
            z_index: 0,
            overflow_hidden: false,
            overflow_scroll: false,
            overflow_x_hidden: None,
            overflow_y_hidden: None,
            white_space_nowrap: false,
            white_space_pre: false,
            white_space_break_spaces: false,
            box_sizing: BoxSizing::ContentBox,
            transition_opacity_s: 1.0,
            transition_bg_color: false,
            transition_opacity: true,
            transition_color: false,
            transition_transform: false,
            transition_box_shadow: false,
            transition_timing: TimingFunction::CubicBezier(0.25, 0.1, 0.25, 1.0),
            transition_delay_s: 0.0,
            padding: CssEdges::ZERO,
            width_px: None,
            min_width_px: None,
            max_width_px: None,
            height_px: None,
            height_percent: None,
            min_height_px: None,
        max_height_px: None,
            flex_justify_content: FlexJustifyContent::Start,
            flex_align_items: FlexAlignItems::Start,
            flex_align_self: None,
            flex_justify_self: None,
            flex_align_content: crate::style::FlexAlignContent::Start,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0,
            flex_shrink: 1,
            flex_basis_px: None,
            flex_gap_px: 0,
            width_keyword: None,
            min_width_keyword: None,
            max_width_keyword: None,
            font_style: crate::style::FontStyle::Normal,
            font_stretch_pct: 100,
            order: 0,
            outline_width_px: 0,
            outline_style: crate::style::OutlineStyle::None_,
            outline_color: crate::geom::Color::BLACK,
            outline_offset_px: 0,
            list_style_type: parent.list_style_type.clone(),
            list_style_position: parent.list_style_position,
            grid_column_start: None,
            grid_column_span: None,
            grid_row_start: None,
            grid_row_span: None,
            word_spacing_px: 0,
            word_spacing_percent: None,
            text_indent: None,
            grid_template_columns: None,
            grid_template_rows: None,
            column_count: None,
            scroll_snap_align: None,
            scroll_snap_stop_always: false,
            column_rule_width: 0,
            column_rule_color: None,
            overflow_anchor_none: false,
            column_fill: None,
            flex_row_gap_px: None,
            scroll_margin_top_px: 0,
            scroll_snap_type_none: false,
            container_type: None,
            container_name: None,
            grid_auto_row_px: None,
            individual_translate: None,
            individual_rotate: None,
            individual_scale: None,
            grid_auto_column_px: None,
grid_auto_flow_column: false,
grid_auto_flow_dense: false,
            text_underline_offset: None,
            text_decoration_thickness: None,
            anchor_name: None,
            content_visibility: None,
            offset_path: None,
            offset_distance_px: 0.0,
            position_anchor: None,
            will_change: Vec::new(),
view_transition_name: None,
            scrollbar_width: None,
            counter_reset: Vec::new(),
            shape_outside: None,
            cursor: None,
            user_select: None,
            caret_color: None,
            resize: None,
            break_inside_avoid: false,
            counter_increment: Vec::new(),
            scrollbar_color: None,
            contain_layout: false,
            contain_style: false,
            contain_paint: false,
            contain_size: false,
            overflow_wrap: crate::style::OverflowWrap::Normal,
            word_break: crate::style::WordBreak::Normal,
            line_break: LineBreakStyle::Auto,
            tab_size_px: 0,
            tab_size_count: None,
            height_keyword: None,
            background_image_url: None,
            background_position: (0.0, 0.0),
    background_position_px: (0.0, 0.0),
            background_size: crate::style::BackgroundSize::Auto,
            background_clip: crate::style::BackgroundBox::BorderBox,
            background_origin: crate::style::BackgroundBox::PaddingBox,
            background_repeat: crate::style::BackgroundRepeat::Repeat,
            background_attachment: crate::style::BackgroundAttachment::Scroll,
            border_image: None,
            orphans: 2,
            font_variant: String::new(),
            font_kerning: String::new(),
            font_feature_settings: String::new(),
            font_synthesis: String::new(),
            font_size_adjust: String::new(),
            widows: 2,
            box_decoration_clone: false,
            object_fit: crate::style::ObjectFit::Fill,
            object_position: (50.0, 50.0),
            transform: Vec::new(),
            transform_origin: (CssLength::Percent(50.0), CssLength::Percent(50.0)),
            transform_box: TransformBox::BorderBox,
            clip_path: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoEdges {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
}

impl AutoEdges {
    pub const NONE: AutoEdges = AutoEdges {
        top: false,
        right: false,
        bottom: false,
        left: false,
    };
}

#[derive(Clone, Copy, Debug)]
pub struct CssEdges {
    pub top: CssLength,
    pub right: CssLength,
    pub bottom: CssLength,
    pub left: CssLength,
}

impl ComputedStyle {
    /// The margin resolved against the containing block's width: percent and
    /// calc components need it; px components are basis-independent.
        /// css-values-3 section 5.1.1: resolves a length where em uses the
    /// element's own cascaded font-size and percentages keep the
    /// containing-block reference the caller supplies (reference_px).
    pub fn resolve_with_font(&self, length: CssLength, reference_px: i32) -> i32 {
        match length {
            CssLength::Em(f) => (f * self.font_size_px.max(0) as f32).round() as i32,
            other => other.resolve_px(reference_px),
        }
    }


    /// css2.1 section 8.5.4: a side whose border-style is none/hidden has
    /// zero width (the CSS triangles rely on this).
    pub fn effective_border_width(&self) -> Edges {
        let styles = [
            self.border_side_styles[0]
                .unwrap_or(self.border_style),
            self.border_side_styles[1]
                .unwrap_or(self.border_style),
            self.border_side_styles[2]
                .unwrap_or(self.border_style),
            self.border_side_styles[3]
                .unwrap_or(self.border_style),
        ];
        let drop = |style: crate::style::BorderStyle, width: i32| -> i32 {
            match style {
                crate::style::BorderStyle::None | crate::style::BorderStyle::Hidden => 0,
                _ => width,
            }
        };
        Edges {
            top: drop(styles[0], self.border_width.top),
            right: drop(styles[1], self.border_width.right),
            bottom: drop(styles[2], self.border_width.bottom),
            left: drop(styles[3], self.border_width.left),
        }
    }

    pub(crate) fn resolved_margin(&self, reference_width_px: i32) -> Edges {
        self.resolve_edges_with_font(&self.margin, reference_width_px)
    }

    /// css-values-3 section 5.1.1: the em in the margins/paddings resolves
    /// against the element's own font-size (the percentages keep the
    /// caller's reference width).
    pub fn resolve_edges_with_font(&self, edges: &CssEdges, reference_width_px: i32) -> Edges {
        let font = self.font_size_px;
        let resolve = |len: &CssLength| -> i32 {
            match len {
                CssLength::Em(f) => (f * font as f32).round() as i32,
                other => other.resolve_px(reference_width_px),
            }
        };
        Edges {
            top: resolve(&edges.top),
            right: resolve(&edges.right),
            bottom: resolve(&edges.bottom),
            left: resolve(&edges.left),
        }
    }
}

impl CssEdges {
    pub const ZERO: CssEdges = CssEdges {
        top: CssLength::Px(0),
        right: CssLength::Px(0),
        bottom: CssLength::Px(0),
        left: CssLength::Px(0),
    };

    pub fn resolve_px(self, reference_width_px: i32) -> Edges {
        Edges {
            top: self.top.resolve_px(reference_width_px),
            right: self.right.resolve_px(reference_width_px),
            bottom: self.bottom.resolve_px(reference_width_px),
            left: self.left.resolve_px(reference_width_px),
        }
    }
}

#[cfg(test)]
mod easing_tests {
    use super::*;

    #[test]
    fn linear_and_bezier_anchors_hold() {
        let linear = TimingFunction::Linear;
        assert_eq!(linear.clone().ease(0.0), 0.0);
        assert_eq!(linear.clone().ease(0.5), 0.5);
        assert_eq!(linear.clone().ease(1.0), 1.0);
        let ease = TimingFunction::CubicBezier(0.25, 0.1, 0.25, 1.0);
        assert_eq!(ease.clone().ease(0.0), 0.0);
        assert_eq!(ease.clone().ease(1.0), 1.0);
    }

    #[test]
    fn step_end_output() {
        // steps(3, end): the output stays on the bottom of each step until
        // the step completes.
        let f = TimingFunction::Steps {
            steps: 3,
            position: StepPosition::JumpEnd,
        };
        assert_eq!(f.clone().ease(0.0), 0.0);
        assert_eq!(f.clone().ease(0.2), 0.0);
        assert_eq!(f.clone().ease(0.5), 1.0 / 3.0);
        assert_eq!(f.clone().ease(0.9), 2.0 / 3.0);
        assert_eq!(f.clone().ease(1.0), 1.0);
    }

    #[test]
    fn step_start_output() {
        // steps(3, start): the output rises at the input 0.
        let f = TimingFunction::Steps {
            steps: 3,
            position: StepPosition::JumpStart,
        };
        assert_eq!(f.clone().ease(0.0), 1.0 / 3.0);
        assert_eq!(f.clone().ease(0.5), 2.0 / 3.0);
        // At the input 1 the output clamps to 1 (the fill-forwards rule).
        assert_eq!(f.clone().ease(1.0), 1.0);
    }

    #[test]
    fn jump_none_and_jump_both() {
        // steps(3, jump-none): the rises divide by steps - 1.
        let f = TimingFunction::Steps {
            steps: 3,
            position: StepPosition::JumpNone,
        };
        assert_eq!(f.clone().ease(0.0), 0.0);
        assert_eq!(f.clone().ease(1.0), 1.0);

        // steps(2, jump-both): the rises divide by steps + 1.
        let f = TimingFunction::Steps {
            steps: 2,
            position: StepPosition::JumpBoth,
        };
        assert_eq!(f.clone().ease(0.0), 1.0 / 3.0);
        assert_eq!(f.clone().ease(1.0), 1.0);
    }
}