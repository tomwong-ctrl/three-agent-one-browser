use super::*;

#[test]
fn stylesheets_are_parsed_once_and_reused_across_viewports() {
    crate::css::reset_stylesheet_parse_call_count();
    let html = "<style>body { margin: 0; }</style><style>p { color: #123456; }</style><p>t</p>";

    let mut app = BrowserApp::from_html("test", html).unwrap();
    let parsed = crate::css::stylesheet_parse_call_count();
    assert_eq!(parsed, 2);

    app.ensure_styles_for_viewport(Viewport {
        width_px: 320,
        height_px: 200,
    })
    .unwrap();
    app.ensure_styles_for_viewport(Viewport {
        width_px: 480,
        height_px: 200,
    })
    .unwrap();

    assert_eq!(crate::css::stylesheet_parse_call_count(), parsed);
}
