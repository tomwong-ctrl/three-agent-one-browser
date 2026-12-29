mod d2d;
mod d3d11;
mod dwrite;
mod gdi;
mod headless;
mod painter;
mod scale;
mod scaled;
mod svg;
pub(crate) mod svg_raster;
mod wstr;
mod windowed;

use super::WindowOptions;
use crate::app::App;

/// Warps the OS cursor (the test hooks' pointer simulation).
pub fn set_cursor_pos(x: i32, y: i32) {
    windowed::set_cursor_pos(x, y);
}

pub fn run_window<A: App>(title: &str, options: WindowOptions, app: &mut A) -> Result<(), String> {
    if options.headless {
        return headless::run(options, app);
    }
    windowed::run(title, options, app)
}
