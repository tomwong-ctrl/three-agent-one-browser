use crate::dom::{Element, Node};
use crate::geom::Color;
use crate::style::CustomProperties;
use std::collections::HashMap;

/// CSS-resolved SVG paint for one element: overrides the fill="…"-style
/// presentation attributes when the subtree is serialised (the CSS cascade
/// outranks presentation attributes per SVG).
#[derive(Clone, Copy, Debug)]
pub(super) struct SvgPaintOverride {
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    pub stroke_width: Option<f32>,
}

/// The same serialization with per-element transform="matrix()" attributes
/// injected (the CSS animation phases baked in for D2D's SVG renderer).
pub(super) fn serialize_element_xml_with_transforms(
    element: &Element,
    vars: &CustomProperties,
    transforms: &HashMap<usize, [f32; 6]>,
    paint: &HashMap<usize, SvgPaintOverride>,
) -> String {
    let mut out = String::new();
    let svg_mode = element.name == "svg";
    write_element_xml(
        element,
        &mut out,
        svg_mode,
        vars,
        Some(transforms),
        Some(paint),
    );
    out
}

fn write_element_xml(
    element: &Element,
    out: &mut String,
    svg_mode: bool,
    vars: &CustomProperties,
    transforms: Option<&HashMap<usize, [f32; 6]>>,
    paint: Option<&HashMap<usize, SvgPaintOverride>>,
) {
    let tag_name = if svg_mode {
        svg_adjust_tag_name(&element.name)
    } else {
        std::borrow::Cow::Borrowed(element.name.as_str())
    };

    out.push('<');
    out.push_str(tag_name.as_ref());

    for (name, value) in element.attributes.to_serialized_pairs() {
        // CSS-resolved paint overrides the presentation attribute (the SVG
        // cascade): skip the attribute and emit the computed value after.
        let overridden = paint
            .and_then(|map| map.get(&(element as *const Element as usize)))
            .map(|over| {
                (name.as_str() == "fill" && over.fill.is_some())
                    || (name.as_str() == "stroke" && over.stroke.is_some())
                    || (name.as_str() == "stroke-width" && over.stroke_width.is_some())
            })
            .unwrap_or(false);
        if overridden {
            continue;
        }
        out.push(' ');
        let name = if svg_mode {
            svg_adjust_attr_name(&name)
        } else {
            std::borrow::Cow::Borrowed(name.as_str())
        };
        // fill/stroke etc. may use var(--custom) — resolve against the
        // element's cascaded custom properties so the rasteriser sees real
        // colours (the pelican's fill="var(--pelican-body)").
        let resolved = vars.resolve_vars(&value);
        let value: std::borrow::Cow<str> = match resolved {
            Some(resolved) => resolved,
            None => std::borrow::Cow::Borrowed(value.as_str()),
        };
        // rgba()/rgb() fills: D2D's SVG renderer ignores the alpha channel,
        // so a translucent shadow paints opaque black. Split into fill +
        // fill-opacity (both part of the SVG subset it honours).
        if svg_mode && name.as_ref() == "fill" && value.starts_with("rgba(") {
            if let Some((hex, alpha)) = split_rgba_fill(&value) {
                out.push_str(" fill=\"");
                out.push_str(&hex);
                out.push_str("\" fill-opacity=\"");
                out.push_str(&alpha);
                out.push('"');
                continue;
            }
        }
        out.push_str(name.as_ref());
        out.push_str("=\"");
        write_xml_escaped(&value, out, true);
        out.push('"');
    }

    // CSS fill/stroke/stroke-width override the presentation attributes.
    if let Some(over) =
        paint.and_then(|map| map.get(&(element as *const Element as usize)))
    {
        if let Some(fill) = over.fill {
            out.push_str(&format!(" fill=\"#{:02x}{:02x}{:02x}\"", fill.r, fill.g, fill.b));
            if fill.a < 255 {
                out.push_str(&format!(
                    " fill-opacity=\"{:.3}\"",
                    fill.a as f32 / 255.0
                ));
            }
        }
        if let Some(stroke) = over.stroke {
            out.push_str(&format!(
                " stroke=\"#{:02x}{:02x}{:02x}\"",
                stroke.r, stroke.g, stroke.b
            ));
            if stroke.a < 255 {
                out.push_str(&format!(
                    " stroke-opacity=\"{:.3}\"",
                    stroke.a as f32 / 255.0
                ));
            }
        }
        if let Some(width) = over.stroke_width {
            out.push_str(&format!(" stroke-width=\"{width}\""));
        }
    }

    // The baked animation phase: transform="matrix(a,b,c,d,e,f)" replaces
    // the element's static transform for this frame (D2D's SVG renderer
    // honours matrix transforms per group).
    if let Some(map) = transforms {
        if let Some(m) = map.get(&(element as *const Element as usize)) {
            out.push_str(" transform=\"matrix(");
            for (i, v) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&format!("{v}"));
            }
            out.push_str(")\"");
        }
    }

    out.push('>');
    for child in &element.children {
        match child {
            Node::Text(text) => write_xml_escaped(text, out, false),
            Node::Element(child) => {
                write_element_xml(child, out, svg_mode, vars, transforms, paint)
            }
        }
    }
    out.push_str("</");
    out.push_str(tag_name.as_ref());
    out.push('>');
}

/// `rgba(r,g,b,a)` → `(#rrggbb, a)` for the fill+fill-opacity split.
fn split_rgba_fill(value: &str) -> Option<(String, String)> {
    let inner = value.strip_prefix("rgba(")?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return None;
    }
    let r: u8 = parts[0].parse().ok()?;
    let g: u8 = parts[1].parse().ok()?;
    let b: u8 = parts[2].parse().ok()?;
    let a: f32 = parts[3].parse().ok()?;
    Some((format!("#{r:02x}{g:02x}{b:02x}"), format!("{a}")))
}

fn write_xml_escaped(value: &str, out: &mut String, for_attribute: bool) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if for_attribute => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn svg_adjust_tag_name(name: &str) -> std::borrow::Cow<'_, str> {
    match name {
        "altglyph" => std::borrow::Cow::Borrowed("altGlyph"),
        "altglyphdef" => std::borrow::Cow::Borrowed("altGlyphDef"),
        "altglyphitem" => std::borrow::Cow::Borrowed("altGlyphItem"),
        "animatecolor" => std::borrow::Cow::Borrowed("animateColor"),
        "animatemotion" => std::borrow::Cow::Borrowed("animateMotion"),
        "animatetransform" => std::borrow::Cow::Borrowed("animateTransform"),
        "clippath" => std::borrow::Cow::Borrowed("clipPath"),
        "feblend" => std::borrow::Cow::Borrowed("feBlend"),
        "fecolormatrix" => std::borrow::Cow::Borrowed("feColorMatrix"),
        "fecomponenttransfer" => std::borrow::Cow::Borrowed("feComponentTransfer"),
        "fecomposite" => std::borrow::Cow::Borrowed("feComposite"),
        "feconvolvematrix" => std::borrow::Cow::Borrowed("feConvolveMatrix"),
        "fediffuselighting" => std::borrow::Cow::Borrowed("feDiffuseLighting"),
        "fedisplacementmap" => std::borrow::Cow::Borrowed("feDisplacementMap"),
        "fedistantlight" => std::borrow::Cow::Borrowed("feDistantLight"),
        "fedropshadow" => std::borrow::Cow::Borrowed("feDropShadow"),
        "feflood" => std::borrow::Cow::Borrowed("feFlood"),
        "fefunca" => std::borrow::Cow::Borrowed("feFuncA"),
        "fefuncb" => std::borrow::Cow::Borrowed("feFuncB"),
        "fefuncg" => std::borrow::Cow::Borrowed("feFuncG"),
        "fefuncr" => std::borrow::Cow::Borrowed("feFuncR"),
        "fegaussianblur" => std::borrow::Cow::Borrowed("feGaussianBlur"),
        "feimage" => std::borrow::Cow::Borrowed("feImage"),
        "femerge" => std::borrow::Cow::Borrowed("feMerge"),
        "femergenode" => std::borrow::Cow::Borrowed("feMergeNode"),
        "femorphology" => std::borrow::Cow::Borrowed("feMorphology"),
        "feoffset" => std::borrow::Cow::Borrowed("feOffset"),
        "fepointlight" => std::borrow::Cow::Borrowed("fePointLight"),
        "fespecularlighting" => std::borrow::Cow::Borrowed("feSpecularLighting"),
        "fespotlight" => std::borrow::Cow::Borrowed("feSpotLight"),
        "fetile" => std::borrow::Cow::Borrowed("feTile"),
        "feturbulence" => std::borrow::Cow::Borrowed("feTurbulence"),
        "foreignobject" => std::borrow::Cow::Borrowed("foreignObject"),
        "glyphref" => std::borrow::Cow::Borrowed("glyphRef"),
        "lineargradient" => std::borrow::Cow::Borrowed("linearGradient"),
        "radialgradient" => std::borrow::Cow::Borrowed("radialGradient"),
        "textpath" => std::borrow::Cow::Borrowed("textPath"),
        _ => std::borrow::Cow::Borrowed(name),
    }
}

fn svg_adjust_attr_name(name: &str) -> std::borrow::Cow<'_, str> {
    match name {
        "attributename" => std::borrow::Cow::Borrowed("attributeName"),
        "attributetype" => std::borrow::Cow::Borrowed("attributeType"),
        "basefrequency" => std::borrow::Cow::Borrowed("baseFrequency"),
        "baseprofile" => std::borrow::Cow::Borrowed("baseProfile"),
        "clippathunits" => std::borrow::Cow::Borrowed("clipPathUnits"),
        "diffuseconstant" => std::borrow::Cow::Borrowed("diffuseConstant"),
        "edgemode" => std::borrow::Cow::Borrowed("edgeMode"),
        "filterunits" => std::borrow::Cow::Borrowed("filterUnits"),
        "glyphref" => std::borrow::Cow::Borrowed("glyphRef"),
        "gradienttransform" => std::borrow::Cow::Borrowed("gradientTransform"),
        "gradientunits" => std::borrow::Cow::Borrowed("gradientUnits"),
        "kernelmatrix" => std::borrow::Cow::Borrowed("kernelMatrix"),
        "kernelunitlength" => std::borrow::Cow::Borrowed("kernelUnitLength"),
        "keypoints" => std::borrow::Cow::Borrowed("keyPoints"),
        "keysplines" => std::borrow::Cow::Borrowed("keySplines"),
        "keytimes" => std::borrow::Cow::Borrowed("keyTimes"),
        "lengthadjust" => std::borrow::Cow::Borrowed("lengthAdjust"),
        "limitingconeangle" => std::borrow::Cow::Borrowed("limitingConeAngle"),
        "markerheight" => std::borrow::Cow::Borrowed("markerHeight"),
        "markerunits" => std::borrow::Cow::Borrowed("markerUnits"),
        "markerwidth" => std::borrow::Cow::Borrowed("markerWidth"),
        "maskcontentunits" => std::borrow::Cow::Borrowed("maskContentUnits"),
        "maskunits" => std::borrow::Cow::Borrowed("maskUnits"),
        "numoctaves" => std::borrow::Cow::Borrowed("numOctaves"),
        "pathlength" => std::borrow::Cow::Borrowed("pathLength"),
        "patterncontentunits" => std::borrow::Cow::Borrowed("patternContentUnits"),
        "patterntransform" => std::borrow::Cow::Borrowed("patternTransform"),
        "patternunits" => std::borrow::Cow::Borrowed("patternUnits"),
        "pointsatx" => std::borrow::Cow::Borrowed("pointsAtX"),
        "pointsaty" => std::borrow::Cow::Borrowed("pointsAtY"),
        "pointsatz" => std::borrow::Cow::Borrowed("pointsAtZ"),
        "preservealpha" => std::borrow::Cow::Borrowed("preserveAlpha"),
        "preserveaspectratio" => std::borrow::Cow::Borrowed("preserveAspectRatio"),
        "primitiveunits" => std::borrow::Cow::Borrowed("primitiveUnits"),
        "refx" => std::borrow::Cow::Borrowed("refX"),
        "refy" => std::borrow::Cow::Borrowed("refY"),
        "repeatcount" => std::borrow::Cow::Borrowed("repeatCount"),
        "repeatdur" => std::borrow::Cow::Borrowed("repeatDur"),
        "requiredextensions" => std::borrow::Cow::Borrowed("requiredExtensions"),
        "requiredfeatures" => std::borrow::Cow::Borrowed("requiredFeatures"),
        "specularconstant" => std::borrow::Cow::Borrowed("specularConstant"),
        "specularexponent" => std::borrow::Cow::Borrowed("specularExponent"),
        "spreadmethod" => std::borrow::Cow::Borrowed("spreadMethod"),
        "startoffset" => std::borrow::Cow::Borrowed("startOffset"),
        "stddeviation" => std::borrow::Cow::Borrowed("stdDeviation"),
        "stitchtiles" => std::borrow::Cow::Borrowed("stitchTiles"),
        "surfacescale" => std::borrow::Cow::Borrowed("surfaceScale"),
        "systemlanguage" => std::borrow::Cow::Borrowed("systemLanguage"),
        "tablevalues" => std::borrow::Cow::Borrowed("tableValues"),
        "targetx" => std::borrow::Cow::Borrowed("targetX"),
        "targety" => std::borrow::Cow::Borrowed("targetY"),
        "textlength" => std::borrow::Cow::Borrowed("textLength"),
        "viewbox" => std::borrow::Cow::Borrowed("viewBox"),
        "xchannelselector" => std::borrow::Cow::Borrowed("xChannelSelector"),
        "ychannelselector" => std::borrow::Cow::Borrowed("yChannelSelector"),
        "zoomandpan" => std::borrow::Cow::Borrowed("zoomAndPan"),
        _ => std::borrow::Cow::Borrowed(name),
    }
}

