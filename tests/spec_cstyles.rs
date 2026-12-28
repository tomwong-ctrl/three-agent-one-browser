// TEMP (spec round 167): the counter styles deepening (css-counter-styles-3).
// Deleted after verification.
use one_agent_one_browser::browser::BrowserApp;
use one_agent_one_browser::geom::Color;
use one_agent_one_browser::image::Argb32Image;
use one_agent_one_browser::jsbridge::JsBridge;
use one_agent_one_browser::render::{FontMetricsPx, Painter, TextMeasurer, TextStyle, Viewport};
#[derive(Default)]
struct TR { texts: Vec<String> }
impl TextMeasurer for TR {
    fn font_metrics_px(&self, _s: TextStyle) -> FontMetricsPx { FontMetricsPx { ascent_px: 8, descent_px: 2 } }
    fn text_width_px(&self, t: &str, _s: TextStyle) -> Result<i32, String> { Ok(t.chars().count() as i32 * 6) }
}
impl Painter for TR {
    fn clear(&mut self) -> Result<(), String> { Ok(()) }
    fn push_opacity(&mut self, _: u8) -> Result<(), String> { Ok(()) }
    fn pop_opacity(&mut self, _: u8) -> Result<(), String> { Ok(()) }
    fn push_transform(&mut self, _: &[f32; 6]) -> Result<(), String> { Ok(()) }
    fn pop_transform(&mut self) -> Result<(), String> { Ok(()) }
    fn fill_rect(&mut self, _: i32, _: i32, _: i32, _: i32, _: Color) -> Result<(), String> { Ok(()) }
    fn fill_rounded_rect(&mut self, _: i32, _: i32, _: i32, _: i32, _: i32, _: Color) -> Result<(), String> { Ok(()) }
    fn stroke_rounded_rect(&mut self, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: Color) -> Result<(), String> { Ok(()) }
    fn draw_text(&mut self, _: i32, _: i32, t: &str, _: TextStyle) -> Result<(), String> { self.texts.push(t.to_owned()); Ok(()) }
    fn draw_image(&mut self, _: i32, _: i32, _: i32, _: i32, _: &Argb32Image, _: u8) -> Result<(), String> { Ok(()) }
    fn draw_svg(&mut self, _: i32, _: i32, _: i32, _: i32, _: &str, _: u8) -> Result<(), String> { Ok(()) }
    fn flush(&mut self) -> Result<(), String> { Ok(()) }
}

#[test]
fn custom_counter_style_symbolic() {
    if JsBridge::attach().is_none() { return; }
    let html = "<!doctype test><html><head><style>"
        .to_owned()
        + "@counter-style stars { system: symbolic; symbols: \"\u{2b50}\"; suffix: \" \"; }"
        + "ul { margin: 0; list-style-type: stars; }"
        + "</style></head><body><ul><li>one</li><li>two</li></ul></body></html>";
    let mut app = BrowserApp::from_html("cs", &html).unwrap();
    let vp = Viewport { width_px: 300, height_px: 200 };
    let mut rec = TR::default();
    app.render(&mut rec, vp).unwrap();
    println!("CSY = {:?}", rec.texts);
    // symbolic: one star for item 1, two for item 2; the suffix is a space.
    assert!(rec.texts.iter().any(|t| t == "\u{2b50} "), "the first marker");
    assert!(rec.texts.iter().any(|t| t == "\u{2b50}\u{2b50} "), "the second marker");
}

#[test]
fn custom_counter_style_numeric() {
    if JsBridge::attach().is_none() { return; }
    let html = "<!doctype test><html><head><style>"
        .to_owned()
        + "@counter-style bin { system: numeric; symbols: \"0\" \"1\"; suffix: \". \"; }"
        + "ul { margin: 0; list-style-type: bin; }"
        + "</style></head><body><ul><li>a</li><li>b</li><li>c</li><li>d</li></ul></body></html>";
    let mut app = BrowserApp::from_html("cs2", &html).unwrap();
    let vp = Viewport { width_px: 300, height_px: 200 };
    let mut rec = TR::default();
    app.render(&mut rec, vp).unwrap();
    println!("CBIN = {:?}", rec.texts);
    // numeric binary: 1. 10. 11. 100.
    assert!(rec.texts.iter().any(|t| t == "1. "), "1");
    assert!(rec.texts.iter().any(|t| t == "10. "), "10");
    assert!(rec.texts.iter().any(|t| t == "11. "), "11");
    assert!(rec.texts.iter().any(|t| t == "100. "), "100");
}

#[test]
fn counter_reset_increment_parse() {
    if JsBridge::attach().is_none() { return; }
    // counter-reset/increment parse without breaking the list rendering
    // (the full counter() consumption is recorded as the follow-up).
    let html = "<!doctype test><html><head><style>"
        .to_owned()
        + "ul { margin: 0; list-style-type: decimal; counter-reset: item; }"
        + "li { counter-increment: item; }"
        + "</style></head><body><ul><li>one</li><li>two</li></ul></body></html>";
    let mut app = BrowserApp::from_html("cs3", &html).unwrap();
    let vp = Viewport { width_px: 300, height_px: 200 };
    let mut rec = TR::default();
    app.render(&mut rec, vp).unwrap();
    println!("CRI = {:?}", rec.texts);
    assert!(rec.texts.iter().any(|t| t == "1."), "the decimal markers still render");
}
