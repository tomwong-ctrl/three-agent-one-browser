use crate::render::{Painter, Viewport};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickResult {
    pub needs_redraw: bool,
    pub ready_for_screenshot: bool,
    pub pending_resources: usize,
    /// The page locked the pointer (the window hides + recenters the cursor).
    pub pointer_locked: bool,
}

pub trait App {
    fn tick(&mut self) -> Result<TickResult, String>;
    fn render(&mut self, painter: &mut dyn Painter, viewport: Viewport) -> Result<(), String>;

    /// Informs the app of the viewport size BEFORE the first tick. Page
    /// scripts run while the document loads (inside `tick`), and they read
    /// `window.innerWidth`/`innerHeight` at that moment — without this the
    /// JS bridge reports 0 and canvas pages size themselves to nothing.
    fn set_viewport(&mut self, _viewport: Viewport) {}

    fn navigate_back(&mut self) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }

    fn mouse_down(
        &mut self,
        _x_px: i32,
        _y_px: i32,
        _viewport: Viewport,
    ) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }

    fn mouse_up(
        &mut self,
        _x_px: i32,
        _y_px: i32,
        _viewport: Viewport,
    ) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }

    fn mouse_move(
        &mut self,
        _x_px: i32,
        _y_px: i32,
        _viewport: Viewport,
    ) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }

    fn key_down(&mut self, _key: &str, _code: &str) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }

    fn key_up(&mut self, _key: &str, _code: &str) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }

    fn mouse_wheel(&mut self, _delta_y_px: i32, _viewport: Viewport) -> Result<TickResult, String> {
        Ok(TickResult::default())
    }
}
