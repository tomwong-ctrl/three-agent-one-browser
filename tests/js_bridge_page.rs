// Integration test for the JS engine bridge. Runs only when jsbridge.dll is
// present (env OAB_JSBIDGE, exe dir, or D:\browser\build-jsbridge\Release);
// otherwise it prints a note and passes.

use one_agent_one_browser::browser::BrowserApp;
use one_agent_one_browser::dom::{Document, Element, Node};
use one_agent_one_browser::geom::Color;
use one_agent_one_browser::image::Argb32Image;
use one_agent_one_browser::jsbridge::JsBridge;
use one_agent_one_browser::render::{FontMetricsPx, Painter, TextMeasurer, TextStyle, Viewport};

struct NoopPainter;

impl TextMeasurer for NoopPainter {
    fn font_metrics_px(&self, _style: TextStyle) -> FontMetricsPx {
        FontMetricsPx {
            ascent_px: 8,
            descent_px: 2,
        }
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

const PAGE: &str = r#"<!doctype html>
<html><body>
<div id="out">init</div>
<canvas id="cv" width="24" height="16"></canvas>
<script>
document.getElementById('out').textContent = 'changed';
var ctx = document.getElementById('cv').getContext('2d');
ctx.fillStyle = 'rgb(255,0,0)';
ctx.fillRect(0, 0, 24, 16);
</script>
</body></html>"#;

#[test]
fn js_page_updates_dom_and_canvas() {
    if JsBridge::attach().is_none() {
        println!("skipping js_page_updates_dom_and_canvas: jsbridge.dll not found");
        return;
    }

    let mut app = BrowserApp::from_html("js-bridge-test", PAGE).unwrap();
    let viewport = Viewport {
        width_px: 320,
        height_px: 240,
    };
    let mut painter = NoopPainter;

    // First render lays out the initial DOM and publishes viewport/canvas rects.
    app.render(&mut painter, viewport).unwrap();

    for _ in 0..10 {
        let _ = app.tick().unwrap();
    }

    app.render(&mut painter, viewport).unwrap();

    let out = find_element_by_id(app.document(), "out").expect("script kept #out in the DOM");
    let text = element_text(out).join("");
    assert!(
        text.contains("changed") && !text.contains("init"),
        "script did not update #out text: {text:?}"
    );

    let frames = app.canvas_frames();
    assert!(!frames.is_empty(), "no canvas frames were captured");
    let frame = frames[0].as_ref().expect("canvas frame 0 has pixels");
    assert!(
        frame.data.iter().any(|&byte| byte != 0),
        "canvas frame 0 is blank"
    );
}

fn find_element_by_id<'a>(document: &'a Document, id: &str) -> Option<&'a Element> {
    fn walk<'a>(element: &'a Element, id: &str) -> Option<&'a Element> {
        if element.attributes.id.as_deref() == Some(id) {
            return Some(element);
        }
        for child in &element.children {
            if let Node::Element(child) = child {
                if let Some(found) = walk(child, id) {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(&document.root, id)
}

fn element_text(element: &Element) -> Vec<String> {
    element
        .children
        .iter()
        .filter_map(|child| match child {
            Node::Text(text) => Some(text.clone()),
            Node::Element(_) => None,
        })
        .collect()
}
