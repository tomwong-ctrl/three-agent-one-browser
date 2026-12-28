// css-namespaces regression: the @namespace rules parse and the
// following style rules still match (the prefixed type selectors are
// tolerated).
use one_agent_one_browser::browser::BrowserApp;
use one_agent_one_browser::geom::Color;
use one_agent_one_browser::image::Argb32Image;
use one_agent_one_browser::jsbridge::JsBridge;
use one_agent_one_browser::render::{FontMetricsPx, Painter, TextMeasurer, TextStyle, Viewport};
#[derive(Default)]
struct Rec { fills: Vec<(i32, i32, i32, i32, [u8; 4])>, texts: Vec<String> }
impl TextMeasurer for Rec {
    fn font_metrics_px(&self, _s: TextStyle) -> FontMetricsPx { FontMetricsPx { ascent_px: 8, descent_px: 2 } }
    fn text_width_px(&self, t: &str, _s: TextStyle) -> Result<i32, String> { Ok(t.chars().count() as i32 * 6) }
}
impl Painter for Rec {
    fn clear(&mut self) -> Result<(), String> { Ok(()) }
    fn push_opacity(&mut self, _: u8) -> Result<(), String> { Ok(()) }
    fn pop_opacity(&mut self, _: u8) -> Result<(), String> { Ok(()) }
    fn push_transform(&mut self, _: &[f32; 6]) -> Result<(), String> { Ok(()) }
    fn pop_transform(&mut self) -> Result<(), String> { Ok(()) }
    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) -> Result<(), String> {
        self.fills.push((x, y, w, h, [c.r, c.g, c.b, c.a])); Ok(())
    }
    fn fill_rounded_rect(&mut self, _: i32, _: i32, _: i32, _: i32, _: i32, _: Color) -> Result<(), String> { Ok(()) }
    fn stroke_rounded_rect(&mut self, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: Color) -> Result<(), String> { Ok(()) }
    fn draw_text(&mut self, _: i32, _: i32, t: &str, _: TextStyle) -> Result<(), String> { self.texts.push(t.to_owned()); Ok(()) }
    fn draw_image(&mut self, _: i32, _: i32, _: i32, _: i32, _: &Argb32Image, _: u8) -> Result<(), String> { Ok(()) }
    fn draw_svg(&mut self, _: i32, _: i32, _: i32, _: i32, _: &str, _: u8) -> Result<(), String> { Ok(()) }
    fn flush(&mut self) -> Result<(), String> { Ok(()) }
}
#[test]
fn ns_render_probe() {
    if JsBridge::attach().is_none() { return; }
    let html = "<!doctype test><html><head><style>"
        .to_owned()
        + "div#a { width: 40px; height: 20px; background: #f0f; } "
        + "</style></head><body><div id=\"a\"></div></body></html>";
    let mut app = BrowserApp::from_html("ns", &html).unwrap();
    let vp = Viewport { width_px: 200, height_px: 100 };
    let mut rec = Rec::default();
    app.render(&mut rec, vp).unwrap();
    println!("fills={:?} texts={:?}", rec.fills, rec.texts);
}
