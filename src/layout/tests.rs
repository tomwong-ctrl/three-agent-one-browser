use super::*;

struct FixedMeasurer;

impl TextMeasurer for FixedMeasurer {
    fn font_metrics_px(&self, _style: TextStyle) -> crate::render::FontMetricsPx {
        crate::render::FontMetricsPx {
            ascent_px: 8,
            descent_px: 2,
        }
    }

    fn text_width_px(&self, text: &str, _style: TextStyle) -> Result<i32, String> {
        Ok(text.len() as i32)
    }
}

#[test]
fn wraps_words_when_exceeding_width() {
    let doc = crate::html::parse_document("<p>Hello World</p>");
    let viewport = Viewport {
        width_px: 5,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    assert!(
        output
            .display_list
            .commands
            .iter()
            .any(|cmd| matches!(cmd, DisplayCommand::Text(_)))
    );
}

#[test]
fn records_link_hit_regions_for_anchor_text() {
    let doc = crate::html::parse_document(r#"<p><a href="https://example.com">Hello</a></p>"#);
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    assert!(
        output
            .link_regions
            .iter()
            .any(|region| region.href.as_ref() == "https://example.com")
    );
}

fn rects_of(output: &LayoutOutput, color: crate::geom::Color) -> Vec<crate::render::DrawRect> {
    output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::Rect(r) if r.color == color => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn rgb(r: u8, g: u8, b: u8) -> crate::geom::Color {
    crate::geom::Color { r, g, b, a: 255 }
}

fn rounded_rects_of(
    output: &LayoutOutput,
    color: crate::geom::Color,
) -> Vec<crate::render::DrawRoundedRect> {
    output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::RoundedRect(r) if r.color == color => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn layout_block(doc_text: &str, width_px: i32, height_px: i32) -> LayoutOutput {
    let doc = crate::html::parse_document(doc_text);
    let viewport = Viewport {
        width_px,
        height_px,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap()
}

/// `width: min(960px, 96vw)` at a 400px viewport resolves to 384px (96% of
/// 400 is smaller than 960). CSS min()/max() in lengths were unsupported and
/// the whole width declaration failed.
#[test]
fn min_length_resolves_against_viewport() {
    let output = layout_block(
        r#"<style>body{margin:0} #s{width:min(960px, 96vw);height:40px;background:#123123}</style><div id="s"></div>"#,
        400,
        300,
    );
    let s = rects_of(&output, rgb(0x12, 0x31, 0x23));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].width_px, 384, "min(960px, 96vw) = 384 at 400px viewport");
}

/// A block with `aspect-ratio` and an auto height derives its height from the
/// used width: width 180px, ratio 16/9 -> height 101px.
#[test]
fn aspect_ratio_derives_block_height() {
    let output = layout_block(
        r#"<style>body{margin:0} #s{width:180px;aspect-ratio:16/9;background:#234234}</style><div id="s"></div>"#,
        400,
        300,
    );
    let s = rects_of(&output, rgb(0x23, 0x42, 0x34));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].width_px, 180);
    assert_eq!(s[0].height_px, 101, "180 / (16/9) = 101.25 -> 101");
}

/// `border-radius: 50%` on a square box paints a RoundedRect with the radius
/// equal to half the side (a circle), not a sharp Rect.
#[test]
fn border_radius_percent_rounds_square_box() {
    let output = layout_block(
        r#"<style>body{margin:0} #s{width:90px;height:90px;border-radius:50%;background:#345345}</style><div id="s"></div>"#,
        400,
        300,
    );
    let color = rgb(0x34, 0x53, 0x45);
    let doc2 = crate::html::parse_document(
        r#"<style>#s{width:90px;height:90px;border-radius:50%;background:#345345}</style><div id="s"></div>"#,
    );
    // find the div#s element in the tree
    fn find_el<'a>(el: &'a crate::dom::Element, id: &str) -> Option<&'a crate::dom::Element> {
        if el.attributes.get("id").map(|v| v == id) == Some(true) {
            return Some(el);
        }
        for child in &el.children {
            if let crate::dom::Node::Element(child) = child {
                if let Some(found) = find_el(child, id) {
                    return Some(found);
                }
            }
        }
        None
    }
    let s_el = find_el(&doc2.root, "s").expect("el");
    let styles2 = crate::style::StyleComputer::from_document(&doc2);
    let st = styles2.compute_style_in_viewport(s_el, &crate::style::ComputedStyle::root_defaults(), &[], 400, 300);
    eprintln!(
        "style: radius_px={} radius_pct={:?} aspect={:?} bg={:?}",
        st.border_radius_px, st.border_radius_percent, st.aspect_ratio, st.background_color
    );
    let rounded = rounded_rects_of(&output, color);
    assert_eq!(
        rounded.len(),
        1,
        "50% radius paints a rounded rect (total commands: {}, st.radius_pct={:?}, st.radius_px={}, st.bg={:?})",
        output.display_list.commands.len(),
        st.border_radius_percent,
        st.border_radius_px,
        st.background_color
    );
    assert_eq!(rounded[0].radius_px, 45, "50% of the 90px side");
    let plain = rects_of(&output, color);
    assert!(
        plain.is_empty(),
        "a fully rounded box must not also paint a sharp rect"
    );
}

#[test]
fn bottom_anchored_absolute_box_sits_at_container_bottom() {
    let doc = crate::html::parse_document(
        r#"<style>
            #wrap{position:relative;width:200px;height:120px;background:#111111}
            #b{position:absolute;bottom:10px;height:20px;width:60px;background:#222222}
            </style><div id="wrap"><div id="b"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let wrap = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let b = rects_of(&output, rgb(0x22, 0x22, 0x22));
    eprintln!("DEBUG wrap={wrap:?} b={b:?}");
    assert_eq!(wrap.len(), 1, "exactly one wrap rect");
    assert_eq!(b.len(), 1, "exactly one bottom-anchored rect");
    // The box's bottom edge sits 10px above the container's bottom edge.
    assert_eq!(
        b[0].y_px + b[0].height_px,
        wrap[0].y_px + wrap[0].height_px - 10,
        "bottom edge is 10px above the container bottom"
    );
    assert_eq!(b[0].height_px, 20, "explicit height is kept");
}

#[test]
fn top_and_bottom_stretch_absolute_box() {
    let doc = crate::html::parse_document(
        r#"<style>
            #wrap{position:relative;width:200px;height:120px;background:#111111}
            #s{position:absolute;left:10px;right:10px;top:10px;bottom:10px;background:#333333}
            </style><div id="wrap"><div id="s"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let wrap = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let s = rects_of(&output, rgb(0x33, 0x33, 0x33));
    assert_eq!(wrap.len(), 1);
    assert_eq!(s.len(), 1, "stretched box painted once");
    assert_eq!(s[0].y_px, wrap[0].y_px + 10, "top offset respected");
    assert_eq!(s[0].width_px, 180, "left+right stretch the width");
    assert_eq!(s[0].height_px, 100, "stretches between the two offsets");
}

/// The shooting demo's pause overlay shape: position:fixed + inset:0 +
/// height:100% + all children absolutely positioned (content height 0).
/// Percentage heights on positioned boxes resolve against the containing
/// block (the viewport for fixed elements); ignoring them laid the overlay
/// out 0 tall and its background never painted.
#[test]
fn percent_height_fixed_box_stretches_to_viewport() {
    let doc = crate::html::parse_document(
        r#"<style>
            body{margin:0}
            #ov{position:fixed;inset:0;height:100%;background:#222222}
            #ov b{position:absolute;left:10px;top:10px;width:5px;height:5px}
            </style><div id="ov"><b></b></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let ov = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(ov.len(), 1, "overlay background painted once");
    assert_eq!(ov[0].width_px, 200, "inset:0 stretches the width");
    assert_eq!(ov[0].height_px, 200, "height:100% covers the viewport");
}

/// Same shape as the fixed case but with `position:absolute` inside a
/// relative parent: the percentage resolves against the parent's height.
#[test]
fn percent_height_absolute_box_uses_container_height() {
    let doc = crate::html::parse_document(
        r#"<style>
            #wrap{position:relative;width:200px;height:120px;background:#111111}
            #ov{position:absolute;inset:0;height:100%;background:#444444}
            #ov b{position:absolute;left:0;top:0;width:5px;height:5px}
            </style><div id="wrap"><div id="ov"><b></b></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let ov = rects_of(&output, rgb(0x44, 0x44, 0x44));
    assert_eq!(ov.len(), 1);
    assert_eq!(ov[0].height_px, 120, "100% of the 120px parent");
}

/// The game's exact overlay background: a radial gradient on the fixed box.
/// `set_background_height` must receive the resolved (non-zero) height so the
/// gradient rect actually paints.
#[test]
fn percent_height_fixed_radial_gradient_covers_viewport() {
    let doc = crate::html::parse_document(
        r#"<style>
            body{margin:0}
            #ov{position:fixed;inset:0;height:100%;
                background:radial-gradient(ellipse at center,rgba(10,16,26,.82),rgba(3,5,8,.96))}
            #ov b{position:absolute;left:0;top:0;width:5px;height:5px}
            </style><div id="ov"><b></b></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let gradients: Vec<_> = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            crate::render::DisplayCommand::RadialGradientRect(r) => Some(r.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(gradients.len(), 1, "radial gradient command emitted");
    assert_eq!(gradients[0].width_px, 200, "gradient spans the width");
    assert_eq!(
        gradients[0].height_px, 200,
        "gradient height is the resolved 100%, not 0"
    );
}

#[test]
fn flex_space_around_distributes_half_shares() {
    let doc = crate::html::parse_document(
        r#"<style>
            #f{display:flex;justify-content:space-around;width:300px;height:40px;background:#111111}
            #f div{width:50px;height:40px}
            </style><div id="f"><div style="background:#aa0000"></div><div style="background:#00aa00"></div><div style="background:#0000aa"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 300,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let f = rects_of(&output, rgb(0x11, 0x11, 0x11));
    assert_eq!(f.len(), 1, "flex container rect");
    let items: Vec<i32> = [
        rgb(0xaa, 0x00, 0x00),
        rgb(0x00, 0xaa, 0x00),
        rgb(0x00, 0x00, 0xaa),
    ]
    .iter()
    .flat_map(|c| rects_of(&output, *c))
    .map(|r| r.x_px - f[0].x_px)
    .collect();
    assert_eq!(items.len(), 3, "three flex items");
    // 300 - 3*50 = 150 free; share = 150/6 = 25: offsets 25, 125, 225.
    assert_eq!(items, vec![25, 125, 225], "half-share around each item");
}

#[test]
fn flex_space_evenly_distributes_equal_slots() {
    let doc = crate::html::parse_document(
        r#"<style>
            #f{display:flex;justify-content:space-evenly;width:300px;height:40px;background:#111111}
            #f div{width:50px;height:40px}
            </style><div id="f"><div style="background:#aa0000"></div><div style="background:#00aa00"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 300,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let f = rects_of(&output, rgb(0x11, 0x11, 0x11));
    assert_eq!(f.len(), 1);
    let items: Vec<i32> = [rgb(0xaa, 0x00, 0x00), rgb(0x00, 0xaa, 0x00)]
        .iter()
        .flat_map(|c| rects_of(&output, *c))
        .map(|r| r.x_px - f[0].x_px)
        .collect();
    assert_eq!(items.len(), 2);
    // 300 - 2*50 = 200 free; 3 slots of 66: offsets 66, 66+50+66=182.
    assert_eq!(items, vec![66, 182], "equal slots around and between");
}

#[test]
fn percentage_top_resolves_against_relative_parent_height() {
    let doc = crate::html::parse_document(
        r#"<style>
            #wrap{position:relative;width:200px;height:120px;background:#111111}
            #p{position:absolute;top:50%;width:40px;height:20px;background:#222222}
            </style><div id="wrap"><div id="p"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let wrap = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let p = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(wrap.len(), 1);
    assert_eq!(p.len(), 1);
    // CSS 10.6.4: a percentage `top` resolves against the containing block's
    // height - the relative parent's real 120px, not the viewport's 200px.
    assert_eq!(p[0].y_px, wrap[0].y_px + 60, "top:50% of the parent height");
}

#[test]
fn rotate_and_scale_emit_paint_transform() {
    let doc = crate::html::parse_document(
        r#"<style>
            #r{position:absolute;left:60px;top:40px;width:100px;height:50px;background:#111111;transform:rotate(90deg) scale(2)}
            </style><div id="r"></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    // rotate(90) then scale(2): composed linear part [0,2,-2,0].
    let push = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushTransform(m) => Some(*m),
            _ => None,
        })
        .next();
    let m = push.expect("PushTransform emitted");
    assert!((m[0]).abs() < 0.01, "a = 0 for rotate(90)xscale(2)");
    assert!((m[1] - 2.0).abs() < 0.01, "b = 2");
    assert!((m[2] + 2.0).abs() < 0.01, "c = -2");
    assert!((m[3]).abs() < 0.01, "d = 0");
    let pop = output
        .display_list
        .commands
        .iter()
        .filter(|cmd| matches!(cmd, DisplayCommand::PopTransform))
        .count();
    assert_eq!(pop, 1, "one PopTransform after the subtree");
}

#[test]
fn transform_origin_moves_rotation_pivot() {
    let doc = crate::html::parse_document(
        r#"<style>
            #a{position:absolute;left:100px;top:100px;width:100px;height:50px;transform:rotate(90deg);transform-origin:0 0}
            </style><div id="a"></div>"#,
    );
    let viewport = Viewport { width_px: 400, height_px: 300 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let push = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushTransform(m) => Some(*m),
            _ => None,
        })
        .next();
    let m = push.expect("PushTransform emitted");
    // rotate(90) about the top-left corner (100,100): linear part [0,1,-1,0],
    // translation = O - R*O = (100,100) - (-100,100) = (200,0).
    assert!((m[4] - 200.0).abs() < 0.01, "e = 200 for origin 0 0, got {}", m[4]);
    assert!(m[5].abs() < 0.01, "f = 0 for origin 0 0, got {}", m[5]);
}

/// With rotate(90deg) translate(50px, 0), the translate acts in the rotated
/// frame: the 90-degree rotation maps +x to +y (down), so the box paints
/// 50px lower than the same rotation without the translate.
#[test]
fn trailing_translate_composes_in_rotated_frame() {
    let doc = crate::html::parse_document(
        r#"<style>
            #a{position:absolute;left:100px;top:100px;width:100px;height:50px;transform:rotate(90deg) translate(50px, 0)}
            </style><div id="a"></div>"#,
    );
    let viewport = Viewport { width_px: 400, height_px: 300 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let push = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushTransform(m) => Some(*m),
            _ => None,
        })
        .next();
    let m = push.expect("PushTransform emitted");
    // rotate(90): linear [0,1,-1,0]; then translate(50,0) in that frame
    // contributes (0, 50) in screen space; origin (150,125):
    // e = 0 + 150 - (-1*125) = 275, f = 50 + 125 - 150 = 25.
    assert!((m[4] - 275.0).abs() < 0.01, "e = 275, got {}", m[4]);
    assert!((m[5] - 25.0).abs() < 0.01, "f = 25, got {}", m[5]);
}


#[test]
fn non_bfc_container_height_ignores_floats() {
    // css2.1 section 10.6.3: visible-overflow containers ignore floats in
    // their auto height (the float overflows the background).
    let doc = crate::html::parse_document(
        r#"<style>
            #p{background:#111111}
            #f{float:left;width:30px;height:60px;background:#222222}
            </style><div id="p"><div id="f"></div></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let p = rects_of(&output, rgb(0x11, 0x11, 0x11));
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].height_px, 0, "floats do not extend a visible-overflow container");
}

#[test]
fn bfc_root_height_includes_floats() {
    // css2.1 section 10.6.7: an auto-height BFC root's height reaches the
    // bottom of its floating descendants.
    let doc = crate::html::parse_document(
        r#"<style>
            #p{background:#111111;overflow:hidden}
            #f{float:left;width:30px;height:60px;background:#222222}
            </style><div id="p"><div id="f"></div></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let p = rects_of(&output, rgb(0x11, 0x11, 0x11));
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].height_px, 60, "BFC root height reaches the float bottom");
}

#[test]
fn clip_rect_clips_positioned_content() {
    // css2.1 section 11.1.2: clip: rect(0 40px 20px auto) on an absolutely
    // positioned box clips the visible area — a wide inner bar only shows
    // its left 40px.
    let doc = crate::html::parse_document(
        r#"<style>
            #wrap{position:relative;width:200px;height:200px;background:#111111}
            #clipped{position:absolute;left:10px;top:10px;width:100px;height:40px;
                     clip:rect(0 40px 20px auto);background:#222222}
            </style><div id="wrap"><div id="clipped"></div></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let clips: Vec<_> = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushClipRect(r) => Some((r.x_px, r.y_px, r.width_px, r.height_px)),
            _ => None,
        })
        .collect();
    assert!(
        clips.iter().any(|&(x, y, w, h)| x == 10 && y == 10 && w == 60 && h == 20),
        "the clip rect matches rect(0 40px 20px auto) (right inset 40 of 100), got: {clips:?}"
    );
}

#[test]
fn quotes_render_open_and_close() {
    // css2.1 section 12.3: q:before/after with open-quote/close-quote emit
    // the element's quotes pair.
    let css = "q { quotes: '\u{ab}' '\u{bb}'; }\n\
        q::before { content: open-quote; }\n\
        q::after { content: close-quote; }\n\
        #probe { background: #111111; }\n";
    let doc = crate::html::parse_document(&format!(
        "<style>{}</style><span id=\"probe\"><q>text</q></span>",
        css
    ));
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    // The browser expands ::before/::after pseudo elements before layout
    // (the unit path must mirror it).
    let mut expanded = doc.clone();
    styles.expand_pseudo_elements(&mut expanded);
    let output = layout_document(
        &expanded,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let texts: Vec<String> = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect();
    let joined = texts.join("|");
    assert!(
        joined.contains('\u{ab}') && joined.contains('\u{bb}'),
        "the open and close quote strings render, got: {joined}"
    );
    assert!(!joined.contains("open-quote"), "the keyword does not leak");
}

#[test]
fn clear_pushes_block_below_float() {
    // css2.1 section 9.5.2: the cleared block's top border edge sits below
    // the float's bottom outer edge (60px float, block at 60).
    let doc = crate::html::parse_document(
        r#"<style>
            #f{float:left;width:30px;height:60px;background:#111111}
            #c{clear:left;width:40px;height:20px;background:#222222}
            </style><div id="f"></div><div id="c"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let f = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let c = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(f.len(), 1);
    assert_eq!(c.len(), 1);
    assert_eq!(f[0].y_px, 0);
    assert_eq!(c[0].y_px, 60, "clearance places the block below the float");
}

#[test]
fn clear_left_ignores_right_floats() {
    // css2.1 section 9.5.2: 'clear: left' does not consider right floats.
    let doc = crate::html::parse_document(
        r#"<style>
            #f{float:right;width:30px;height:60px;background:#111111}
            #c{clear:left;width:40px;height:20px;background:#222222}
            </style><div id="f"></div><div id="c"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let f = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let c = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(f.len(), 1);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].y_px, 0, "a right float does not constrain clear:left");
}

#[test]
fn clear_both_uses_the_lowest_float() {
    // css2.1 section 9.5.2: 'clear: both' clears below BOTH floats.
    let doc = crate::html::parse_document(
        r#"<style>
            #f1{float:left;width:30px;height:40px;background:#111111}
            #f2{float:right;width:30px;height:70px;background:#333333}
            #c{clear:both;width:40px;height:20px;background:#222222}
            </style><div id="f1"></div><div id="f2"></div><div id="c"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let c = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].y_px, 70, "both floats: the lowest bottom wins");
}

#[test]
fn floating_box_with_clear_sits_below_earlier_floats() {
    // css2.1 section 9.5.2 constraint #10: a float with 'clear: left' is
    // placed below earlier left floats.
    let doc = crate::html::parse_document(
        r#"<style>
            #f1{float:left;width:30px;height:50px;background:#111111}
            #f2{float:left;clear:left;width:30px;height:20px;background:#222222}
            </style><div id="f1"></div><div id="f2"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let f1 = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let f2 = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(f1.len(), 1);
    assert_eq!(f2.len(), 1);
    assert_eq!(f2[0].y_px, 50, "the cleared float stacks below the first");
}

#[test]
fn sibling_vertical_margins_collapse() {
    // css2.1 section 8.3.1: the bottom margin of the previous sibling and
    // the top margin of the next collapse into one (30 > 20).
    let doc = crate::html::parse_document(
        r#"<style>
            #a{width:50px;height:20px;background:#111111;margin-bottom:30px}
            #b{width:50px;height:20px;background:#222222;margin-top:20px}
            </style><div id="a"></div><div id="b"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let a = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let b = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].y_px - (a[0].y_px + 20), 30, "gap collapses to max(30,20)");
}

#[test]
fn parent_child_top_margin_collapses_through() {
    // css2.1 section 8.3.1: the parent has no top border/padding, so the
    // child's top margin collapses with the parent's — the child's top
    // border edge is the parent's top border edge.
    let doc = crate::html::parse_document(
        r#"<style>
            #p{background:#111111}
            #c{width:40px;height:20px;background:#222222;margin-top:25px}
            </style><div id="p"><div id="c"></div></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let p = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let c = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(p.len(), 1);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].y_px, p[0].y_px, "child sits at the parent's top edge");
    assert_eq!(p[0].height_px, 20, "parent height is the child's height");
}

#[test]
fn bfc_container_keeps_child_margin_inside() {
    // css2.1 section 8.3.1: a box establishing a new block formatting
    // context (overflow != visible) does not collapse with its children.
    let doc = crate::html::parse_document(
        r#"<style>
            #p{background:#111111;overflow:hidden}
            #c{width:40px;height:20px;background:#222222;margin-top:25px}
            </style><div id="p"><div id="c"></div></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let p = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let c = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(p.len(), 1);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].y_px - p[0].y_px, 25, "child margin stays inside");
    assert_eq!(p[0].height_px, 45, "parent height includes the child margin");
}

#[test]
fn last_child_bottom_margin_escapes_auto_height_parent() {
    // css2.1 section 8.3.1: the parent's auto height excludes the last
    // child's bottom margin, which escapes to the parent's siblings.
    let doc = crate::html::parse_document(
        r#"<style>
            #p{background:#111111}
            #c{width:40px;height:20px;background:#222222;margin-bottom:30px}
            #n{width:40px;height:10px;background:#333333}
            </style><div id="p"><div id="c"></div></div><div id="n"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let p = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let n = rects_of(&output, rgb(0x33, 0x33, 0x33));
    assert_eq!(p.len(), 1);
    assert_eq!(n.len(), 1);
    assert_eq!(p[0].height_px, 20, "escaped margin is outside the parent");
    assert_eq!(
        n[0].y_px - (p[0].y_px + 20),
        30,
        "the escaped margin separates the parent's sibling"
    );
}

#[test]
fn negative_sibling_margins_collapse_to_the_sum() {
    // css2.1 section 8.3.1: max(positive) minus max(|negative|) — 30 and
    // -50 collapse to -20 (the boxes overlap by 20).
    let doc = crate::html::parse_document(
        r#"<style>
            #a{width:50px;height:20px;background:#111111;margin-bottom:30px}
            #b{width:50px;height:20px;background:#222222;margin-top:-50px}
            </style><div id="a"></div><div id="b"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let a = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let b = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert_eq!(
        b[0].y_px - (a[0].y_px + 20),
        -20,
        "30 + (-50) collapses to -20"
    );
}

#[test]
fn self_collapsing_empty_box_merges_own_margins() {
    // css2.1 section 8.3.1: an empty box with no borders/padding collapses
    // through — its top and bottom margins form one 20px gap.
    let doc = crate::html::parse_document(
        r#"<style>
            #a{width:50px;height:20px;background:#111111}
            #m{margin:20px 0}
            #b{width:50px;height:20px;background:#222222}
            </style><div id="a"></div><div id="m"></div><div id="b"></div>"#,
    );
    let viewport = Viewport { width_px: 200, height_px: 200 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let a = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let b = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert_eq!(
        b[0].y_px - (a[0].y_px + 20),
        20,
        "the empty box collapses to one 20px gap"
    );
}

#[test]
fn translate_shifts_paint_without_moving_siblings() {
    let doc = crate::html::parse_document(
        r#"<style>
            #a{width:50px;height:20px;background:#111111;transform:translate(30px,15px)}
            #b{width:50px;height:20px;background:#222222}
            </style><div id="a"></div><div id="b"></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let a = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let b = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    // The box shifts by (30, 15); the sibling below flows as if it had not.
    assert_eq!(a[0].x_px - b[0].x_px, 30, "translate X shifts the paint origin");
    assert_eq!(
        b[0].y_px - a[0].y_px,
        5,
        "20px stack minus the 15px Y shift"
    );
}

#[test]
fn translate_percent_resolves_against_border_box() {
    let doc = crate::html::parse_document(
        r#"<style>
            #w{position:relative;width:200px;height:200px;background:#111111}
            #p{position:absolute;left:80px;top:100px;width:100px;height:40px;background:#222222;transform:translateY(-50%)}
            </style><div id="w"><div id="p"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let w = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let p = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(w.len(), 1);
    assert_eq!(p.len(), 1);
    // top:100px puts the border box at y=100; translateY(-50%) of the element's
    // own 40px height lifts it by 20.
    assert_eq!(p[0].y_px - w[0].y_px, 80, "translateY(-50%) of a 40px box");
    assert_eq!(p[0].x_px - w[0].x_px, 80, "left positioning is unchanged");
}

#[test]
fn translate_both_percentages_center_the_box() {
    let doc = crate::html::parse_document(
        r#"<style>
            #w{position:relative;width:400px;height:300px;background:#111111}
            #c{position:absolute;left:50%;top:50%;width:120px;height:60px;background:#222222;transform:translate(-50%,-50%)}
            </style><div id="w"><div id="c"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 400,
        height_px: 300,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let w = rects_of(&output, rgb(0x11, 0x11, 0x11));
    let c = rects_of(&output, rgb(0x22, 0x22, 0x22));
    assert_eq!(w.len(), 1);
    assert_eq!(c.len(), 1);
    // left/top 50% puts the corner at (200,150); translate(-50%,-50%) of the
    // box's own 120x60 centres it exactly.
    assert_eq!(c[0].x_px - w[0].x_px, 140, "X centred: 200 - 60");
    assert_eq!(c[0].y_px - w[0].y_px, 120, "Y centred: 150 - 30");
}

#[test]
fn records_link_hit_regions_for_flex_item_anchor() {

    let doc = crate::html::parse_document(
        r#"<style>header { display: flex; }</style><header><a href="/posts/">Posts</a></header>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    assert!(
        output
            .link_regions
            .iter()
            .any(|region| region.href.as_ref() == "/posts/")
    );
}


#[test]
fn clip_path_polygon_wraps_the_element_background_and_subtree() {
    let doc = crate::html::parse_document(
        r#"<style>
             .hill { position: absolute; left: 0; top: 0; width: 100px; height: 50px;
                     background: #61bd62;
                     clip-path: polygon(0 62%, 10% 42%, 100% 100%, 0 100%); }
           </style><div class="hill"></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let commands = &output.display_list.commands;
    let clip_index = commands
        .iter()
        .position(|cmd| matches!(cmd, DisplayCommand::PushPolygonClip(_)))
        .expect("clip-path opens a polygon clip");
    let background_index = commands
        .iter()
        .position(|cmd| matches!(cmd, DisplayCommand::Rect(_)))
        .expect("the element still paints its background");
    assert!(
        clip_index < background_index,
        "clip-path clips the element's own background"
    );
    let (DisplayCommand::PushPolygonClip(clip), rest) = (
        &commands[clip_index],
        &commands[clip_index + 1..],
    ) else {
        unreachable!("checked above")
    };
    assert_eq!((clip.x_px, clip.y_px), (0, 0));
    assert_eq!(clip.width_px, 100);
    assert_eq!(clip.height_px, 50, "the clip grows to the border height");
    assert_eq!(clip.points.len(), 8, "four vertices, two coordinates each");
    assert!(
        rest.iter()
            .any(|cmd| matches!(cmd, DisplayCommand::PopPolygonClip)),
        "the clip closes again"
    );
    // A polygon clip is expressed in percentages, so the paint pass can
    // resolve it against the element's box without re-parsing the CSS.
    let resolved = clip.resolve_points();
    assert!((resolved[0].0 - 0.0).abs() < f32::EPSILON);
    assert!((resolved[0].1 - 31.0).abs() < f32::EPSILON, "62% of 50px");
    assert!((resolved[1].0 - 10.0).abs() < f32::EPSILON);
    assert!((resolved[1].1 - 21.0).abs() < f32::EPSILON, "42% of 50px");
}

#[test]
fn elements_without_clip_path_emit_no_polygon_clip() {
    let doc = crate::html::parse_document(
        r#"<style>.box { width: 100px; height: 50px; background: #112233; }</style><div class="box"></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    assert!(
        !output
            .display_list
            .commands
            .iter()
            .any(|cmd| matches!(cmd, DisplayCommand::PushPolygonClip(_)))
    );
    assert!(
        !output
            .display_list
            .commands
            .iter()
            .any(|cmd| matches!(cmd, DisplayCommand::PopPolygonClip))
    );
}

#[test]
fn nested_clip_path_polygons_balance_their_commands() {
    let doc = crate::html::parse_document(
        r#"<style>
             .outer { position: absolute; left: 0; top: 0; width: 100px; height: 40px;
                      background: #112233;
                      clip-path: polygon(0 0, 100% 0, 100% 100%, 0 100%); }
             .inner { width: 50px; height: 20px; background: #445566;
                      clip-path: polygon(0 0, 100% 0, 100% 100%, 0 100%); }
           </style><div class="outer"><div class="inner"></div></div>"#,
    );
    let viewport = Viewport {
        width_px: 200,
        height_px: 200,
    };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let commands = &output.display_list.commands;
    let opened = commands
        .iter()
        .filter(|cmd| matches!(cmd, DisplayCommand::PushPolygonClip(_)))
        .count();
    let closed = commands
        .iter()
        .filter(|cmd| matches!(cmd, DisplayCommand::PopPolygonClip))
        .count();
    assert_eq!(opened, 2, "outer and inner both clip");
    assert_eq!(closed, opened, "the clip stack stays balanced");
    // Both clips grow to their own element's height: the outer one is the
    // 40px box, the inner one 20px.
    let heights: Vec<i32> = commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushPolygonClip(clip) => Some(clip.height_px),
            _ => None,
        })
        .collect();
    assert_eq!(heights, vec![40, 20]);
}

/// `transform-box: content-box` moves the transform-origin's reference box to
/// the content box: with border 10 and padding 15 the pivot shifts by (25,25)
/// from the border box corner, per css-box-3 section 2.3.
#[test]
fn transform_box_content_reference() {
    let doc = crate::html::parse_document(
        r#"<style>
            #a{position:absolute;left:100px;top:100px;width:100px;height:50px;
               border:10px solid #000;padding:15px;transform:rotate(90deg);
               transform-origin:0 0;transform-box:content-box}
            </style><div id="a"></div>"#,
    );
    let viewport = Viewport { width_px: 400, height_px: 300 };
    let styles = crate::style::StyleComputer::from_document(&doc);
    let output = layout_document(
        &doc,
        &styles,
        &FixedMeasurer,
        viewport,
        &crate::resources::NoResources,
        &mut crate::layout::StyleCache::new(),
        crate::layout::empty_opacity_fades(),
        crate::layout::empty_bg_color_fades(),
        crate::layout::empty_animation_clocks(),
        0.0,
        &std::cell::RefCell::new(TransitionState::new()),
    )
    .unwrap();
    let push = output
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::PushTransform(m) => Some(*m),
            _ => None,
        })
        .next();
    let m = push.expect("PushTransform emitted");
    // The content box's top-left corner is (100+10+15, 100+10+15) = (125,125);
    // rotate(90) about it: translation = O - R*O with R = [[0,-1],[1,0]] gives
    // (125+125, 0) = (250, 0).
    assert!((m[4] - 250.0).abs() < 0.01, "e = 250 for content-box, got {}", m[4]);
    assert!(m[5].abs() < 0.01, "f = 0, got {}", m[5]);
}
