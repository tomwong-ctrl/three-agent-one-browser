use crate::css::{Rule, Specificity};
use crate::dom::Element;
use crate::geom::{Color, Edges};
use super::parse::{parse_css_color, parse_css_length_px_with_viewport, parse_html_length_px};
use super::{
    custom_properties, declarations, length, AutoEdges, BorderStyle, BoxSizing, ComputedStyle,
    CssEdges, CssLength, Display, Float, FlexAlignItems, FlexDirection, FlexJustifyContent,
    Clear, FlexWrap, FontFamily, LineHeight, LinearGradient, Position, RadialGradient, TextAlign,
    TextTransform, TransformBox, TransformFn, Visibility,
};
use super::CustomProperties;
use std::collections::HashMap;

pub(super) struct MatchedRule<'a> {
    pub(super) rule: &'a Rule,
    pub(super) specificity: Specificity,
    pub(super) order: u32,
    /// css-cascade-5: the layer rank (the unlayered = u32::MAX wins).
    pub(super) layer_rank: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CascadePriority {
    /// css-cascade-5: !important compares FIRST — an important declaration
    /// beats any normal one regardless of the specificity.
    pub(super) important: bool,
    pub(super) specificity: CascadeSpecificity,
    pub(super) order: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CascadeSpecificity {
    pub(super) inline: u16,
    pub(super) ids: u16,
    pub(super) classes: u16,
    pub(super) tags: u16,
}

impl CascadeSpecificity {
    pub(super) fn from_selector(specificity: Specificity) -> CascadeSpecificity {
        CascadeSpecificity {
            inline: 0,
            ids: specificity.ids,
            classes: specificity.classes,
            tags: specificity.tags,
        }
    }
}

pub(super) struct Cascaded<T> {
    pub(super) value: T,
    pub(super) priority: CascadePriority,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum LetterSpacing {
    Normal,
    Px(i32),
    Em(f32),
}

impl LetterSpacing {
    fn resolve_px(self, font_size_px: i32) -> i32 {
        let font_size_px = font_size_px.max(0);
        match self {
            LetterSpacing::Normal => 0,
            LetterSpacing::Px(px) => px,
            LetterSpacing::Em(factor) => (factor * (font_size_px as f32)).round() as i32,
        }
    }
}

pub(super) struct StyleBuilder {
    base: ComputedStyle,
    /// The PARENT's computed border colours: `border-*-color: inherit`
    /// reads these (border colours are non-inherited, so the base copy
    /// made by `ComputedStyle::inherit_from` carries only the defaults —
    /// the acid2's nose hover reads the hovered parent's blue here).
    parent_border_side_colors: [Option<crate::geom::Color>; 4],
    parent_border_color: crate::geom::Color,
    pub(super) viewport: Option<(i32, i32)>,
    custom_properties_declared: HashMap<String, Cascaded<String>>,
    custom_properties: CustomProperties,
    display: Option<Cascaded<Display>>,
    visibility: Option<Cascaded<Visibility>>,
    position: Option<Cascaded<Position>>,
    float: Option<Cascaded<Float>>,
    clear: Option<Cascaded<Clear>>,
    /// css-writing-modes-3 section 2.2.
    unicode_bidi: Option<Cascaded<crate::style::UnicodeBidi>>,
    /// css-writing-modes-3 section 3.2 (inherited).
    writing_mode: Option<Cascaded<crate::style::WritingMode>>,
    /// css-writing-modes-3 section 5.1 (inherited).
    text_orientation: Option<Cascaded<crate::style::TextOrientation>>,
    /// css-writing-modes-3 section 9.1 (inherited).
    text_combine_upright: Option<Cascaded<crate::style::TextCombineUpright>>,
    /// css-ui-3 section 5.2 (not inherited).
    text_overflow: Option<Cascaded<crate::style::TextOverflow>>,
    /// css-text-decor-3 section 2.5 (inherited).
    underline_position: Option<Cascaded<crate::style::UnderlinePosition>>,
    /// css-text-decor-3 section 3 (inherited).
    text_emphasis_mark: Option<String>,
    text_emphasis_color: Option<crate::geom::Color>,
    text_emphasis_under: Option<bool>,
    quotes: Option<Cascaded<Vec<(String, String)>>>,
    clip_rect: Option<Cascaded<[Option<i32>; 4]>>,
    top_px: Option<Cascaded<Option<CssLength>>>,
    right_px: Option<Cascaded<Option<CssLength>>>,
    bottom_px: Option<Cascaded<Option<CssLength>>>,
    left_px: Option<Cascaded<Option<CssLength>>>,
    opacity: Option<Cascaded<u8>>,
    color: Option<Cascaded<Color>>,
    background_color: Option<Cascaded<Option<Color>>>,
    background_gradient: Option<Cascaded<Option<LinearGradient>>>,
    background_radial: Option<Cascaded<Option<RadialGradient>>>,
    font_family: Option<Cascaded<FontFamily>>,
    font_size_px: Option<Cascaded<i32>>,
    letter_spacing: Option<Cascaded<LetterSpacing>>,
    bold: Option<Cascaded<bool>>,
    /// Numeric CSS font-weight (100-900). The text backend needs the real
    /// value: `font-weight: 800` selects a heavier face than 700, and
    /// collapsing it to "bold" renders visibly lighter strokes.
    font_weight: Option<Cascaded<u16>>,
    underline: Option<Cascaded<bool>>,
    overline: Option<Cascaded<bool>>,
    decoration_color: Option<Cascaded<Option<Color>>>,
    decoration_style: Option<Cascaded<crate::style::TextDecorStyle>>,
    line_through: Option<Cascaded<bool>>,
    text_align: Option<Cascaded<TextAlign>>,
    text_transform: Option<Cascaded<TextTransform>>,
    transform: Option<Cascaded<Vec<TransformFn>>>,
    transform_origin: Option<Cascaded<(CssLength, CssLength)>>,
    transform_box: Option<Cascaded<TransformBox>>,
    line_height: Option<Cascaded<LineHeight>>,
    margin: Option<Cascaded<CssEdges>>,
    width_keyword: Option<Cascaded<Option<crate::style::SizeKeyword>>>,
    min_width_keyword: Option<Cascaded<Option<crate::style::SizeKeyword>>>,
    max_width_keyword: Option<Cascaded<Option<crate::style::SizeKeyword>>>,
    height_keyword: Option<Cascaded<Option<crate::style::SizeKeyword>>>,
    background_image_url: Option<Cascaded<Option<String>>>,
    background_position: Option<Cascaded<(f32, f32)>>,
    background_position_px: Option<Cascaded<(f32, f32)>>,
    background_size: Option<Cascaded<crate::style::BackgroundSize>>,
    background_clip: Option<Cascaded<crate::style::BackgroundBox>>,
    background_origin: Option<Cascaded<crate::style::BackgroundBox>>,
    background_repeat: Option<Cascaded<crate::style::BackgroundRepeat>>,
    background_attachment: Option<Cascaded<crate::style::BackgroundAttachment>>,
    border_image: Option<Cascaded<Option<crate::style::BorderImageState>>>,
    orphans: Option<Cascaded<i32>>,
    widows: Option<Cascaded<i32>>,
    box_decoration_clone: Option<Cascaded<bool>>,
    font_variant: Option<Cascaded<String>>,
    font_kerning: Option<Cascaded<String>>,
    font_feature_settings: Option<Cascaded<String>>,
    font_synthesis: Option<Cascaded<String>>,
    font_size_adjust: Option<Cascaded<String>>,
    font_style: Option<Cascaded<crate::style::FontStyle>>,
    font_stretch_pct: Option<Cascaded<u16>>,
    word_spacing_px: Option<Cascaded<i32>>,
    word_spacing_percent: Option<Cascaded<Option<f32>>>,
    text_indent: Option<Cascaded<CssLength>>,
    grid_template_columns: Option<Cascaded<Vec<crate::style::GridTrack>>>,
    grid_template_rows: Option<Cascaded<Vec<crate::style::GridTrack>>>,
    grid_column_start: Option<Cascaded<i32>>,
    grid_column_span: Option<Cascaded<i32>>,
    grid_row_start: Option<Cascaded<i32>>,
    grid_row_span: Option<Cascaded<i32>>,
    column_count: Option<Cascaded<i32>>,
    scroll_snap_align: Option<Cascaded<crate::style::ScrollSnapAlign>>,
    scroll_snap_stop_always: Option<Cascaded<bool>>,
    column_rule_width: Option<Cascaded<i32>>,
    column_rule_color: Option<Cascaded<Option<crate::geom::Color>>>,
    overflow_anchor_none: Option<Cascaded<bool>>,
    column_fill: Option<Cascaded<crate::style::ColumnFill>>,
    flex_row_gap_px: Option<Cascaded<Option<i32>>>,
    scroll_margin_top_px: Option<Cascaded<i32>>,
    scroll_snap_type_none: Option<Cascaded<bool>>,
    container_type: Option<Cascaded<Option<crate::style::ContainerType>>>,
    container_name: Option<Cascaded<Option<String>>>,
    grid_auto_row_px: Option<Cascaded<Option<i32>>>,
    individual_translate: Option<Cascaded<(i32, i32)>>,
    individual_rotate: Option<Cascaded<f32>>,
    individual_scale: Option<Cascaded<(f32, f32)>>,
    grid_auto_column_px: Option<Cascaded<Option<i32>>>,
    grid_auto_flow_column: Option<Cascaded<bool>>,
    grid_auto_flow_dense: Option<Cascaded<bool>>,
    text_underline_offset: Option<Cascaded<Option<i32>>>,
    text_decoration_thickness: Option<Cascaded<Option<i32>>>,
    anchor_name: Option<Cascaded<Option<String>>>,
    content_visibility: Option<Cascaded<crate::style::ContentVisibility>>,
    position_anchor: Option<Cascaded<Option<String>>>,
    offset_path: Option<Cascaded<Option<Vec<(f32, f32)>>>>,
    offset_distance_px: Option<Cascaded<f32>>,
    will_change: Option<Cascaded<Vec<String>>>,
    view_transition_name: Option<Cascaded<Option<String>>>,
    scrollbar_width: Option<Cascaded<Option<i32>>>,
    shape_outside: Option<Cascaded<crate::style::ShapeOutside>>,
    cursor: Option<Cascaded<Option<String>>>,
    user_select: Option<Cascaded<Option<bool>>>,
    caret_color: Option<Cascaded<Option<Color>>>,
    resize: Option<Cascaded<Option<String>>>,
    break_inside_avoid: Option<Cascaded<bool>>,
    counter_reset: Option<Cascaded<Vec<(String, i32)>>>,
    counter_increment: Option<Cascaded<Vec<(String, i32)>>>,

    scrollbar_color: Option<Cascaded<Option<(crate::geom::Color, crate::geom::Color)>>>,

    contain_layout: Option<Cascaded<bool>>,
    contain_style: Option<Cascaded<bool>>,
    contain_paint: Option<Cascaded<bool>>,
    contain_size: Option<Cascaded<bool>>,
    order: Option<Cascaded<i32>>,
    outline_width_px: Option<Cascaded<i32>>,
    outline_style: Option<Cascaded<crate::style::OutlineStyle>>,
    outline_color: Option<Cascaded<crate::geom::Color>>,
    outline_offset_px: Option<Cascaded<i32>>,
    list_style_type: Option<Cascaded<crate::style::ListStyleType>>,
    direction: Option<Cascaded<crate::style::Direction>>,
    list_style_position: Option<Cascaded<crate::style::ListStylePosition>>,
    overflow_wrap: Option<Cascaded<crate::style::OverflowWrap>>,
    word_break: Option<Cascaded<crate::style::WordBreak>>,
    line_break: Option<Cascaded<crate::style::LineBreakStyle>>,
    tab_size_px: Option<Cascaded<i32>>,
    tab_size_count: Option<Cascaded<Option<i32>>>,
    object_fit: Option<Cascaded<crate::style::ObjectFit>>,
    object_position: Option<Cascaded<(f32, f32)>>,

    margin_auto: Option<Cascaded<AutoEdges>>,
    border_width: Option<Cascaded<Edges>>,
    border_style: Option<Cascaded<BorderStyle>>,
    border_color: Option<Cascaded<Color>>,
    /// A `border` shorthand without a color component: the border-color
    /// resets to CURRENTCOLOR — resolved at finish() against the element's
    /// FINAL color (the acid2's `html { color: red }` trap: the intro's
    /// `border: solid thin` must read its own black, not the inherited red).
    border_color_currentcolor: Option<Cascaded<bool>>,
    border_side_colors: Option<Cascaded<[Option<Color>; 4]>>,
    border_side_styles: Option<Cascaded<[Option<crate::style::BorderStyle>; 4]>>,
    border_radius_px: Option<Cascaded<i32>>,
    border_radius_percent: Option<Cascaded<Option<f32>>>,
    aspect_ratio: Option<Cascaded<Option<f32>>>,
    animation_raw: Option<Cascaded<Option<super::RawAnimation>>>,
    animation_play_state_paused: Option<Cascaded<bool>>,
    accent_color: Option<Cascaded<Option<Color>>>,
    svg_fill: Option<Cascaded<Option<Color>>>,
    svg_stroke: Option<Cascaded<Option<Color>>>,
    svg_stroke_width: Option<Cascaded<Option<f32>>>,
    box_shadows: Option<Cascaded<Vec<super::BoxShadow>>>,
    backdrop_blur_px: Option<Cascaded<Option<f32>>>,
    pointer_events_none: Option<Cascaded<bool>>,
    z_index: Option<Cascaded<i32>>,
    /// The cascade root's computed font size: the `rem` basis.
    root_font_size_px: i32,
    white_space_nowrap: Option<Cascaded<bool>>,
    white_space_pre: Option<Cascaded<bool>>,
    white_space_break_spaces: Option<Cascaded<bool>>,
    box_sizing: Option<Cascaded<BoxSizing>>,
    transition_opacity_s: Option<Cascaded<f32>>,
    transition_opacity: Option<Cascaded<bool>>,
    transition_bg_color: Option<Cascaded<bool>>,
    transition_color: Option<Cascaded<bool>>,
    transition_transform: Option<Cascaded<bool>>,
    transition_box_shadow: Option<Cascaded<bool>>,
    transition_timing: Option<Cascaded<crate::style::TimingFunction>>,
    transition_delay_s: Option<Cascaded<f32>>,
    overflow_hidden: Option<Cascaded<bool>>,
    overflow_scroll: Option<Cascaded<bool>>,
    overflow_x_hidden: Option<Cascaded<Option<bool>>>,
    overflow_y_hidden: Option<Cascaded<Option<bool>>>,
    padding: Option<Cascaded<CssEdges>>,
    width_px: Option<Cascaded<Option<CssLength>>>,
    min_width_px: Option<Cascaded<Option<CssLength>>>,
    max_width_px: Option<Cascaded<Option<CssLength>>>,
    height_px: Option<Cascaded<Option<i32>>>,
    /// Em/ex/ch heights stay symbolic until finish() (the element's final
    /// cascaded font-size is only known there).
    height_em: Option<Cascaded<f32>>,
    height_percent: Option<Cascaded<Option<f32>>>,
    min_height_px: Option<Cascaded<Option<CssLength>>>,
    max_height_px: Option<Cascaded<Option<CssLength>>>,
    flex_justify_content: Option<Cascaded<FlexJustifyContent>>,
    flex_align_items: Option<Cascaded<FlexAlignItems>>,
    flex_align_self: Option<Cascaded<crate::style::FlexAlignItems>>,
    flex_justify_self: Option<Cascaded<crate::style::FlexJustifyContent>>,
    flex_align_content: Option<Cascaded<crate::style::FlexAlignContent>>,
    flex_direction: Option<Cascaded<FlexDirection>>,
    flex_wrap: Option<Cascaded<FlexWrap>>,
    flex_grow: Option<Cascaded<i32>>,
    flex_shrink: Option<Cascaded<i32>>,
    flex_basis_px: Option<Cascaded<Option<i32>>>,
    flex_gap_px: Option<Cascaded<i32>>,
    clip_path: Option<Cascaded<Option<Vec<super::ClipPathVertex>>>>,
    /// The parent's computed float (css-cascade-4 section 7.3: `inherit`
    /// on the non-inherited `float` takes the parent's value; `base.float`
    /// is the element's own default and stays None).
    parent_float: Float,
}

impl StyleBuilder {
    pub(super) fn new(
        base: ComputedStyle,
        parent_float: Float,
        viewport: Option<(i32, i32)>,
        root_font_size_px: i32,
    ) -> StyleBuilder {
        let custom_properties = base.custom_properties.clone();
        let parent_border_side_colors = base.parent_border_side_colors;
        let parent_border_color = base.parent_border_color;
        StyleBuilder {
            base,
            parent_border_side_colors,
            parent_border_color,
            parent_float,
            viewport,
            root_font_size_px,

            custom_properties_declared: HashMap::new(),
            custom_properties,
            display: None,
            visibility: None,
            position: None,
            float: None,
            clear: None,
            unicode_bidi: None,
            writing_mode: None,
            text_orientation: None,
            text_combine_upright: None,
            text_overflow: None,
            underline_position: None,
            text_emphasis_mark: None,
            text_emphasis_color: None,
            text_emphasis_under: None,
            quotes: None,
            clip_rect: None,
            top_px: None,
            right_px: None,
            bottom_px: None,
            left_px: None,
            opacity: None,
            color: None,
            background_color: None,
            background_gradient: None,
            background_radial: None,
            font_family: None,
            font_size_px: None,
            letter_spacing: None,
            bold: None,
            font_weight: None,
            underline: None,
            overline: None,
            decoration_color: None,
            decoration_style: None,
            line_through: None,
            text_align: None,
            text_transform: None,
            line_height: None,
            margin: None,
            margin_auto: None,
            width_keyword: None,
            min_width_keyword: None,
            max_width_keyword: None,
            height_keyword: None,
            background_image_url: None,
            background_position: None,
            background_position_px: None,
            background_size: None,
            background_clip: None,
            background_origin: None,
            background_repeat: None,
            background_attachment: None,
            border_image: None,
            orphans: None,
            widows: None,
            box_decoration_clone: None,
            font_variant: None,
            font_kerning: None,
            font_feature_settings: None,
            font_synthesis: None,
            font_size_adjust: None,
            font_style: None,
            font_stretch_pct: None,
            word_spacing_px: None,
            word_spacing_percent: None,
            text_indent: None,
            grid_template_columns: None,
            grid_template_rows: None,
            grid_column_start: None,
            grid_column_span: None,
            grid_row_start: None,
            grid_row_span: None,
            column_count: None,
            scroll_snap_align: None,
            scroll_snap_stop_always: None,
            column_rule_width: None,
            column_rule_color: None,
            overflow_anchor_none: None,
            column_fill: None,
            flex_row_gap_px: None,
            scroll_margin_top_px: None,
            scroll_snap_type_none: None,
            container_type: None,
            container_name: None,
            grid_auto_row_px: None,
            individual_translate: None,
            individual_rotate: None,
            individual_scale: None,
            grid_auto_column_px: None,
            grid_auto_flow_column: None,
            grid_auto_flow_dense: None,
            text_underline_offset: None,
            text_decoration_thickness: None,
            anchor_name: None,
            content_visibility: None,
            offset_path: None,
            offset_distance_px: None,
            position_anchor: None,
            will_change: None,
            view_transition_name: None,
            scrollbar_width: None,
            shape_outside: None,
            cursor: None,
            user_select: None,
            caret_color: None,
            resize: None,
            break_inside_avoid: None,
            counter_reset: None,
            counter_increment: None,
            scrollbar_color: None,
            contain_layout: None,
            contain_style: None,
            contain_paint: None,
            contain_size: None,
            order: None,
            outline_width_px: None,
            outline_style: None,
            outline_color: None,
            outline_offset_px: None,
            list_style_type: None,
            direction: None,
            list_style_position: None,
            overflow_wrap: None,
            word_break: None,
            line_break: None,
            tab_size_px: None,
            tab_size_count: None,
            object_fit: None,
            object_position: None,
            border_width: None,
            border_style: None,
            border_color: None,
            border_color_currentcolor: None,
        border_side_colors: None,
        border_side_styles: None,
            border_radius_px: None,
            border_radius_percent: None,
            aspect_ratio: None,
            animation_raw: None,
            animation_play_state_paused: None,
            accent_color: None,
            svg_fill: None,
            svg_stroke: None,
            svg_stroke_width: None,
            box_shadows: None,
            backdrop_blur_px: None,
            pointer_events_none: None,
            z_index: None,
            white_space_nowrap: None,
            white_space_pre: None,
            white_space_break_spaces: None,
            box_sizing: None,
            transition_opacity_s: None,
            transition_opacity: None,
            transition_bg_color: None,
            transition_color: None,
            transition_transform: None,
            transition_box_shadow: None,
            transition_timing: None,
            transition_delay_s: None,
            overflow_hidden: None,
            overflow_scroll: None,
            overflow_x_hidden: None,
            overflow_y_hidden: None,
            padding: None,
            width_px: None,
            min_width_px: None,
            max_width_px: None,
            height_px: None,
            height_em: None,
            height_percent: None,
            min_height_px: None,
            max_height_px: None,
            flex_justify_content: None,
            flex_align_items: None,
            flex_align_self: None,
            flex_justify_self: None,
            flex_align_content: None,
            flex_direction: None,
            flex_wrap: None,
            flex_grow: None,
            flex_shrink: None,
            flex_basis_px: None,
            flex_gap_px: None,
            transform: None,
            transform_origin: None,
            transform_box: None,
            clip_path: None,
        }
    }

    /// Resolves the font-relative units against the cascade base's font size
    /// (CSS Values and Units Level 3 section 5.1.1): `em` is the element's
    /// computed font size, which for a non-font-size declaration is the
    /// inherited one; `ex`/`ch` fall back to 0.5em when no font metrics are
    /// available; `rem` stays at the 16px initial size because the root's
    /// computed size is not part of this cascade base.
    /// css-values-3 section 5.1.1: the font-relative factor (em=1, ex/ch=0.5,
    /// rem=1 with the root base) WITHOUT the font-size — the caller decides
    /// which base to resolve against.
    pub(super) fn font_relative_factor_em(&self, value: &str) -> Option<f32> {
        // em/ex/ch only (rem is root-relative and resolved eagerly).
        let lower = value.trim().to_ascii_lowercase();
        if lower.ends_with("rem") {
            return None;
        }
        self.font_relative_factor(value)
    }

    pub(super) fn font_relative_factor(&self, value: &str) -> Option<f32> {
        let value = value.trim();
        let split = value.find(|c: char| c.is_ascii_alphabetic())?;
        let number: f32 = value[..split].trim().parse().ok()?;
        let unit = value[split..].trim().to_ascii_lowercase();
        match unit.as_str() {
            "em" => Some(number),
            "ex" | "ch" => Some(number * 0.5),
            "rem" => Some(number),
            _ => None,
        }
    }

    fn resolve_font_relative_px(&self, value: &str) -> Option<f32> {
        let value = value.trim();
        let split = value.find(|c: char| c.is_ascii_alphabetic())?;
        let number: f32 = value[..split].trim().parse().ok()?;
        let unit = value[split..].trim().to_ascii_lowercase();
        // The element's own font-size declaration wins: every property except
        // font-size itself resolves em against the element's computed size.
        let own_size = self
            .font_size_px
            .as_ref()
            .map(|v| v.value)
            .unwrap_or(self.base.font_size_px);
        let (size_px, factor) = match unit.as_str() {
            "em" => (own_size as f32, 1.0),
            "ex" | "ch" => (own_size as f32, 0.5),
            "rem" => (self.root_font_size_px as f32, 1.0),
            _ => return None,
        };
        Some(number * size_px * factor)
    }

    pub(super) fn parse_css_length_px(&self, value: &str) -> Option<i32> {
        // The font-relative units need the cascade base's font size, which the
        // shared table does not carry.
        if let Some(px) = self.resolve_font_relative_px(value) {
            return Some(px.round() as i32);
        }
        let (viewport_width_px, viewport_height_px) = match self.viewport {
            Some((width, height)) => (Some(width), Some(height)),
            None => (None, None),
        };
        parse_css_length_px_with_viewport(value, viewport_width_px, viewport_height_px)
    }

    /// css-fonts-3 section 3.5: the font-size's em resolves against the
    /// PARENT's (inherited) font size — never the element's own UA-declared
    /// size (the h2's UA 1.5em must not double-apply the author's 2em).
    pub(super) fn parse_css_font_size_px(&self, value: &str) -> Option<i32> {
        let trimmed = value.trim();
        let split = trimmed.find(|c: char| c.is_ascii_alphabetic() || c == '%')?;
        let number: f32 = trimmed[..split].trim().parse().ok()?;
        let unit = trimmed[split..].trim().to_ascii_lowercase();
        let base = self.base.font_size_px as f32;
        let px = match unit.as_str() {
            "em" => number * base,
            "%" => number * base / 100.0,
            "rem" => number * self.root_font_size_px as f32,
            _ => return self.parse_css_length_px(value),
        };
        Some(px.round() as i32)
    }

    pub(super) fn parse_css_length(&self, value: &str) -> Option<CssLength> {
        // css-values-3 section 5.1.1: em stays SYMBOLIC (CssLength::Em) so the
        // layout resolves it against the FINAL cascaded font-size — a parse-
        // time conversion would bake in the declaration-order font state.
        if let Some(factor) = self.font_relative_factor(value) {
            return Some(CssLength::Em(factor));
        }
        let (viewport_width_px, viewport_height_px) = match self.viewport {
            Some((width, height)) => (Some(width), Some(height)),
            None => (None, None),
        };
        length::parse_css_length(value, viewport_width_px, viewport_height_px)
    }

    pub(super) fn finish(self) -> ComputedStyle {
        let font_size_px = self
            .font_size_px
            .map(|v| v.value)
            .unwrap_or(self.base.font_size_px);
        let letter_spacing_px = self
            .letter_spacing
            .map(|v| v.value)
            .unwrap_or(LetterSpacing::Px(self.base.letter_spacing_px))
            .resolve_px(font_size_px);
        let final_color = self
            .color
            .map(|v| v.value)
            .unwrap_or(self.base.color);

        ComputedStyle {
            // The builder's parent snapshot carries through the built style
            // (the next level's inherit reads it for border-*-color:
            // inherit).
            parent_border_side_colors: self.parent_border_side_colors,
            parent_border_color: self.parent_border_color,
            display: self.display.map(|v| v.value).unwrap_or(self.base.display),
            visibility: self
                .visibility
                .map(|v| v.value)
                .unwrap_or(self.base.visibility),
            position: self.position.map(|v| v.value).unwrap_or(self.base.position),
            float: self.float.map(|v| v.value).unwrap_or(self.base.float),
        clear: self.clear.map(|v| v.value).unwrap_or(self.base.clear),
            unicode_bidi: self.unicode_bidi.map(|v| v.value).unwrap_or(self.base.unicode_bidi),
            writing_mode: self.writing_mode.map(|v| v.value).unwrap_or(self.base.writing_mode),
            text_orientation: self.text_orientation.map(|v| v.value).unwrap_or(self.base.text_orientation),
            text_combine_upright: self.text_combine_upright.map(|v| v.value).unwrap_or(self.base.text_combine_upright),
            text_overflow: self.text_overflow.map(|v| v.value).unwrap_or(self.base.text_overflow),
            underline_position: self.underline_position.map(|v| v.value).unwrap_or(self.base.underline_position),
            text_emphasis_mark: self.text_emphasis_mark.clone().or_else(|| self.base.text_emphasis_mark.clone()),
            text_emphasis_color: self.text_emphasis_color.or(self.base.text_emphasis_color),
            text_emphasis_under: self.text_emphasis_under.or(Some(self.base.text_emphasis_under)).unwrap_or(false),
            quotes: self
            .quotes
            .as_ref()
            .map(|v| v.value.clone())
            .unwrap_or_else(|| self.base.quotes.clone()),
        clip_rect: self.clip_rect.map(|v| v.value),
            custom_properties: self.custom_properties,
            top_px: self.top_px.map(|v| v.value).unwrap_or(self.base.top_px),
            right_px: self.right_px.map(|v| v.value).unwrap_or(self.base.right_px),
            bottom_px: self
                .bottom_px
                .map(|v| v.value)
                .unwrap_or(self.base.bottom_px),
            left_px: self.left_px.map(|v| v.value).unwrap_or(self.base.left_px),
            opacity: self.opacity.map(|v| v.value).unwrap_or(self.base.opacity),
            color: final_color,
            background_color: self
                .background_color
                .map(|v| v.value)
                .unwrap_or(self.base.background_color),
            background_gradient: self
                .background_gradient
                .map(|v| v.value)
                .unwrap_or(self.base.background_gradient),
            background_radial: self
                .background_radial
                .map(|v| v.value)
                .unwrap_or(self.base.background_radial),
            font_family: self
                .font_family
                .map(|v| v.value)
                .unwrap_or(self.base.font_family),
            locale: self.base.locale,
            font_size_px,
            letter_spacing_px,
            bold: self.bold.map(|v| v.value).unwrap_or(self.base.bold),
            font_weight: self
                .font_weight
                .map(|v| v.value)
                .unwrap_or(self.base.font_weight),
        direction: self.direction.map(|v| v.value).unwrap_or(self.base.direction),
            underline: self
                .underline
                .map(|v| v.value)
                .unwrap_or(self.base.underline),
            overline: self.overline.map(|v| v.value).unwrap_or(self.base.overline),
            decoration_color: self
                .decoration_color
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.decoration_color.clone()),
            decoration_style: self
                .decoration_style
                .map(|v| v.value)
                .unwrap_or(self.base.decoration_style),
            line_through: self
                .line_through
                .map(|v| v.value)
                .unwrap_or(self.base.line_through),
            text_align: self
                .text_align
                .map(|v| v.value)
                .unwrap_or(self.base.text_align),
            text_transform: self
                .text_transform
                .map(|v| v.value)
                .unwrap_or(self.base.text_transform),
            line_height: self
                .line_height
                .map(|v| v.value)
                .unwrap_or(self.base.line_height),
            margin: self.margin.map(|v| v.value).unwrap_or(self.base.margin),
            width_keyword: self.width_keyword.map(|v| v.value).unwrap_or(self.base.width_keyword),
            min_width_keyword: self
                .min_width_keyword
                .map(|v| v.value)
                .unwrap_or(self.base.min_width_keyword),
            max_width_keyword: self
                .max_width_keyword
                .map(|v| v.value)
                .unwrap_or(self.base.max_width_keyword),
            height_keyword: self
                .height_keyword
                .map(|v| v.value)
                .unwrap_or(self.base.height_keyword),
            background_image_url: self
                .background_image_url
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.background_image_url.clone()),
            background_position: self
                .background_position
                .map(|v| v.value)
                .unwrap_or(self.base.background_position),
            background_position_px: self
                .background_position_px
                .map(|v| v.value)
                .unwrap_or(self.base.background_position_px),
            background_size: self
                .background_size
                .map(|v| v.value)
                .unwrap_or(self.base.background_size),
            background_clip: self
                .background_clip
                .map(|v| v.value)
                .unwrap_or(self.base.background_clip),
            background_origin: self
                .background_origin
                .map(|v| v.value)
                .unwrap_or(self.base.background_origin),
            background_repeat: self
                .background_repeat
                .map(|v| v.value)
                .unwrap_or(self.base.background_repeat),
            background_attachment: self
                .background_attachment
                .map(|v| v.value)
                .unwrap_or(self.base.background_attachment),
            border_image: self
                .border_image
                .map(|v| v.value)
                .unwrap_or(self.base.border_image),
            orphans: self.orphans.map(|v| v.value).unwrap_or(self.base.orphans),
            widows: self.widows.map(|v| v.value).unwrap_or(self.base.widows),
            font_variant: self
                .font_variant
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.font_variant.clone()),
            font_kerning: self
                .font_kerning
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.font_kerning.clone()),
            font_feature_settings: self
                .font_feature_settings
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.font_feature_settings.clone()),
            font_synthesis: self
                .font_synthesis
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.font_synthesis.clone()),
            font_size_adjust: self
                .font_size_adjust
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.font_size_adjust.clone()),
            box_decoration_clone: self
                .box_decoration_clone
                .map(|v| v.value)
                .unwrap_or(self.base.box_decoration_clone),
            font_style: self
                .font_style
                .map(|v| v.value)
                .unwrap_or(self.base.font_style),
            font_stretch_pct: self
                .font_stretch_pct
                .map(|v| v.value)
                .unwrap_or(self.base.font_stretch_pct),
            word_spacing_px: self
                .word_spacing_px
                .map(|v| v.value)
                .unwrap_or(self.base.word_spacing_px),
            word_spacing_percent: self
                .word_spacing_percent
                .map(|v| v.value)
                .unwrap_or(self.base.word_spacing_percent),
            text_indent: self
                .text_indent
                .map(|v| v.value)
                .or_else(|| self.base.text_indent.clone()),
            grid_template_columns: self
                .grid_template_columns
                .map(|v| v.value)
                .or_else(|| self.base.grid_template_columns.clone()),
            grid_template_rows: self
                .grid_template_rows
                .map(|v| v.value)
                .or_else(|| self.base.grid_template_rows.clone()),
            grid_column_start: self.grid_column_start.map(|v| v.value).or(self.base.grid_column_start),
            grid_column_span: self.grid_column_span.map(|v| v.value).or(self.base.grid_column_span),
            grid_row_start: self.grid_row_start.map(|v| v.value).or(self.base.grid_row_start),
            grid_row_span: self.grid_row_span.map(|v| v.value).or(self.base.grid_row_span),
            column_count: self.column_count.map(|v| v.value).or(self.base.column_count),
            scroll_snap_align: self
                .scroll_snap_align
                .map(|v| v.value)
                .or(self.base.scroll_snap_align),
            scroll_snap_stop_always: self
                .scroll_snap_stop_always
                .map(|v| v.value)
                .unwrap_or(self.base.scroll_snap_stop_always),
            column_rule_width: self
                .column_rule_width
                .map(|v| v.value)
                .unwrap_or(self.base.column_rule_width),
            column_rule_color: self
                .column_rule_color
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.column_rule_color.clone()),
            overflow_anchor_none: self
                .overflow_anchor_none
                .map(|v| v.value)
                .unwrap_or(self.base.overflow_anchor_none),
            column_fill: self
                .column_fill
                .map(|v| v.value)
                .or(self.base.column_fill),
            flex_row_gap_px: self
                .flex_row_gap_px
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.flex_row_gap_px.clone()),
            scroll_margin_top_px: self
                .scroll_margin_top_px
                .map(|v| v.value)
                .unwrap_or(self.base.scroll_margin_top_px),
            scroll_snap_type_none: self
                .scroll_snap_type_none
                .map(|v| v.value)
                .unwrap_or(self.base.scroll_snap_type_none),
            container_type: self
                .container_type
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.container_type.clone()),
            container_name: self
                .container_name
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.container_name.clone()),
            grid_auto_row_px: self
                .grid_auto_row_px
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.grid_auto_row_px.clone()),
            individual_translate: self
                .individual_translate
                .as_ref()
                .map(|v| v.value)
                .or(self.base.individual_translate),
            individual_rotate: self
                .individual_rotate
                .as_ref()
                .map(|v| v.value)
                .or(self.base.individual_rotate),
            individual_scale: self
                .individual_scale
                .as_ref()
                .map(|v| v.value)
                .or(self.base.individual_scale),
            grid_auto_column_px: self
                .grid_auto_column_px
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.grid_auto_column_px.clone()),
        grid_auto_flow_column: self
            .grid_auto_flow_column
            .map(|v| v.value)
            .unwrap_or(self.base.grid_auto_flow_column),
        grid_auto_flow_dense: self
            .grid_auto_flow_dense
            .map(|v| v.value)
            .unwrap_or(self.base.grid_auto_flow_dense),
            text_underline_offset: self
                .text_underline_offset
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.text_underline_offset.clone()),
            text_decoration_thickness: self
                .text_decoration_thickness
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.text_decoration_thickness.clone()),
            anchor_name: self
                .anchor_name
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.anchor_name.clone()),
            content_visibility: self
                .content_visibility
                .map(|v| v.value)
                .or(self.base.content_visibility),
            position_anchor: self
                .position_anchor
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.position_anchor.clone()),
            offset_path: self
                .offset_path
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.offset_path.clone()),
            offset_distance_px: self
                .offset_distance_px
                .map(|v| v.value)
                .unwrap_or(self.base.offset_distance_px),
            will_change: self
                .will_change
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.will_change.clone()),
        view_transition_name: self
            .view_transition_name
            .map(|v| v.value)
            .unwrap_or_else(|| self.base.view_transition_name.clone()),
            scrollbar_width: self
                .scrollbar_width
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.scrollbar_width.clone()),
            shape_outside: self
                .shape_outside
                .map(|v| v.value)
                .or(self.base.shape_outside),
            cursor: self
                .cursor
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.cursor.clone()),
            user_select: self
                .user_select
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.user_select.clone()),
            caret_color: self
                .caret_color
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.caret_color.clone()),
            resize: self
                .resize
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.resize.clone()),
            break_inside_avoid: self
                .break_inside_avoid
                .map(|v| v.value)
                .unwrap_or(self.base.break_inside_avoid),
            counter_reset: self
                .counter_reset
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.counter_reset.clone()),
            counter_increment: self
                .counter_increment
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.counter_increment.clone()),
            scrollbar_color: self
                .scrollbar_color
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.scrollbar_color.clone()),
            contain_layout: self
                .contain_layout
                .map(|v| v.value)
                .unwrap_or(self.base.contain_layout),
            contain_style: self
                .contain_style
                .map(|v| v.value)
                .unwrap_or(self.base.contain_style),
            contain_paint: self
                .contain_paint
                .map(|v| v.value)
                .unwrap_or(self.base.contain_paint),
            contain_size: self
                .contain_size
                .map(|v| v.value)
                .unwrap_or(self.base.contain_size),
            order: self.order.map(|v| v.value).unwrap_or(self.base.order),
            outline_width_px: self
                .outline_width_px
                .map(|v| v.value)
                .unwrap_or(self.base.outline_width_px),
            outline_style: self
                .outline_style
                .map(|v| v.value)
                .unwrap_or(self.base.outline_style),
            outline_color: self
                .outline_color
                .map(|v| v.value)
                .unwrap_or(self.base.outline_color),
            outline_offset_px: self
                .outline_offset_px
                .map(|v| v.value)
                .unwrap_or(self.base.outline_offset_px),
            list_style_type: self
                .list_style_type
                .map(|v| v.value)
                .unwrap_or(self.base.list_style_type),
            list_style_position: self
                .list_style_position
                .map(|v| v.value)
                .unwrap_or(self.base.list_style_position),
            overflow_wrap: self
                .overflow_wrap
                .map(|v| v.value)
                .unwrap_or(self.base.overflow_wrap),
            word_break: self
                .word_break
                .map(|v| v.value)
                .unwrap_or(self.base.word_break),
            line_break: self
                .line_break
                .map(|v| v.value)
                .unwrap_or(self.base.line_break),
            tab_size_px: self
                .tab_size_px
                .map(|v| v.value)
                .unwrap_or(self.base.tab_size_px),
            tab_size_count: self
                .tab_size_count
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_else(|| self.base.tab_size_count.clone()),
            object_fit: self.object_fit.map(|v| v.value).unwrap_or(self.base.object_fit),
            object_position: self
                .object_position
                .map(|v| v.value)
                .unwrap_or(self.base.object_position),
            margin_auto: self
                .margin_auto
                .map(|v| v.value)
                .unwrap_or(self.base.margin_auto),
            border_width: self
                .border_width
                .map(|v| v.value)
                .unwrap_or(self.base.border_width),
            border_style: self
                .border_style
                .map(|v| v.value)
                .unwrap_or(self.base.border_style),
            border_color: {
                let cascaded = self.border_color.as_ref().map(|v| v.value);
                match &self.border_color_currentcolor {
                    Some(marker) => {
                        let bc_priority =
                            self.border_color.as_ref().map(|v| v.priority);
                        let use_cc = match bc_priority {
                            Some(p) => marker.priority >= p,
                            None => true,
                        };
                        if use_cc {
                            final_color
                        } else {
                            cascaded.unwrap_or(self.base.border_color)
                        }
                    }
                    None => cascaded.unwrap_or(self.base.border_color),
                }
            },
            border_side_colors: self
                .border_side_colors
                .map(|v| v.value)
                .unwrap_or(self.base.border_side_colors),
            border_side_styles: self
                .border_side_styles
                .map(|v| v.value)
                .unwrap_or(self.base.border_side_styles),
            border_radius_px: self
                .border_radius_px
                .map(|v| v.value)
                .unwrap_or(self.base.border_radius_px),
            border_radius_percent: self
                .border_radius_percent
                .map(|v| v.value)
                .unwrap_or(self.base.border_radius_percent),
            aspect_ratio: self
                .aspect_ratio
                .map(|v| v.value)
                .unwrap_or(self.base.aspect_ratio),
            animation_raw: self
                .animation_raw
                .map(|v| v.value)
                .unwrap_or(self.base.animation_raw),
            animation_play_state_paused: self
                .animation_play_state_paused
                .map(|v| v.value)
                .unwrap_or(self.base.animation_play_state_paused),
            accent_color: self
                .accent_color
                .map(|v| v.value)
                .unwrap_or(self.base.accent_color),
            svg_fill: self
                .svg_fill
                .map(|v| v.value)
                .unwrap_or(self.base.svg_fill),
            svg_stroke: self
                .svg_stroke
                .map(|v| v.value)
                .unwrap_or(self.base.svg_stroke),
            svg_stroke_width: self
                .svg_stroke_width
                .map(|v| v.value)
                .unwrap_or(self.base.svg_stroke_width),
            box_shadows: self
                .box_shadows
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.box_shadows.clone()),
            backdrop_blur_px: self
                .backdrop_blur_px
                .map(|v| v.value)
                .unwrap_or(self.base.backdrop_blur_px),
            pointer_events_none: self
                .pointer_events_none
                .map(|v| v.value)
                .unwrap_or(self.base.pointer_events_none),
            z_index: self
                .z_index
                .map(|v| v.value)
                .unwrap_or(self.base.z_index),
            white_space_nowrap: self
                .white_space_nowrap
                .map(|v| v.value)
                .unwrap_or(self.base.white_space_nowrap),
            white_space_pre: self
                .white_space_pre
                .map(|v| v.value)
                .unwrap_or(self.base.white_space_pre),
            white_space_break_spaces: self
                .white_space_break_spaces
                .map(|v| v.value)
                .unwrap_or(self.base.white_space_break_spaces),
            box_sizing: self
                .box_sizing
                .map(|v| v.value)
                .unwrap_or(self.base.box_sizing),
            transition_opacity_s: self
                .transition_opacity_s
                .map(|v| v.value)
                .unwrap_or(self.base.transition_opacity_s),
            transition_opacity: self
                .transition_opacity
                .map(|v| v.value)
                .unwrap_or(self.base.transition_opacity),
            transition_bg_color: self
                .transition_bg_color
                .map(|v| v.value)
                .unwrap_or(self.base.transition_bg_color),
            transition_color: self
                .transition_color
                .map(|v| v.value)
                .unwrap_or(self.base.transition_color),
            transition_transform: self
                .transition_transform
                .map(|v| v.value)
                .unwrap_or(self.base.transition_transform),
            transition_box_shadow: self
                .transition_box_shadow
                .map(|v| v.value)
                .unwrap_or(self.base.transition_box_shadow),
            transition_timing: self
                .transition_timing
                .map(|v| v.value)
                .unwrap_or(self.base.transition_timing),
            transition_delay_s: self
                .transition_delay_s
                .map(|v| v.value)
                .unwrap_or(self.base.transition_delay_s),
            overflow_hidden: self
                .overflow_hidden
                .map(|v| v.value)
                .unwrap_or(self.base.overflow_hidden),
            overflow_scroll: self
                .overflow_scroll
                .map(|v| v.value)
                .unwrap_or(self.base.overflow_scroll),
            animation: None,
            padding: self.padding.map(|v| v.value).unwrap_or(self.base.padding),
            width_px: self.width_px.map(|v| v.value).unwrap_or(self.base.width_px),
            min_width_px: self
                .min_width_px
                .map(|v| v.value)
                .unwrap_or(self.base.min_width_px),
            max_width_px: self
                .max_width_px
                .map(|v| v.value)
                .unwrap_or(self.base.max_width_px),
            height_px: {
                let px = self
                    .height_px
                    .as_ref()
                    .map(|v| v.value)
                    .unwrap_or(self.base.height_px);
                match &self.height_em {
                    Some(em) => {
                        let px_priority =
                            self.height_px.as_ref().map(|v| v.priority);
                        let use_em = match px_priority {
                            Some(p) => em.priority >= p,
                            None => true,
                        };
                        if use_em {
                            Some((em.value * font_size_px as f32).round() as i32)
                        } else {
                            px
                        }
                    }
                    None => px,
                }
            },
            height_percent: self
                .height_percent
                .map(|v| v.value)
                .unwrap_or(self.base.height_percent),
            max_height_px: self
                .max_height_px
                .map(|v| v.value)
                .unwrap_or(self.base.max_height_px),
            min_height_px: self
                .min_height_px
                .map(|v| v.value)
                .unwrap_or(self.base.min_height_px),
            flex_justify_content: self
                .flex_justify_content
                .map(|v| v.value)
                .unwrap_or(self.base.flex_justify_content),
            flex_align_items: self
                .flex_align_items
                .map(|v| v.value)
                .unwrap_or(self.base.flex_align_items),
            flex_align_self: self
                .flex_align_self
                .as_ref()
                .map(|v| v.value)
                .or_else(|| self.base.flex_align_self.clone()),
            flex_justify_self: self
                .flex_justify_self
                .map(|v| v.value)
                .or(self.base.flex_justify_self),
            flex_align_content: self
                .flex_align_content
                .map(|v| v.value)
                .unwrap_or(self.base.flex_align_content),
            flex_direction: self
                .flex_direction
                .map(|v| v.value)
                .unwrap_or(self.base.flex_direction),
            flex_wrap: self
                .flex_wrap
                .map(|v| v.value)
                .unwrap_or(self.base.flex_wrap),
            flex_grow: self
                .flex_grow
                .map(|v| v.value)
                .unwrap_or(self.base.flex_grow),
            flex_shrink: self
                .flex_shrink
                .map(|v| v.value)
                .unwrap_or(self.base.flex_shrink),
            flex_basis_px: self
                .flex_basis_px
                .map(|v| v.value)
                .unwrap_or(self.base.flex_basis_px),
            flex_gap_px: self
                .flex_gap_px
                .map(|v| v.value)
                .unwrap_or(self.base.flex_gap_px),
            transform: self.transform.map(|v| v.value).unwrap_or_default(),
            transform_origin: self
                .transform_origin
                .map(|v| v.value)
                .unwrap_or((
                    CssLength::Percent(50.0),
                    CssLength::Percent(50.0),
                )),
            transform_box: self
                .transform_box
                .map(|v| v.value)
                .unwrap_or(TransformBox::BorderBox),
            clip_path: self
                .clip_path
                .map(|v| v.value)
                .unwrap_or_else(|| self.base.clip_path.clone()),
            overflow_x_hidden: None,
            overflow_y_hidden: None,
        }
    }

    pub(super) fn apply_presentational_hints(
        &mut self,
        element: &Element,
        parent_tag: Option<&str>,
    ) {
        let priority = CascadePriority {
            specificity: CascadeSpecificity {
                inline: 0,
                ids: 0,
                classes: 0,
                tags: 0,
            },
            order: 0,
            important: false,
        };

        // The hidden attribute is a presentational hint for `display: none`
        // (every UA stylesheet's `[hidden]` rule). It is overridable by author
        // CSS because it carries no specificity here -- same as the body
        // margin and other hints. `hidden="until-found"` keeps the content
        // searchable and is NOT display:none, so it is excluded.
        match element.attributes.get("hidden") {
            Some(value) if value.trim().eq_ignore_ascii_case("until-found") => {}
            Some(_) => self.apply_display(Display::None, priority),
            None => {}

        }
// input[type=hidden i] { display: none !important } (rendering
// 15.3.1): the hidden inputs are never rendered, regardless of the
// author CSS (the !important in the spec).
if element.name == "input" {
    if let Some(t) = element.attributes.get("type") {
        if t.trim().eq_ignore_ascii_case("hidden") {
            self.apply_display(crate::style::Display::None, priority);
        }
    }
}

        if element.name == "body" {
            self.apply_margin(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(8),
                    right: crate::style::CssLength::Px(8),
                    bottom: crate::style::CssLength::Px(8),
                    left: crate::style::CssLength::Px(8),
                },
                priority,
            );
        }

        if matches!(element.name.as_str(), "b" | "strong") {
            self.apply_bold(true, priority);

        }
// th { font-weight: bold } (rendering 15.3.8).
if element.name == "th" {
self.apply_bold(true, priority);
}

// td, th { padding: 1px } (rendering 15.3.8).
if matches!(element.name.as_str(), "td" | "th") {
self.apply_padding(
crate::style::CssEdges {
top: crate::style::CssLength::Px(1),
right: crate::style::CssLength::Px(1),
bottom: crate::style::CssLength::Px(1),
left: crate::style::CssLength::Px(1),
},
priority,
);
}

        // Relative font sizes (rendering 15.4.x): `big { font-size: larger }`
        // and `small { font-size: smaller }` — 1.2x / 0.83x of the 16px base.
        // `sub`/`sup` share the smaller size.
        if element.name == "big" {
            self.apply_font_size_px(20, priority);
        }
        if matches!(element.name.as_str(), "small" | "sub" | "sup") {
            self.apply_font_size_px(13, priority);
        }

        // `ins, u { text-decoration: underline }` (rendering 15.4.x).
        if matches!(element.name.as_str(), "u" | "ins") {
            self.apply_underline(true, priority);
        }

        // `s, strike, del { text-decoration: line-through }` (rendering 15.4.x).
        if matches!(element.name.as_str(), "s" | "strike" | "del") {
            self.apply_line_through(true, priority);
        }

        // `code, kbd, samp, tt { font-family: monospace }` (rendering 15.4.x).
        if matches!(element.name.as_str(), "code" | "kbd" | "samp" | "tt") {
            self.apply_font_family(crate::style::FontFamily::Monospace, priority);
        }

        // `pre, xmp, listing, plaintext { font-family: monospace; }` and the
        // 15.4.x rule that `pre` preserves white space. HTML 18.3.3 makes
        // xmp, listing and plaintext equivalent to pre for rendering, so they
        // carry the same defaults. (acronym is equivalent to abbr the same
        // way; abbr has no presentational default of its own, so nothing to
        // apply there.)
        if matches!(element.name.as_str(), "pre" | "xmp" | "listing" | "plaintext") {
            self.apply_font_family(crate::style::FontFamily::Monospace, priority);
            self.apply_white_space_nowrap(true, priority);
            self.apply_white_space_pre(true, priority);
        }

// address { font-style: italic } (rendering 15.3.3).
if element.name == "address" {
    self.apply_font_style(crate::style::FontStyle::Italic, priority);
}

// cite, dfn, em, i, var { font-style: italic } (rendering 15.3.4).
if matches!(element.name.as_str(), "cite" | "dfn" | "em" | "i" | "var") {
    self.apply_font_style(crate::style::FontStyle::Italic, priority);
}

// iframe { border: 2px inset } (rendering 15.4.1).
if element.name == "iframe" {
    self.apply_border_style(crate::style::BorderStyle::Inset, priority);
    self.apply_border_width(
        Edges {
            top: 2,
            right: 2,
            bottom: 2,
            left: 2,
        },
        priority,
    );
}

// rendering 15.5.5: details/summary.
if element.name == "summary" {
    // details > summary:first-of-type { display: list-item; ... } —
    // the marker glyph (disclosure-closed) is the follow-up; the
    // layout treats list-item as block.
    self.apply_display(crate::style::Display::ListItem, priority);
}

// rendering 15.3.5: [dir] maps to the direction property.
if let Some(dir) = element.attributes.get("dir") {
    match dir.trim().to_ascii_lowercase().as_str() {
        "ltr" => self.apply_direction(crate::style::Direction::Ltr, priority),
        "rtl" => self.apply_direction(crate::style::Direction::Rtl, priority),
        _ => {}
    }
}


// rendering 15.3.7: the lists' UA defaults.
if element.name == "li" {
    self.apply_display(crate::style::Display::ListItem, priority);
}
if element.name == "ol" {
    self.apply_list_style_type(crate::style::ListStyleType::Decimal, priority);
}

// rendering 15.3.7's presentational hints: the list type attributes.
if matches!(element.name.as_str(), "ol" | "li") {
    if let Some(ty) = element.attributes.get("type") {
        let lst = match ty.trim().to_ascii_lowercase().as_str() {
            "1" => Some(crate::style::ListStyleType::Decimal),
            "a" => Some(crate::style::ListStyleType::LowerAlpha),
            "A" => Some(crate::style::ListStyleType::UpperAlpha),
            "i" => Some(crate::style::ListStyleType::LowerRoman),
            "I" => Some(crate::style::ListStyleType::UpperRoman),
            _ => None,
        };
        if let Some(lst) = lst {
            self.apply_list_style_type(lst, priority);
        }
    }
}
if matches!(element.name.as_str(), "ul" | "li") {
    if let Some(ty) = element.attributes.get("type") {
        let lst = match ty.trim().to_ascii_lowercase().as_str() {
            "disc" => Some(crate::style::ListStyleType::Disc),
            "circle" => Some(crate::style::ListStyleType::Circle),
            "square" => Some(crate::style::ListStyleType::Square),
            _ => None,
        };
        if let Some(lst) = lst {
            self.apply_list_style_type(lst, priority);
        }
    }
}


        // `mark { background: yellow; color: black }` (rendering 15.4.x).
        if element.name == "mark" {
            self.apply_background_color(
                Some(Color {
                    r: 0xff,
                    g: 0xff,
                    b: 0x00,
                    a: 0xff,
                }),
                priority,
            );
            self.apply_color(
                Color {
                    r: 0x00,
                    g: 0x00,
                    b: 0x00,
                    a: 0xff,
                },
                priority,
            );
        }

        // `rp` provides parentheses only for user agents that cannot render ruby
        // (HTML 4.5.12): as a child of ruby it represents nothing.
        if element.name == "rp" && parent_tag == Some("ruby") {
            self.apply_display(crate::style::Display::None, priority);
        }

        // `source` (HTML 4.8.2) is a resource hint: it never renders anything
        // itself regardless of the parent (picture, video or audio).
        if element.name == "source" {
            self.apply_display(crate::style::Display::None, priority);
        }

        // Headings (rendering 15.3.6): bold, with the specified default font
        // size and vertical margins. Values are the spec's em sizes applied to
        // the 16px base font; author CSS overrides them (no specificity).
        let heading_size = match element.name.as_str() {
            // (font size px, vertical margin px) -- the spec's em values
            // applied to each level's own font size.
            "h1" => Some((32, 21)), // 2.00em, 0.67em
            "h2" => Some((24, 20)), // 1.50em, 0.83em
            "h3" => Some((19, 19)), // 1.17em, 1.00em
            "h4" => Some((16, 21)), // 1.00em, 1.33em
            "h5" => Some((13, 22)), // 0.83em, 1.67em
            "h6" => Some((11, 26)), // 0.67em, 2.33em
            _ => None,
        };
        if let Some((font_size, margin_y)) = heading_size {
            self.apply_bold(true, priority);
            self.apply_font_size_px(font_size, priority);
            self.apply_margin(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(margin_y),
                    right: crate::style::CssLength::Px(0),
                    bottom: crate::style::CssLength::Px(margin_y),
                    left: crate::style::CssLength::Px(0),
                },
                priority,
            );
        }

        // Default block margins (rendering 15.3.x): `blockquote, figure,
        // listing, p, plaintext, pre, xmp { margin-block: 1em }` with the
        // 16px base font; blockquote and figure add 40px inline margins.
        let default_margin = match element.name.as_str() {
            "blockquote" => Some((16, 40)),
            "figure" => Some((16, 40)),
            "p" | "listing" | "plaintext" | "pre" | "xmp" => Some((16, 0)),
            _ => None,
        };
        if let Some((margin_y, margin_x)) = default_margin {
            self.apply_margin(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(margin_y),
                    right: crate::style::CssLength::Px(margin_x),
                    bottom: crate::style::CssLength::Px(margin_y),
                    left: crate::style::CssLength::Px(margin_x),
                },
                priority,
            );
        }

        // hr (rendering 15.x): a 1px gray inset line, centred, with 0.5em
        // vertical margins. The border is what actually paints the rule, so
        // the box needs a non-zero height for the border path to engage.
        // Lists (rendering 15.3.7): dir, dl, menu, ol, ul carry 40px of inline-start
        // indentation; the items themselves hang inside it.
        if matches!(element.name.as_str(), "menu" | "ol" | "ul" | "dir") {
            self.apply_padding(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(0),
                    right: crate::style::CssLength::Px(0),
                    bottom: crate::style::CssLength::Px(0),
                    left: crate::style::CssLength::Px(40),
                },
                priority,
            );
        }

        // Description lists: `dir, dl, menu, ol, ul { margin-block: 1em }` and
        // each `dd` is indented 40px inline-start.
        if element.name == "dl" {
            self.apply_margin(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(16),
                    right: crate::style::CssLength::Px(0),
                    bottom: crate::style::CssLength::Px(16),
                    left: crate::style::CssLength::Px(0),
                },
                priority,
            );
        }
        if element.name == "dd" {
            self.apply_margin(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(0),
                    right: crate::style::CssLength::Px(0),
                    bottom: crate::style::CssLength::Px(0),
                    left: crate::style::CssLength::Px(40),
                },
                priority,
            );
        }

        if element.name == "hr" {
            self.apply_border_style(crate::style::BorderStyle::Solid, priority);
            self.apply_border_width(
                Edges {
                    top: 1,
                    right: 0,
                    bottom: 0,
                    left: 0,
                },
                priority,
            );
            self.apply_border_color(
                Color {
                    r: 0x80,
                    g: 0x80,
                    b: 0x80,
                    a: 255,
                },
                priority,
            );
            self.apply_margin(
                crate::style::CssEdges {
                    top: crate::style::CssLength::Px(8),
                    right: crate::style::CssLength::Px(0),
                    bottom: crate::style::CssLength::Px(8),
                    left: crate::style::CssLength::Px(0),
                },
                priority,
            );
            self.apply_height(Some(1), priority);
        }

        if element.name == "center" {
            self.apply_text_align(TextAlign::Center, priority);
        }

        if element.name == "td" && element.attributes.get("align").is_none() {
            self.apply_text_align(TextAlign::Left, priority);
        }

        if element.name == "font" {
            if let Some(color) = element.attributes.get("color").and_then(parse_css_color) {
                self.apply_color(color, priority);
            }
        }

        if let Some(bg) = element
            .attributes
            .get("bgcolor")
            .and_then(Color::from_css_hex)
        {
            self.apply_background_color(Some(bg), priority);
        }

// The body's presentational attributes (rendering 15.3.2): the
// text/link colors and the margin attrs.
if element.name == "body" {
    if let Some(col) = element.attributes.get("text").and_then(Color::from_css_hex) {
        self.apply_color(col, priority);
    }
    if let Some(col) = element.attributes.get("link").and_then(Color::from_css_hex) {
        // The link color: applied as the body's base color (the
        // a:link-specific styling is the follow-up).
        self.apply_color(col, priority);
    }
    if let Some(px) = element.attributes.get("topmargin").and_then(parse_html_length_px) {
        self.apply_margin(
            crate::style::CssEdges {
                top: crate::style::CssLength::Px(px),
                ..crate::style::CssEdges::ZERO
            },
            priority,
        );
    }
    if let Some(px) = element.attributes.get("leftmargin").and_then(parse_html_length_px) {
        self.apply_margin(
            crate::style::CssEdges {
                left: crate::style::CssLength::Px(px),
                ..crate::style::CssEdges::ZERO
            },
            priority,
        );
    }

}

        if let Some(width) = element
            .attributes
            .get("width")
            .and_then(parse_html_length_px)
        {
            self.apply_width(Some(CssLength::Px(width)), priority);
        }

        if let Some(height) = element
            .attributes
            .get("height")
            .and_then(parse_html_length_px)
        {
            self.apply_height(Some(height), priority);
        }

        if let Some(align) = element.attributes.get("align") {
            let align = match align.trim().to_ascii_lowercase().as_str() {
                "left" => Some(TextAlign::Left),
                "center" => Some(TextAlign::Center),
                "right" => Some(TextAlign::Right),
                _ => None,
            };
            if let Some(align) = align {
                self.apply_text_align(align, priority);
            }
}

        }

    pub(super) fn apply_matched_custom_properties(&mut self, matched: &[MatchedRule<'_>]) {
        for matched in matched {
            for decl in &matched.rule.declarations {
                if !decl.name.starts_with("--") {
                    continue;
                }
                let priority = CascadePriority {
                    specificity: CascadeSpecificity::from_selector(matched.specificity),
                    order: matched.order,
                    important: decl.important,
                };
                custom_properties::apply_custom_property_declaration(
                    &mut self.custom_properties_declared,
                    &decl.name,
                    &decl.value,
                    priority,
                );
            }
        }
    }

    pub(super) fn apply_inline_style_custom_properties(&mut self, element: &Element) {
        let Some(style_attr) = element.attributes.style.as_deref() else {
            return;
        };

        for decl in crate::css::parse_inline_declarations(style_attr) {
            if !decl.name.starts_with("--") {
                continue;
            }
            let priority = CascadePriority {
                specificity: CascadeSpecificity {
                    inline: 1,
                    ids: 0,
                    classes: 0,
                    tags: 0,
                },
                order: u32::MAX,
                important: decl.important,
            };
            custom_properties::apply_custom_property_declaration(
                &mut self.custom_properties_declared,
                &decl.name,
                &decl.value,
                priority,
            );
        }
    }

    pub(super) fn finalize_custom_properties(&mut self) {
        self.custom_properties =
            CustomProperties::merge(&self.base.custom_properties, &self.custom_properties_declared);
    }

    pub(super) fn apply_matched_styles(&mut self, matched: &[MatchedRule<'_>]) {
        for matched in matched {
            let bg_diag = std::env::var_os("OAB_BG_DIAG").is_some();
            if bg_diag {
                let sel = matched
                    .rule
                    .selectors
                    .first()
                    .map(|s| {
                        s.parts
                            .iter()
                            .map(|p| {
                                p.tag
                                    .clone()
                                    .or_else(|| p.id.clone())
                                    .or_else(|| p.classes.first().cloned())
                                    .unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join(">")
                    })
                    .unwrap_or_default();
                eprintln!("[bgdiag] rule sel={} spec=({},{},{}) order={}",
                    sel,
                    matched.specificity.ids,
                    matched.specificity.classes,
                    matched.specificity.tags,
                    matched.order);
            }
            for decl in &matched.rule.declarations {
                if decl.name.starts_with("--") {
                    continue;
                }
                if bg_diag && (decl.name.contains("background") || decl.name == "color") {
                    eprintln!("  [bgdiag]   decl {}={}", decl.name, &decl.value[..decl.value.len().min(50)]);
                }
                let priority = CascadePriority {
                    specificity: CascadeSpecificity::from_selector(matched.specificity),
                    order: matched.order,
                    important: decl.important,
                };
                declarations::apply_declaration(self, &decl.name, &decl.value, priority);
            }
        }
    }

    pub(super) fn apply_inline_style(&mut self, element: &Element) {
        let Some(style_attr) = element.attributes.style.as_deref() else {
            return;
        };

        for decl in crate::css::parse_inline_declarations(style_attr) {
            if decl.name.starts_with("--") {
                continue;
            }
            let priority = CascadePriority {
                specificity: CascadeSpecificity {
                    inline: 1,
                    ids: 0,
                    classes: 0,
                    tags: 0,
                },
                order: u32::MAX,
                important: decl.important,
            };
            declarations::apply_declaration(self, &decl.name, &decl.value, priority);
        }
    }

    pub(super) fn resolve_vars<'a>(&'a self, value: &'a str) -> Option<std::borrow::Cow<'a, str>> {
        self.custom_properties.resolve_vars(value)
    }

    pub(super) fn apply_display(&mut self, value: Display, priority: CascadePriority) {
        apply_cascade(&mut self.display, value, priority);
    }

    pub(super) fn apply_visibility(&mut self, value: Visibility, priority: CascadePriority) {
        apply_cascade(&mut self.visibility, value, priority);
    }

    pub(super) fn apply_position(&mut self, value: Position, priority: CascadePriority) {
        apply_cascade(&mut self.position, value, priority);
    }

    pub(super) fn apply_float(&mut self, value: Float, priority: CascadePriority) {
        apply_cascade(&mut self.float, value, priority);
    }

    pub(super) fn apply_clear(&mut self, value: Clear, priority: CascadePriority) {
        apply_cascade(&mut self.clear, value, priority);
    }

    pub(super) fn apply_clip_rect(
        &mut self,
        value: [Option<i32>; 4],
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.clip_rect, value, priority);
    }

    pub(super) fn apply_unicode_bidi(&mut self, value: crate::style::UnicodeBidi, priority: CascadePriority) {
        apply_cascade(&mut self.unicode_bidi, value, priority);
    }

    pub(super) fn apply_writing_mode(&mut self, value: crate::style::WritingMode, priority: CascadePriority) {
        apply_cascade(&mut self.writing_mode, value, priority);
    }

    pub(super) fn apply_text_orientation(&mut self, value: crate::style::TextOrientation, priority: CascadePriority) {
        apply_cascade(&mut self.text_orientation, value, priority);
    }

    pub(super) fn apply_text_combine_upright(&mut self, value: crate::style::TextCombineUpright, priority: CascadePriority) {
        apply_cascade(&mut self.text_combine_upright, value, priority);
    }

    pub(super) fn apply_text_overflow(&mut self, value: crate::style::TextOverflow, priority: CascadePriority) {
        apply_cascade(&mut self.text_overflow, value, priority);
    }

    pub(super) fn apply_underline_position(&mut self, value: crate::style::UnderlinePosition, priority: CascadePriority) {
        apply_cascade(&mut self.underline_position, value, priority);
    }

    pub(super) fn apply_text_emphasis_mark(&mut self, value: Option<String>, _priority: CascadePriority) {
        if value.is_some() || self.text_emphasis_mark.is_none() {
            self.text_emphasis_mark = value;
        }
    }

    pub(super) fn apply_text_emphasis_color(&mut self, value: crate::geom::Color, _priority: CascadePriority) {
        self.text_emphasis_color = Some(value);
    }

    pub(super) fn apply_text_emphasis_under(&mut self, value: bool, _priority: CascadePriority) {
        self.text_emphasis_under = Some(value);
    }

    pub(super) fn apply_quotes(
        &mut self,
        value: Vec<(String, String)>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.quotes, value, priority);
    }

    pub(super) fn apply_top(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.top_px, value, priority);
    }

    pub(super) fn apply_right(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.right_px, value, priority);
    }

    pub(super) fn apply_bottom(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.bottom_px, value, priority);
    }

    pub(super) fn apply_left(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.left_px, value, priority);
    }

    pub(super) fn apply_opacity(&mut self, value: u8, priority: CascadePriority) {
        apply_cascade(&mut self.opacity, value, priority);
    }

    /// Resolves a <color> value for any color-taking property: `currentcolor`
    /// (css-color-4 section 6.4) resolves against the cascade base's color;
    /// everything else goes through the shared parser.
    pub(super) fn resolve_color_value(&self, value: &str) -> Option<Color> {
        if value.trim().eq_ignore_ascii_case("currentcolor") {
            // The element's own color declaration wins (declarations cascade
            // in source order); otherwise the inherited color.
            let current = self
                .color
                .as_ref()
                .map(|v| v.value)
                .unwrap_or(self.base.color);
            return Some(current);
        }
        super::parse::parse_css_color(value)
    }

    /// The inherited color (css-cascade-4 section 7.3: inherit/unset on an
    /// inherited property take the parent's cascaded value).
    pub(super) fn inherited_color(&self) -> Color {
        self.base.color
    }

    /// The parent's computed float (css-cascade-4 section 7.3: `inherit`
    /// on a non-inherited property takes the parent's value — the acid2's
    /// nested-float teeth need `span em { float: inherit }` to float the
    /// em with its span).
    pub(super) fn inherited_float(&self) -> Float {
        self.parent_float
    }

    pub(super) fn apply_color(&mut self, value: Color, priority: CascadePriority) {
        apply_cascade(&mut self.color, value, priority);
    }

    pub(super) fn apply_width_keyword(
        &mut self,
        value: Option<crate::style::SizeKeyword>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.width_keyword, value, priority);
    }

    pub(super) fn apply_min_width_keyword(
        &mut self,
        value: Option<crate::style::SizeKeyword>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.min_width_keyword, value, priority);
    }

    pub(super) fn apply_height_keyword(
        &mut self,
        value: Option<crate::style::SizeKeyword>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.height_keyword, value, priority);
    }

    pub(super) fn apply_max_width_keyword(
        &mut self,
        value: Option<crate::style::SizeKeyword>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.max_width_keyword, value, priority);
    }

    pub(super) fn apply_background_position_px(
        &mut self,
        value: (f32, f32),
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_position_px, value, priority);
    }

    pub(super) fn apply_background_position(
        &mut self,
        value: (f32, f32),
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_position, value, priority);
    }

    pub(super) fn apply_background_clip(
        &mut self,
        value: crate::style::BackgroundBox,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_clip, value, priority);
    }

    pub(super) fn apply_background_origin(
        &mut self,
        value: crate::style::BackgroundBox,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_origin, value, priority);
    }

    pub(super) fn apply_background_size(
        &mut self,
        value: crate::style::BackgroundSize,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_size, value, priority);
    }

    pub(super) fn apply_background_image_url(
        &mut self,
        value: Option<String>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_image_url, value, priority);
    }

    pub(super) fn apply_font_record(&mut self, field: FontRecord, value: String, priority: CascadePriority) {
        match field {
            FontRecord::Variant => apply_cascade(&mut self.font_variant, value, priority),
            FontRecord::Kerning => apply_cascade(&mut self.font_kerning, value, priority),
            FontRecord::Features => {
                apply_cascade(&mut self.font_feature_settings, value, priority)
            }
            FontRecord::Synthesis => apply_cascade(&mut self.font_synthesis, value, priority),
            FontRecord::SizeAdjust => {
                apply_cascade(&mut self.font_size_adjust, value, priority)
            }
        }
    }

    pub(super) fn apply_orphans(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.orphans, value, priority);
    }

    pub(super) fn apply_widows(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.widows, value, priority);
    }

    pub(super) fn apply_box_decoration_clone(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.box_decoration_clone, value, priority);
    }

    pub(super) fn apply_border_image(
        &mut self,
        value: Option<crate::style::BorderImageState>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.border_image, value, priority);
    }

    pub(super) fn apply_background_attachment(
        &mut self,
        value: crate::style::BackgroundAttachment,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_attachment, value, priority);
    }

    pub(super) fn apply_background_repeat(
        &mut self,
        value: crate::style::BackgroundRepeat,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_repeat, value, priority);
    }

    pub(super) fn apply_word_break(
        &mut self,
        value: crate::style::WordBreak,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.word_break, value, priority);
    }

    pub(super) fn apply_line_break(&mut self, value: crate::style::LineBreakStyle, priority: CascadePriority) {
        apply_cascade(&mut self.line_break, value, priority);
    }

    pub(super) fn apply_outline_width(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.outline_width_px, value, priority);
    }

    pub(super) fn apply_outline_style(
        &mut self,
        value: crate::style::OutlineStyle,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.outline_style, value, priority);
    }

    pub(super) fn apply_outline_color(&mut self, value: Color, priority: CascadePriority) {
        apply_cascade(&mut self.outline_color, value, priority);
    }

    pub(super) fn apply_outline_offset(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.outline_offset_px, value, priority);
    }

    pub(super) fn apply_list_style_type(
        &mut self,
        value: crate::style::ListStyleType,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.list_style_type, value, priority);
    }

    pub(super) fn apply_list_style_position(
        &mut self,
        value: crate::style::ListStylePosition,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.list_style_position, value, priority);
    }

    pub(super) fn apply_order(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.order, value, priority);
    }

    pub(super) fn apply_overflow_wrap(
        &mut self,
        value: crate::style::OverflowWrap,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.overflow_wrap, value, priority);
    }

pub(super) fn apply_font_style(
    &mut self,
    value: crate::style::FontStyle,
    priority: CascadePriority,
) {
    apply_cascade(&mut self.font_style, value, priority);
}

pub(super) fn apply_direction(
    &mut self,
    value: crate::style::Direction,
    priority: CascadePriority,
) {
    apply_cascade(&mut self.direction, value, priority);
}


    pub(super) fn apply_font_stretch(&mut self, value: u16, priority: CascadePriority) {
        apply_cascade(&mut self.font_stretch_pct, value, priority);
    }

    pub(super) fn apply_counter_reset(
        &mut self,
        value: Vec<(String, i32)>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.counter_reset, value, priority);
    }

    pub(super) fn apply_counter_increment(
        &mut self,
        value: Vec<(String, i32)>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.counter_increment, value, priority);
    }

    pub(super) fn apply_cursor(&mut self, value: Option<String>, priority: CascadePriority) {
        apply_cascade(&mut self.cursor, value, priority);
    }

    pub(super) fn apply_user_select(&mut self, value: Option<bool>, priority: CascadePriority) {
        apply_cascade(&mut self.user_select, value, priority);
    }

    pub(super) fn apply_caret_color(&mut self, value: Option<Color>, priority: CascadePriority) {
        apply_cascade(&mut self.caret_color, value, priority);
    }

    pub(super) fn apply_break_inside(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.break_inside_avoid, value, priority);
    }

    pub(super) fn apply_resize(&mut self, value: Option<String>, priority: CascadePriority) {
        apply_cascade(&mut self.resize, value, priority);
    }

    pub(super) fn apply_shape_outside(
        &mut self,
        value: crate::style::ShapeOutside,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.shape_outside, value, priority);
    }

    pub(super) fn apply_scrollbar_width(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.scrollbar_width, value, priority);
    }

    pub(super) fn apply_scrollbar_color(
        &mut self,
        value: Option<(Color, Color)>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.scrollbar_color, value, priority);
    }

    pub(super) fn apply_will_change(&mut self, value: Vec<String>, priority: CascadePriority) {
        apply_cascade(&mut self.will_change, value, priority);
    }


pub(super) fn apply_view_transition_name(
    &mut self,
    value: Option<String>,
    priority: CascadePriority,
) {
    apply_cascade(&mut self.view_transition_name, value, priority);
}
    pub(super) fn apply_offset_path(
        &mut self,
        value: Option<Vec<(f32, f32)>>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.offset_path, value, priority);
    }

    pub(super) fn apply_offset_distance(&mut self, value: f32, priority: CascadePriority) {
        apply_cascade(&mut self.offset_distance_px, value, priority);
    }

    pub(super) fn apply_content_visibility(
        &mut self,
        value: crate::style::ContentVisibility,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.content_visibility, value, priority);
    }

    pub(super) fn apply_anchor_name(&mut self, value: Option<String>, priority: CascadePriority) {
        apply_cascade(&mut self.anchor_name, value, priority);
    }

    pub(super) fn apply_position_anchor(&mut self, value: Option<String>, priority: CascadePriority) {
        apply_cascade(&mut self.position_anchor, value, priority);
    }

    pub(super) fn apply_text_underline_offset(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.text_underline_offset, value, priority);
    }

    pub(super) fn apply_text_decoration_thickness(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.text_decoration_thickness, value, priority);
    }

    pub(super) fn apply_individual_translate(&mut self, x: i32, y: i32, priority: CascadePriority) {
        apply_cascade(&mut self.individual_translate, (x, y), priority);
    }

    pub(super) fn apply_individual_rotate(&mut self, radians: f32, priority: CascadePriority) {
        apply_cascade(&mut self.individual_rotate, radians, priority);
    }

    pub(super) fn apply_individual_scale(&mut self, x: f32, y: f32, priority: CascadePriority) {
        apply_cascade(&mut self.individual_scale, (x, y), priority);
    }

    pub(super) fn apply_grid_auto_rows(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.grid_auto_row_px, value, priority);
    }

    pub(super) fn apply_grid_auto_columns(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.grid_auto_column_px, value, priority);
    }

pub(super) fn apply_grid_auto_flow_column(&mut self, value: bool, priority: CascadePriority) {
    apply_cascade(&mut self.grid_auto_flow_column, value, priority);
}

pub(super) fn apply_grid_auto_flow_dense(&mut self, value: bool, priority: CascadePriority) {
    apply_cascade(&mut self.grid_auto_flow_dense, value, priority);
}

    pub(super) fn apply_container_type(
        &mut self,
        value: Option<crate::style::ContainerType>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.container_type, value, priority);
    }

    pub(super) fn apply_container_name(&mut self, value: Option<String>, priority: CascadePriority) {
        apply_cascade(&mut self.container_name, value, priority);
    }

    pub(super) fn apply_scroll_snap_type(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.scroll_snap_type_none, value, priority);
    }

    pub(super) fn apply_scroll_margin_top(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.scroll_margin_top_px, value, priority);
    }

    pub(super) fn apply_flex_row_gap(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.flex_row_gap_px, value, priority);
    }

    pub(super) fn apply_column_fill(
        &mut self,
        value: crate::style::ColumnFill,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.column_fill, value, priority);
    }

    pub(super) fn apply_overflow_anchor(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.overflow_anchor_none, value, priority);
    }

    pub(super) fn apply_column_rule_width(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.column_rule_width, value, priority);
    }

    pub(super) fn apply_column_rule_color(
        &mut self,
        value: Option<Color>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.column_rule_color, value, priority);
    }

    pub(super) fn apply_scroll_snap_stop(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.scroll_snap_stop_always, value, priority);
    }

    pub(super) fn apply_scroll_snap_align(
        &mut self,
        value: crate::style::ScrollSnapAlign,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.scroll_snap_align, value, priority);
    }

    pub(super) fn apply_scroll_snap_align_none(&mut self, priority: CascadePriority) {
        let _ = priority;
        self.scroll_snap_align = None;
    }
    pub(super) fn apply_containment(
        &mut self,
        layout: bool,
        style: bool,
        paint: bool,
        size: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.contain_layout, layout, priority);
        apply_cascade(&mut self.contain_style, style, priority);
        apply_cascade(&mut self.contain_paint, paint, priority);
        apply_cascade(&mut self.contain_size, size, priority);
    }

    pub(super) fn apply_column_count(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.column_count, value.max(1), priority);
    }

    pub(super) fn apply_grid_column_start(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.grid_column_start, value, priority);
    }

    pub(super) fn apply_grid_column_span(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.grid_column_span, value.max(1), priority);
    }

    pub(super) fn apply_grid_row_start(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.grid_row_start, value, priority);
    }

    pub(super) fn apply_grid_row_span(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.grid_row_span, value.max(1), priority);
    }

    pub(super) fn apply_grid_template_columns(
        &mut self,
        value: Vec<crate::style::GridTrack>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.grid_template_columns, value, priority);
    }

    pub(super) fn apply_grid_template_rows(
        &mut self,
        value: Vec<crate::style::GridTrack>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.grid_template_rows, value, priority);
    }

    pub(super) fn apply_text_indent(&mut self, value: CssLength, priority: CascadePriority) {
        apply_cascade(&mut self.text_indent, value, priority);
    }

    pub(super) fn apply_word_spacing(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.word_spacing_px, value, priority);
    }

    pub(super) fn apply_word_spacing_percent(
        &mut self,
        value: Option<f32>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.word_spacing_percent, value, priority);
    }

    pub(super) fn apply_tab_size_px(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.tab_size_px, value, priority);
    }

    pub(super) fn apply_tab_size_count(
        &mut self,
        value: Option<i32>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.tab_size_count, value, priority);
    }

    pub(super) fn apply_object_fit(
        &mut self,
        value: crate::style::ObjectFit,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.object_fit, value, priority);
    }

    pub(super) fn apply_object_position(
        &mut self,
        value: (f32, f32),
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.object_position, value, priority);
    }

    pub(super) fn apply_background_color(&mut self, value: Option<Color>, priority: CascadePriority) {
        apply_cascade(&mut self.background_color, value, priority);
    }

    pub(super) fn apply_background_gradient(
        &mut self,
        value: Option<LinearGradient>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_gradient, value, priority);
    }

    pub(super) fn apply_background_radial(
        &mut self,
        value: Option<RadialGradient>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.background_radial, value, priority);
    }

    pub(super) fn apply_font_family(&mut self, value: FontFamily, priority: CascadePriority) {
        apply_cascade(&mut self.font_family, value, priority);
    }

    pub(super) fn apply_font_size_px(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.font_size_px, value, priority);
    }

    pub(super) fn apply_letter_spacing(&mut self, value: LetterSpacing, priority: CascadePriority) {
        apply_cascade(&mut self.letter_spacing, value, priority);
    }

    /// The cascade base's weight: the value `bolder`/`lighter` resolve from.
    pub(super) fn base_font_weight(&self) -> u16 {
        self.base.font_weight
    }

    pub(super) fn apply_font_weight(&mut self, value: u16, priority: CascadePriority) {
        let weight = value.clamp(1, 1000);
        apply_cascade(&mut self.font_weight, weight, priority);
        apply_cascade(&mut self.bold, weight >= 600, priority);
    }

    pub(super) fn apply_bold(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.bold, value, priority);
        // The numeric weight follows the keyword: "bold" is 700, "normal" 400.
        let weight = if value { 700 } else { 400 };
        apply_cascade(&mut self.font_weight, weight, priority);
    }

    pub(super) fn apply_overline(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.overline, value, priority);
    }

    pub(super) fn apply_decoration_color(
        &mut self,
        value: Option<Color>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.decoration_color, value, priority);
    }

    pub(super) fn apply_decoration_style(
        &mut self,
        value: crate::style::TextDecorStyle,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.decoration_style, value, priority);
    }

    pub(super) fn apply_underline(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.underline, value, priority);
    }

    pub(super) fn apply_line_through(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.line_through, value, priority);
    }

    pub(super) fn apply_text_align(&mut self, value: TextAlign, priority: CascadePriority) {
        apply_cascade(&mut self.text_align, value, priority);
    }

    pub(super) fn apply_text_transform(&mut self, value: TextTransform, priority: CascadePriority) {
        apply_cascade(&mut self.text_transform, value, priority);
    }

    pub(super) fn apply_line_height(&mut self, value: LineHeight, priority: CascadePriority) {
        apply_cascade(&mut self.line_height, value, priority);
    }

    pub(super) fn apply_margin(&mut self, value: CssEdges, priority: CascadePriority) {
        apply_cascade(&mut self.margin, value, priority);
    }

    pub(super) fn apply_margin_auto(&mut self, value: AutoEdges, priority: CascadePriority) {
        apply_cascade(&mut self.margin_auto, value, priority);
    }

    pub(super) fn apply_border_width(&mut self, value: Edges, priority: CascadePriority) {
        apply_cascade(&mut self.border_width, value, priority);
    }

    pub(super) fn apply_border_style(&mut self, value: BorderStyle, priority: CascadePriority) {
        apply_cascade(&mut self.border_style, value, priority);
    }

    /// The element's own cascaded font size so far (falls back to the
    /// inherited base). Border widths resolve em against this.
    pub(super) fn cascaded_font_size_px(&self) -> i32 {
        self.font_size_px
            .as_ref()
            .map(|v| v.value)
            .unwrap_or(self.base.font_size_px)
    }

    pub(super) fn apply_border_side_style(
        &mut self,
        side: usize,
        value: crate::style::BorderStyle,
        priority: CascadePriority,
    ) {
        let mut sides = self
            .border_side_styles
            .as_ref()
            .map(|v| v.value)
            .unwrap_or([None; 4]);
        sides[side] = Some(value);
        apply_cascade(&mut self.border_side_styles, sides, priority);
    }

    pub(super) fn apply_border_color_currentcolor(&mut self, priority: CascadePriority) {
        apply_cascade(&mut self.border_color_currentcolor, true, priority);
    }

    /// The parent's computed colour for a border side (css-cascade-4 §7.3:
    /// `inherit` on the border-*-color longhands — the acid2's nose hover
    /// reads the hovered parent's blue through this).
    pub(super) fn inherited_border_side_color(&self, side: usize) -> crate::geom::Color {
        let inherited = self.parent_border_side_colors[side]
            .unwrap_or(self.parent_border_color);
        if std::env::var_os("OAB_SEL_DIAG").is_some() {
            eprintln!(
                "[inhdiag] side={} inherited=({},{},{}) parent_bc=({},{},{})",
                side,
                inherited.r,
                inherited.g,
                inherited.b,
                self.parent_border_color.r,
                self.parent_border_color.g,
                self.parent_border_color.b
            );
        }
        inherited
    }

    /// Snapshots the parent's computed border colours for the
    /// border-*-color: inherit chain (see the field docs).
    pub(super) fn set_parent_border_colors(&mut self, parent: &ComputedStyle) {
        self.parent_border_side_colors = parent.border_side_colors;
        self.parent_border_color = parent.border_color;
    }

    pub(super) fn apply_border_color(&mut self, value: Color, priority: CascadePriority) {
        apply_cascade(&mut self.border_color, value, priority);
    }

    /// css-backgrounds-3 section 3.1: per-side border colours (the index
    /// order: top, right, bottom, left).
    pub(super) fn apply_border_side_color(
        &mut self,
        side: usize,
        value: Color,
        priority: CascadePriority,
    ) {
        let mut sides = self
            .border_side_colors
            .as_ref()
            .map(|v| v.value)
            .unwrap_or([None; 4]);
        sides[side] = Some(value);
        apply_cascade(&mut self.border_side_colors, sides, priority);
    }

    pub(super) fn apply_border_radius_px(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.border_radius_px, value, priority);
    }

    pub(super) fn apply_border_radius_percent(
        &mut self,
        value: Option<f32>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.border_radius_percent, value, priority);
    }

    pub(super) fn apply_aspect_ratio(&mut self, value: Option<f32>, priority: CascadePriority) {
        apply_cascade(&mut self.aspect_ratio, value, priority);
    }

    pub(super) fn apply_z_index(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.z_index, value, priority);
    }

    pub(super) fn apply_white_space_nowrap(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.white_space_nowrap, value, priority);
    }

    pub(super) fn apply_white_space_pre(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.white_space_pre, value, priority);
    }

    pub(super) fn apply_white_space_break_spaces(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.white_space_break_spaces, value, priority);
    }

    pub(super) fn apply_box_sizing(&mut self, value: BoxSizing, priority: CascadePriority) {
        apply_cascade(&mut self.box_sizing, value, priority);
    }

    pub(super) fn apply_transition_opacity(&mut self, value: f32, priority: CascadePriority) {
        apply_cascade(&mut self.transition_opacity_s, value, priority);
    }

    pub(super) fn apply_transition_opacity_flag(
        &mut self,
        value: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.transition_opacity, value, priority);
    }

    pub(super) fn apply_transition_bg_color_flag(
        &mut self,
        value: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.transition_bg_color, value, priority);
    }

    pub(super) fn apply_transition_color_flag(
        &mut self,
        value: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.transition_color, value, priority);
    }

    pub(super) fn apply_transition_transform_flag(
        &mut self,
        value: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.transition_transform, value, priority);
    }

    pub(super) fn apply_transition_box_shadow_flag(
        &mut self,
        value: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.transition_box_shadow, value, priority);
    }

    pub(super) fn apply_transition_timing(
        &mut self,
        value: crate::style::TimingFunction,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.transition_timing, value, priority);
    }

    pub(super) fn apply_transition_delay(&mut self, value: f32, priority: CascadePriority) {
        apply_cascade(&mut self.transition_delay_s, value, priority);
    }

    pub(super) fn apply_overflow_x_hidden(&mut self, value: Option<bool>, priority: CascadePriority) {
        apply_cascade(&mut self.overflow_x_hidden, value, priority);
    }

    pub(super) fn apply_overflow_y_hidden(&mut self, value: Option<bool>, priority: CascadePriority) {
        apply_cascade(&mut self.overflow_y_hidden, value, priority);
    }

    pub(super) fn apply_overflow_hidden(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.overflow_hidden, value, priority);
    }

    pub(super) fn apply_overflow_scroll(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.overflow_scroll, value, priority);
    }

    pub(super) fn apply_backdrop_blur(
        &mut self,
        value: Option<f32>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.backdrop_blur_px, value, priority);
    }

    pub(super) fn apply_pointer_events_none(&mut self, value: bool, priority: CascadePriority) {
        apply_cascade(&mut self.pointer_events_none, value, priority);
    }

    pub(super) fn apply_box_shadows(
        &mut self,
        value: Vec<super::BoxShadow>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.box_shadows, value, priority);
    }

    pub(super) fn apply_animation_raw(
        &mut self,
        value: Option<super::RawAnimation>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.animation_raw, value, priority);
    }

    pub(super) fn apply_animation_play_state_paused(
        &mut self,
        value: bool,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.animation_play_state_paused, value, priority);
    }

    pub(super) fn apply_accent_color(
        &mut self,
        value: Option<Color>,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.accent_color, value, priority);
    }

    pub(super) fn apply_svg_fill(&mut self, value: Option<Color>, priority: CascadePriority) {
        apply_cascade(&mut self.svg_fill, value, priority);
    }

    pub(super) fn apply_svg_stroke(&mut self, value: Option<Color>, priority: CascadePriority) {
        apply_cascade(&mut self.svg_stroke, value, priority);
    }

    pub(super) fn apply_svg_stroke_width(&mut self, value: Option<f32>, priority: CascadePriority) {
        apply_cascade(&mut self.svg_stroke_width, value, priority);
    }

    pub(super) fn apply_padding(&mut self, value: CssEdges, priority: CascadePriority) {
        apply_cascade(&mut self.padding, value, priority);
    }

    pub(super) fn apply_width(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.width_px, value, priority);
    }

    pub(super) fn apply_min_width(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.min_width_px, value, priority);
    }

    pub(super) fn apply_max_width(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.max_width_px, value, priority);
    }

    pub(super) fn apply_height_em(&mut self, factor: f32, priority: CascadePriority) {
        apply_cascade(&mut self.height_em, factor, priority);
    }

    pub(super) fn apply_height(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.height_px, value, priority);
        if value.is_some() {
            // `height: 10px` cancels an earlier `height: 100%` at equal priority.
            apply_cascade(&mut self.height_percent, None, priority);
        }
    }

    pub(super) fn apply_height_percent(&mut self, value: Option<f32>, priority: CascadePriority) {
        apply_cascade(&mut self.height_percent, value, priority);
    }

    pub(super) fn apply_min_height(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.min_height_px, value, priority);
    }

    pub(super) fn apply_max_height(&mut self, value: Option<CssLength>, priority: CascadePriority) {
        apply_cascade(&mut self.max_height_px, value, priority);
    }

    pub(super) fn apply_flex_justify_content(
        &mut self,
        value: FlexJustifyContent,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.flex_justify_content, value, priority);
    }

    pub(super) fn apply_flex_align_content(
        &mut self,
        value: crate::style::FlexAlignContent,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.flex_align_content, value, priority);
    }

    pub(super) fn apply_flex_align_self_auto(&mut self, _priority: CascadePriority) {
        // uto clears the override entirely: the item falls back to the
        // container's align-items.
        self.flex_align_self = None;
    }

    pub(super) fn apply_flex_justify_self(
        &mut self,
        value: crate::style::FlexJustifyContent,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.flex_justify_self, value, priority);
    }

    pub(super) fn apply_flex_align_self(
        &mut self,
        value: crate::style::FlexAlignItems,
        priority: CascadePriority,
    ) {
        apply_cascade(&mut self.flex_align_self, value, priority);
    }

    pub(super) fn apply_flex_align_items(&mut self, value: FlexAlignItems, priority: CascadePriority) {
        apply_cascade(&mut self.flex_align_items, value, priority);
    }

    pub(super) fn apply_flex_direction(&mut self, value: FlexDirection, priority: CascadePriority) {
        apply_cascade(&mut self.flex_direction, value, priority);
    }

    pub(super) fn apply_flex_wrap(&mut self, value: FlexWrap, priority: CascadePriority) {
        apply_cascade(&mut self.flex_wrap, value, priority);
    }

    pub(super) fn apply_flex_grow(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.flex_grow, value, priority);
    }

    pub(super) fn apply_flex_shrink(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.flex_shrink, value, priority);
    }

    /// css-flexbox-1 section 7.2.1: `flex-basis: content` — the sentinel
    /// i32::MIN tells the layout to size the basis from the content.
    pub(super) fn apply_flex_basis_content(&mut self, priority: CascadePriority) {
        apply_cascade(&mut self.flex_basis_px, Some(i32::MIN), priority);
    }

    pub(super) fn apply_flex_basis(&mut self, value: Option<i32>, priority: CascadePriority) {
        apply_cascade(&mut self.flex_basis_px, value, priority);
    }

    pub(super) fn apply_flex_gap_px(&mut self, value: i32, priority: CascadePriority) {
        apply_cascade(&mut self.flex_gap_px, value, priority);
    }

    pub(super) fn apply_transform(&mut self, value: Vec<TransformFn>, priority: CascadePriority) {
        // Vec<TransformFn> is not Copy, so the cascade cannot go through
        // apply_cascade: replace when the new declaration wins on priority.
        let should_set = match self.transform.as_ref() {
            Some(existing) => priority >= existing.priority,
            None => true,
        };
        if should_set {
            self.transform = Some(Cascaded { value, priority });
        }
    }

    pub(super) fn apply_transform_origin(
        &mut self,
        value: (CssLength, CssLength),
        priority: CascadePriority,
    ) {
        let should_set = match self.transform_origin.as_ref() {
            Some(existing) => priority >= existing.priority,
            None => true,
        };
        if should_set {
            self.transform_origin = Some(Cascaded { value, priority });
        }
    }

    pub(super) fn apply_transform_box(
        &mut self,
        value: TransformBox,
        priority: CascadePriority,
    ) {
        let should_set = match self.transform_box.as_ref() {
            Some(existing) => priority >= existing.priority,
            None => true,
        };
        if should_set {
            self.transform_box = Some(Cascaded { value, priority });
        }
    }

    pub(super) fn apply_clip_path(
        &mut self,
        value: Option<Vec<super::ClipPathVertex>>,
        priority: CascadePriority,
    ) {
        let should_set = match self.clip_path.as_ref() {
            Some(existing) => priority >= existing.priority,
            None => true,
        };
        if should_set {
            self.clip_path = Some(Cascaded { value, priority });
        }
    }

    pub(super) fn apply_padding_component(
        &mut self,
        update: impl FnOnce(CssEdges) -> CssEdges,
        priority: CascadePriority,
    ) {
        let base = self
            .padding
            .as_ref()
            .map(|v| v.value)
            .unwrap_or(self.base.padding);
        let updated = update(base);
        self.apply_padding(updated, priority);
    }

    pub(super) fn apply_margin_component(
        &mut self,
        update: impl FnOnce(CssEdges) -> CssEdges,
        priority: CascadePriority,
    ) {
        let base = self
            .margin
            .as_ref()
            .map(|v| v.value)
            .unwrap_or(self.base.margin);
        let updated = update(base);
        self.apply_margin(updated, priority);
    }

    pub(super) fn apply_margin_auto_component(
        &mut self,
        update: impl FnOnce(AutoEdges) -> AutoEdges,
        priority: CascadePriority,
    ) {
        let base = self
            .margin_auto
            .as_ref()
            .map(|v| v.value)
            .unwrap_or(self.base.margin_auto);
        let updated = update(base);
        self.apply_margin_auto(updated, priority);
    }

    pub(super) fn apply_border_width_component(
        &mut self,
        update: impl FnOnce(Edges) -> Edges,
        priority: CascadePriority,
    ) {
        let base = self
            .border_width
            .as_ref()
            .map(|v| v.value)
            .unwrap_or(self.base.border_width);
        let updated = update(base);
        self.apply_border_width(updated, priority);
    }

    pub(super) fn parse_css_line_height(&self, value: &str) -> Option<LineHeight> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return None;
        }

        if trimmed
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-')
        {
            let multiplier: f32 = trimmed.parse().ok()?;
            return Some(LineHeight::Number(multiplier));
        }

        if trimmed.eq_ignore_ascii_case("normal") {
            return Some(LineHeight::Normal);
        }

        if let Some(px) = self.parse_css_length_px(value) {
            return Some(LineHeight::Px(px));
        }

        None
    }


}

fn apply_cascade<T: Clone>(slot: &mut Option<Cascaded<T>>, value: T, priority: CascadePriority) {
    let should_set = match slot.as_ref() {
        Some(existing) => priority >= existing.priority,
        None => true,
    };
    if should_set {
        *slot = Some(Cascaded { value, priority });
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    fn style_for(declarations: &str) -> ComputedStyle {

        let css = format!("div#p {{ {declarations} }}");
        let sheet = std::sync::Arc::new(crate::css::Stylesheet::parse(&css));
        let computer = crate::style::StyleComputer::from_stylesheets(vec![sheet]);
        let doc = crate::html::parse_document("<div id=\"p\">x</div>");
                let render_root = doc.render_root();
        let element = {
            fn find_in(el: &crate::dom::Element) -> Option<&crate::dom::Element> {
                if el.attributes.id.as_deref() == Some("p") {
                    return Some(el);
                }
                for child in &el.children {
                    if let crate::dom::Node::Element(child_el) = child {
                        if let Some(found) = find_in(child_el) {
                            return Some(found);
                        }
                    }
                }
                None
            }
            find_in(render_root).expect("the probe element")
        };
        let root = ComputedStyle::root_defaults();
        computer.compute_style(element, &root, &[])
    }

    #[test]
    fn clip_rect_parses() {
        let style = style_for("clip: rect(0 40px 20px auto);");
        assert!(style.clip_rect.is_some(), "rect parses");
        let sides = style.clip_rect.unwrap();
        assert_eq!(sides[0], Some(0));
        assert_eq!(sides[1], Some(40));
        assert_eq!(sides[2], Some(20));
        assert_eq!(sides[3], None);
    }


    #[test]
    fn longhands_cascade_into_the_transition_fields() {
        let style = style_for(
            "transition-property: opacity; transition-duration: 300ms; \
             transition-timing-function: linear; transition-delay: 100ms;",
        );
        assert!(style.transition_opacity, "opacity is in the property list");
        assert!((style.transition_opacity_s - 0.3).abs() < 0.001);
        assert_eq!(style.transition_timing, crate::style::TimingFunction::Linear);
        assert!((style.transition_delay_s - 0.1).abs() < 0.001);
    }

    #[test]
    fn the_shorthand_parses_all_components() {
        let style = style_for("transition: opacity 0.5s ease-in 0.2s;");
        assert!(style.transition_opacity);
        assert!((style.transition_opacity_s - 0.5).abs() < 0.001);
        assert_eq!(
            style.transition_timing,
            crate::style::TimingFunction::CubicBezier(0.42, 0.0, 1.0, 1.0)
        );
        assert!((style.transition_delay_s - 0.2).abs() < 0.001);
    }

    #[test]
    fn cubic_bezier_and_other_properties_exclude_opacity() {
        let style = style_for(
            "transition-property: color; transition-timing-function: \
             cubic-bezier(0.1, 0.7, 0.3, 1);",
        );
        assert!(!style.transition_opacity, "color only");
        assert_eq!(
            style.transition_timing,
            crate::style::TimingFunction::CubicBezier(0.1, 0.7, 0.3, 1.0)
        );
    }
}


/// css-fonts-3 section 6: which recorded font-feature slot an apply fills.
#[derive(Clone, Copy, Debug)]
pub(super) enum FontRecord {
    Variant,
    Kerning,
    Features,
    Synthesis,
    SizeAdjust,
}
