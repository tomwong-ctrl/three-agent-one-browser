// windows painter (touched)
use super::d2d;
use super::d3d11;
use super::dwrite;
use super::gdi;
use super::svg;
use super::wstr;
use crate::debug;
use crate::geom::Color;
use crate::image::{Argb32Image, RgbImage};
use crate::render::{FontMetricsPx, Painter, TextMeasurer, TextStyle, Viewport};
use crate::style::FontFamily;
use crate::win::stream;
use crate::win::com::ComPtr;
use core::ffi::c_void;
use std::collections::HashMap;

type HWND = *mut c_void;

const MAX_TEXT_LAYOUT_EXTENT_PX: f32 = 1_000_000.0;

pub(super) struct WinPainter {
    hwnd: Option<HWND>,
    width_px: i32,
    height_px: i32,
    bgra: Vec<u8>,
    /// When false, flush skips syncing `bgra` (only the screenshot path needs
    /// CPU pixels) and presents straight from the mapped readback bits.
    cpu_copy_enabled: bool,
    in_draw: bool,
    opacity_layers: Vec<ComPtr<d2d::ID2D1Layer>>,
    clip_layers: Vec<ComPtr<d2d::ID2D1Layer>>,
    /// css2.1 section 11.1.2: the axis-aligned clip depth (the D2D push/pop
    /// pair no longer rides the layer list).
    clip_depth: i32,
    transform_stack: Vec<d2d::D2D1_MATRIX_3X2_F>,
    transform_current: d2d::D2D1_MATRIX_3X2_F,
    brush_cache: HashMap<u32, ComPtr<d2d::ID2D1SolidColorBrush>>,
    /// Per-run advance widths without letter-spacing: the letter-spacing
    /// paint path measures one character at a time, and a layout creation
    /// per character per frame dominated animated pages' paint cost.
    text_advance_cache: std::cell::RefCell<HashMap<(FontKey, String), i32>>,
    text_formats: std::cell::RefCell<HashMap<FontKey, ComPtr<dwrite::IDWriteTextFormat>>>,
    font_metrics: std::cell::RefCell<HashMap<FontKey, FontMetricsPx>>,
    /// Text measurement cache: (font, letter spacing, text) -> width px.
    /// DirectWrite layout creation per run is the dominant cost of animated
    /// pages' per-frame relayouts; HUD/game text repeats every frame.
    text_width_cache:
        std::cell::RefCell<HashMap<(FontKey, i32, String), i32>>,
    /// Rasterised radial gradients keyed by the gradient's Debug rendering
    /// (complete and collision-free); a full-window scrim re-rasterised every
    /// frame measured ~8 ms. Small map, linear scan (a page has a handful of
    /// distinct gradients).
    radial_gradient_cache:
        std::cell::RefCell<Vec<(String, std::sync::Arc<crate::image::Argb32Image>)>>,

    _d3d: d3d11::D3DDevices,
    _d2d_factory: ComPtr<d2d::ID2D1Factory1>,
    _d2d_device: ComPtr<d2d::ID2D1Device>,
    d2d_ctx: ComPtr<d2d::ID2D1DeviceContext5>,
    d2d_target: ComPtr<d2d::ID2D1Bitmap1>,
    d2d_readback: ComPtr<d2d::ID2D1Bitmap1>,
    dwrite_factory: ComPtr<dwrite::IDWriteFactory>,

}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct FontKey {
    family: FontFamily,
    italic: bool,
    stretch_pct: u16,
    size_px: i32,
    bold: bool,
    locale: crate::style::TextLocale,
    font_weight: u16,
}

impl WinPainter {
    pub(super) fn new(viewport: Viewport, hwnd: Option<HWND>) -> Result<Self, String> {
        let (width_px, height_px) = validate_viewport(viewport)?;

        let d3d = d3d11::create_d3d_devices()?;
        let d2d_factory = d2d::create_factory1()?;
        let d2d_device = d2d::factory_create_device(
            &d2d_factory,
            d3d.dxgi_device.as_ptr().cast::<c_void>(),
        )
        .map_err(|err| err.message())?;
        let d2d_ctx = d2d::device_create_device_context(&d2d_device).map_err(|err| err.message())?;

        d2d::ctx_set_unit_mode(&d2d_ctx, d2d::D2D1_UNIT_MODE_PIXELS);
        d2d::ctx_set_text_antialias_mode(&d2d_ctx, d2d::D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        d2d::ctx_set_transform(&d2d_ctx, &d2d::D2D1_IDENTITY_MATRIX);

        let dwrite_factory = dwrite::create_factory()?;

        let (d2d_target, d2d_readback, bgra) = create_back_buffers(&d2d_ctx, width_px, height_px)?;
        d2d::ctx_set_target(&d2d_ctx, &d2d_target);

        Ok(Self {
            hwnd,
            width_px,
            height_px,
            bgra,
            cpu_copy_enabled: false,
            in_draw: false,
            opacity_layers: Vec::new(),
            clip_layers: Vec::new(),
            clip_depth: 0,
            transform_stack: Vec::new(),
            transform_current: d2d::D2D1_IDENTITY_MATRIX,
            brush_cache: HashMap::new(),
            text_advance_cache: std::cell::RefCell::new(HashMap::new()),
            text_formats: std::cell::RefCell::new(HashMap::new()),
            font_metrics: std::cell::RefCell::new(HashMap::new()),
    text_width_cache: std::cell::RefCell::new(HashMap::new()),
            radial_gradient_cache: std::cell::RefCell::new(Vec::new()),
            _d3d: d3d,
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            d2d_ctx,
            d2d_target,
            d2d_readback,
            dwrite_factory,
        })
    }


    /// Enables the CPU-side back-buffer mirror (`capture_back_buffer_rgb`).
    /// Only the screenshot path reads pixels back; the live window presents
    /// straight from the mapped readback bits.
    pub(super) fn set_cpu_copy_enabled(&mut self, enabled: bool) {
        self.cpu_copy_enabled = enabled;
    }

    /// True when the live window presents asynchronously: flush only queues a
    /// copy, and `present_pending` maps + shows the previous frame's copy.
    /// True when the live window presents asynchronously: flush only queues a
    /// copy, and `present_pending` maps + shows the previous frame's copy.
    fn async_present(&self) -> bool {
        // DISABLED: the two-phase present causes intermittent black frames in
        // interactive mode (the Map in present_pending can return stale data
        // when D2D's internal batching hasn't flushed the copy yet).
        // Re-enable after adding a D3D11 fence between flush and present_pending.
        false && !self.cpu_copy_enabled && self.hwnd.is_some()
    }

    /// Presents the copy queued by the last flush: Map (no stall — the GPU had
    /// a whole frame), fill the GDI mirror, blit to the window. Called right
    /// before the next paint so the Map sits outside the GPU-wait path.
    pub(super) fn present_pending(&mut self) -> Result<(), String> {
        if !self.async_present() {
            return Ok(());
        }
        let mapped = d2d::bitmap_map(&self.d2d_readback, d2d::D2D1_MAP_OPTIONS_READ)
            .map_err(|err| err.message())?;
        if mapped.bits.is_null() {
            let _ = d2d::bitmap_unmap(&self.d2d_readback);
            return Err("ID2D1Bitmap1::Map returned null bits".to_owned());
        }
        let row_bytes = (self.width_px as usize)
            .checked_mul(4)
            .ok_or_else(|| "Back buffer row size overflow".to_owned())?;
        let height_usize: usize = self
            .height_px
            .try_into()
            .map_err(|_| "Back buffer height out of range".to_owned())?;
        let contiguous = mapped.pitch as usize == row_bytes;
        let hwnd = self.hwnd.expect("async_present implies a window");
        if contiguous {
            let src = unsafe {
                std::slice::from_raw_parts(
                    mapped.bits.cast::<u8>(),
                    row_bytes.saturating_mul(height_usize),
                )
            };
            gdi::blit_bgra(hwnd, self.width_px, self.height_px, src)?;
        } else {
            self.fill_bgra_from_map(&mapped);
            gdi::blit_bgra(hwnd, self.width_px, self.height_px, &self.bgra)?;
        }
        d2d::bitmap_unmap(&self.d2d_readback).map_err(|err| err.message())
    }

    pub(super) fn ensure_back_buffer(&mut self, viewport: Viewport) -> Result<(), String> {
        let (width_px, height_px) = validate_viewport(viewport)?;
        if width_px == self.width_px && height_px == self.height_px {
            return Ok(());
        }

        if self.in_draw {
            let _ = d2d::ctx_end_draw(&self.d2d_ctx);
            self.in_draw = false;
        }

        if !self.opacity_layers.is_empty() {
            debug::log(
                debug::Target::Render,
                debug::Level::Warn,
                format_args!(
                    "Windows painter: opacity stack was not empty during resize (depth={})",
                    self.opacity_layers.len()
                ),
            );
            while self.opacity_layers.pop().is_some() {
                d2d::ctx_pop_layer(&self.d2d_ctx);
            }
        }
        while self.clip_layers.pop().is_some() {
            d2d::ctx_pop_layer(&self.d2d_ctx);
        }

        let (target, readback, bgra) = create_back_buffers(&self.d2d_ctx, width_px, height_px)?;
        self.d2d_target = target;
        self.d2d_readback = readback;
        self.bgra = bgra;
        self.width_px = width_px;
        self.height_px = height_px;

        d2d::ctx_set_target(&self.d2d_ctx, &self.d2d_target);
        d2d::ctx_set_transform(&self.d2d_ctx, &d2d::D2D1_IDENTITY_MATRIX);
        self.brush_cache.clear();
        // The cached bitmap's size no longer matches the new frame geometry.

        Ok(())
    }

    pub(super) fn capture_back_buffer_rgb(&self) -> Result<RgbImage, String> {
        debug_assert!(
            self.cpu_copy_enabled,
            "capture_back_buffer_rgb requires set_cpu_copy_enabled(true)"
        );
        let width_u32: u32 = self
            .width_px
            .try_into()
            .map_err(|_| "Screenshot width out of range".to_owned())?;
        let height_u32: u32 = self
            .height_px
            .try_into()
            .map_err(|_| "Screenshot height out of range".to_owned())?;

        let expected_len = (width_u32 as usize)
            .checked_mul(height_u32 as usize)
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or_else(|| "Screenshot buffer size overflow".to_owned())?;
        let mut rgb = Vec::with_capacity(expected_len);

        for chunk in self.bgra.chunks_exact(4) {
            rgb.push(chunk[2]);
            rgb.push(chunk[1]);
            rgb.push(chunk[0]);
        }

        RgbImage::new(width_u32, height_u32, rgb)
    }

    /// Copies a mapped readback into `bgra`, honouring the map's row pitch.
    fn fill_bgra_from_map(&mut self, mapped: &d2d::D2D1_MAPPED_RECT) {
        let row_bytes = (self.width_px as usize)
            .checked_mul(4)
            .unwrap_or(0);
        let height_usize: usize = self.height_px.max(0) as usize;
        let expected_len = row_bytes * height_usize;
        if self.bgra.len() != expected_len {
            self.bgra.resize(expected_len, 0);
        }
        if row_bytes == 0 {
            return;
        }
        let src_pitch: usize = mapped.pitch as usize;
        for row in 0..height_usize {
            let src = unsafe {
                std::slice::from_raw_parts(
                    mapped.bits.add(row.saturating_mul(src_pitch)),
                    src_pitch,
                )
            };
            let dst_offset = row.saturating_mul(row_bytes);
            if let Some(dst) = self.bgra.get_mut(dst_offset..dst_offset + row_bytes) {
                dst.copy_from_slice(&src[..row_bytes]);
            }
        }
    }

    fn begin_draw_if_needed(&mut self) {
        if self.in_draw {
            return;
        }
        d2d::ctx_begin_draw(&self.d2d_ctx);
        d2d::ctx_set_unit_mode(&self.d2d_ctx, d2d::D2D1_UNIT_MODE_PIXELS);
        let mode = if self.clip_layers.is_empty() && self.opacity_layers.is_empty() {
            d2d::D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE
        } else {
            // ClearType text vanishes or half-draws inside a pushed D2D
            // layer; grayscale renders correctly everywhere.
            d2d::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
        };
        d2d::ctx_set_text_antialias_mode(&self.d2d_ctx, mode);
        d2d::ctx_set_transform(&self.d2d_ctx, &d2d::D2D1_IDENTITY_MATRIX);
        self.in_draw = true;
    }

    fn brush_for(&mut self, color: Color) -> Result<*mut d2d::ID2D1SolidColorBrush, String> {
        let key = (u32::from(color.r) << 24)
            | (u32::from(color.g) << 16)
            | (u32::from(color.b) << 8)
            | u32::from(color.a);
        if !self.brush_cache.contains_key(&key) {
            let brush = d2d::ctx_create_solid_color_brush(&self.d2d_ctx, &to_d2d_color(color))
                .map_err(|err| err.message())?;
            self.brush_cache.insert(key, brush);
        }
        self.brush_cache
            .get(&key)
            .map(|brush| brush.as_ptr())
            .ok_or_else(|| "Internal error: brush cache missing entry".to_owned())
    }

    fn text_format_ptr(&self, style: TextStyle) -> Result<*mut dwrite::IDWriteTextFormat, String> {
        let key = FontKey {
            family: style.font_family,
            size_px: style.font_size_px.max(1),
            italic: style.italic,
                stretch_pct: style.font_stretch_pct,
                bold: style.bold,
            locale: style.locale,
            font_weight: style.font_weight,
        };

        let mut cache = self.text_formats.borrow_mut();
        if !cache.contains_key(&key) {
            let family_name = match key.family {
                FontFamily::SansSerif => "Segoe UI".to_string(),
                FontFamily::Serif => "Times New Roman".to_string(),
                FontFamily::Monospace => "Consolas".to_string(),
                FontFamily::Named(id) => crate::style::font_family_name(id),
            };
            let family_w = wstr::utf16_nul(&family_name);
            // The locale selects DirectWrite's fallback font for scripts the
            // family lacks (CJK): zh-cn picks the Simplified Chinese face,
            // en-us picks another one with different glyph metrics.
            let locale_w = wstr::utf16_nul(key.locale.name());
            // DirectWrite's weight constants are the CSS numbers (400 normal,
            // 700 bold): 800 picks a heavier face than 700, exactly like the
            // CSS weight does.
            let weight = key.font_weight.max(1).min(1000) as u32;

            // css-fonts-3 sections 3.3/3.4: the italic face and the stretch
            // percent (DWrite's stretch constants are the percentages scaled
            // 1..9, so 100 = NORMAL).
            let font_style = if key.italic {
                dwrite::DWRITE_FONT_STYLE_ITALIC
            } else {
                dwrite::DWRITE_FONT_STYLE_NORMAL
            };
            let font_stretch = (key.stretch_pct as f32 / 100.0 * 4.0 + 1.0)
                .round()
                .clamp(1.0, 9.0) as u32;
            let format = dwrite::create_text_format(
                &self.dwrite_factory,
                family_w.as_ptr(),
                locale_w.as_ptr(),
                weight,
                font_style,
                font_stretch,
                key.size_px as f32,
            )
            .map_err(|err| err.message())?;
            cache.insert(key, format);
        }

        cache
            .get(&key)
            .map(|fmt| fmt.as_ptr())
            .ok_or_else(|| "Internal error: text format cache missing entry".to_owned())
    }

    fn text_width_no_spacing(&self, text: &str, style: TextStyle) -> Result<i32, String> {
        if text.is_empty() {
            return Ok(0);
        }

        // Cached: the letter-spacing paint path measures each character of
        // every run every frame (advance + draw), and a layout creation per
        // measurement per frame dominated animated pages' paint cost.
        let key = (
            FontKey {
                family: style.font_family,
                size_px: style.font_size_px,
                italic: style.italic,
                stretch_pct: style.font_stretch_pct,
                bold: style.bold,
                locale: style.locale,
                font_weight: style.font_weight,
            },
            text.to_owned(),
        );
        if let Some(width) = self.text_advance_cache.borrow().get(&key) {
            return Ok(*width);
        }

        let format_ptr = self.text_format_ptr(style)?;
        let text_w: Vec<u16> = text.encode_utf16().collect();
        let len: u32 = text_w
            .len()
            .try_into()
            .map_err(|_| "Text is too large".to_owned())?;
        let layout = dwrite::create_text_layout(
            &self.dwrite_factory,
            text_w.as_ptr(),
            len,
            format_ptr,
            MAX_TEXT_LAYOUT_EXTENT_PX,
            MAX_TEXT_LAYOUT_EXTENT_PX,
        )
        .map_err(|err| err.message())?;

        let metrics = dwrite::text_layout_get_metrics(&layout).map_err(|err| err.message())?;
        let w = metrics.width_including_trailing_whitespace;
        if !w.is_finite() || w <= 0.0 {
            return Ok(0);
        }

        let w = w.round() as i64;
        let width = w.clamp(0, i64::from(i32::MAX)) as i32;
        {
            let mut cache = self.text_advance_cache.borrow_mut();
            if cache.len() >= 8192 {
                cache.clear();
            }
            cache.insert(key, width);
        }
        Ok(width)
    }

    fn draw_text_run(&mut self, x_px: i32, baseline_y_px: i32, text: &str, style: TextStyle) -> Result<(), String> {
        if text.is_empty() || style.color.a == 0 {
            return Ok(());
        }


        let metrics = self.font_metrics_px(style);
        let origin = d2d::D2D1_POINT_2F {
            x: x_px as f32,
            y: baseline_y_px.saturating_sub(metrics.ascent_px) as f32,
        };

        let format_ptr = self.text_format_ptr(style)?;
        let text_w: Vec<u16> = text.encode_utf16().collect();
        let len: u32 = text_w
            .len()
            .try_into()
            .map_err(|_| "Text is too large".to_owned())?;
        let layout = dwrite::create_text_layout(
            &self.dwrite_factory,
            text_w.as_ptr(),
            len,
            format_ptr,
            MAX_TEXT_LAYOUT_EXTENT_PX,
            MAX_TEXT_LAYOUT_EXTENT_PX,
        )
        .map_err(|err| err.message())?;

        self.begin_draw_if_needed();
        let brush = self.brush_for(style.color)?;
        d2d::ctx_draw_text_layout(
            &self.d2d_ctx,
            origin,
            layout.as_ptr().cast::<c_void>(),
            brush,
            d2d::D2D1_DRAW_TEXT_OPTIONS_NONE,
            dwrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        Ok(())
    }
}

impl TextMeasurer for WinPainter {
    fn font_metrics_px(&self, style: TextStyle) -> FontMetricsPx {
        let key = FontKey {
            family: style.font_family,
            size_px: style.font_size_px.max(1),
            italic: style.italic,
                stretch_pct: style.font_stretch_pct,
                bold: style.bold,
            locale: style.locale,
            font_weight: style.font_weight,
        };

        if let Some(metrics) = self.font_metrics.borrow().get(&key) {
            return *metrics;
        }

        let computed = (|| -> Result<FontMetricsPx, String> {
            let format_ptr = self.text_format_ptr(style)?;
            let sample = "Hg";
            let sample_w: Vec<u16> = sample.encode_utf16().collect();
            let len: u32 = sample_w
                .len()
                .try_into()
                .map_err(|_| "Text is too large".to_owned())?;
            let layout = dwrite::create_text_layout(
                &self.dwrite_factory,
                sample_w.as_ptr(),
                len,
                format_ptr,
                MAX_TEXT_LAYOUT_EXTENT_PX,
                MAX_TEXT_LAYOUT_EXTENT_PX,
            )
            .map_err(|err| err.message())?;

            let lines = dwrite::text_layout_get_line_metrics(&layout).map_err(|err| err.message())?;
            let Some(line0) = lines.first() else {
                return Ok(FontMetricsPx {
                    ascent_px: style.font_size_px.max(1),
                    descent_px: 0,
                });
            };
            if !line0.height.is_finite() || !line0.baseline.is_finite() {
                return Ok(FontMetricsPx {
                    ascent_px: style.font_size_px.max(1),
                    descent_px: 0,
                });
            }

            let ascent = line0.baseline.round() as i32;
            let descent = (line0.height - line0.baseline).round() as i32;
            Ok(FontMetricsPx {
                ascent_px: ascent.max(1),
                descent_px: descent.max(0),
            })
        })()
        .unwrap_or(FontMetricsPx {
            ascent_px: style.font_size_px.max(1),
            descent_px: 0,
        });

        self.font_metrics.borrow_mut().insert(key, computed);
        computed
    }

    fn text_width_px(&self, text: &str, style: TextStyle) -> Result<i32, String> {
        // Measurement cache: DirectWrite layout creation per run dominates
        // animated pages' per-frame relayouts. Key includes letter spacing
        // (it shifts every glyph). The cap bounds memory on pages with
        // dynamic text (counters, timers).
        let key = (
            FontKey {
                family: style.font_family,
                size_px: style.font_size_px,
                italic: style.italic,
                stretch_pct: style.font_stretch_pct,
                bold: style.bold,
                locale: style.locale,
                font_weight: style.font_weight,
            },
            style.letter_spacing_px,
            text.to_owned(),
        );
        if let Some(width) = self.text_width_cache.borrow().get(&key) {
            return Ok(*width);
        }
        let width = self.measure_text_width_uncached(text, style)?;
        {
            let mut cache = self.text_width_cache.borrow_mut();
            if cache.len() >= 8192 {
                cache.clear();
            }
            cache.insert(key, width);
        }
        Ok(width)
    }
}

impl WinPainter {
    fn measure_text_width_uncached(&self, text: &str, style: TextStyle) -> Result<i32, String> {
        if style.letter_spacing_px == 0 {
            return self.text_width_no_spacing(text, style);
        }

        // CSS adds the letter-spacing after EVERY character, the last one
        // included; the measurement must agree with the paint pass.
        let mut total_width: i64 = 0;
        for ch in text.chars() {
            let mut buf = [0u8; 4];
            let ch = ch.encode_utf8(&mut buf);
            total_width += i64::from(self.text_width_no_spacing(ch, style)?);
            total_width += i64::from(style.letter_spacing_px);
        }

        Ok(total_width.clamp(0, i64::from(i32::MAX)) as i32)
    }
}

impl Painter for WinPainter {
    fn clear(&mut self) -> Result<(), String> {
        self.begin_draw_if_needed();
        d2d::ctx_clear(
            &self.d2d_ctx,
            &d2d::D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        );
        Ok(())
    }

    fn fill_radial_gradient_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
        gradient: &crate::render::DrawRadialGradientRect,
    ) -> Result<(), String> {
        // The rasterised image only depends on the gradient's own inputs, which
        // are static for a scrim like shoot's vignette: cache by the gradient's
        // Debug rendering (complete; a page has a handful of distinct entries).
        let key = format!("{gradient:?}");
        let cached = {
            let cache = self.radial_gradient_cache.borrow();
            cache
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, image)| image.clone())
        };
        let image = match cached {
            Some(image) => image,
            None => {
                let Some(image) = crate::render::rasterize_radial_gradient(gradient) else {
                    let flat = gradient.stops.first().map(|s| s.1).unwrap_or_default();
                    if radius_px > 0 {
                        return self.fill_rounded_rect(x_px, y_px, width_px, height_px, radius_px, flat);
                    }
                    return self.fill_rect(x_px, y_px, width_px, height_px, flat);
                };
                let image = std::sync::Arc::new(image);
                let mut cache = self.radial_gradient_cache.borrow_mut();
                if cache.len() >= 16 {
                    cache.clear(); // page navigation swaps the gradient set
                }
                cache.push((key, image.clone()));
                image
            }
        };
        self.draw_image(x_px, y_px, width_px, height_px, &image, 255)
    }

    fn draw_backdrop_blur(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
    ) -> Result<(), String> {
        let x0 = x_px.max(0);
        let y0 = y_px.max(0);
        let x1 = x_px.saturating_add(width_px).min(self.width_px);
        let y1 = y_px.saturating_add(height_px).min(self.height_px);
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        let r = (radius_px.max(1)).min(48) as usize;
        let rw = (x1 - x0) as usize;
        let rh = (y1 - y0) as usize;
        // A FRESH REGION-SIZED CPU-read bitmap: mapping a bitmap that shares
        // the context with pending draws can fail, so the copy lands in a new
        // resource — and only the panel region is copied, not the full target
        // (three HUD panels would otherwise copy 9 MB per frame).
        let readback = d2d::ctx_create_bitmap(
            &self.d2d_ctx,
            d2d::D2D1_SIZE_U {
                width: rw as u32,
                height: rh as u32,
            },
            None,
            d2d::D2D1_BITMAP_OPTIONS_CPU_READ | d2d::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        )
        .map_err(|err| err.message())?;
        d2d::bitmap_copy_from_bitmap_region(
            &readback,
            &self.d2d_target,
            x0 as u32,
            y0 as u32,
            rw as u32,
            rh as u32,
        )
        .map_err(|err| err.message())?;
        let mapped = d2d::bitmap_map(&readback, d2d::D2D1_MAP_OPTIONS_READ)
            .map_err(|err| err.message())?;
        let mut region = Vec::with_capacity(rw * rh * 4);
        for row in 0..rh {
            let src = unsafe {
                std::slice::from_raw_parts(
                    mapped.bits.add(row * mapped.pitch as usize),
                    rw * 4,
                )
            };
            region.extend_from_slice(src);
        }
        d2d::bitmap_unmap(&readback).map_err(|err| err.message())?;
        // Separable box blur (two passes) on the premultiplied BGRA region.
        let mut tmp = region.clone();
        for cy in 0..rh {
            for cx in 0..rw {
                let (mut b, mut g, mut rr, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for dx in -(r as isize)..=(r as isize) {
                    let sx = cx as isize + dx;
                    if sx < 0 || sx >= rw as isize {
                        continue;
                    }
                    let off = (cy * rw + sx as usize) * 4;
                    b += region[off] as u32;
                    g += region[off + 1] as u32;
                    rr += region[off + 2] as u32;
                    a += region[off + 3] as u32;
                    n += 1;
                }
                let off = (cy * rw + cx) * 4;
                tmp[off] = (b / n) as u8;
                tmp[off + 1] = (g / n) as u8;
                tmp[off + 2] = (rr / n) as u8;
                tmp[off + 3] = (a / n) as u8;
            }
        }
        for cy in 0..rh {
            for cx in 0..rw {
                let (mut b, mut g, mut rr, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for dy in -(r as isize)..=(r as isize) {
                    let sy = cy as isize + dy;
                    if sy < 0 || sy >= rh as isize {
                        continue;
                    }
                    let off = (sy as usize * rw + cx) * 4;
                    b += tmp[off] as u32;
                    g += tmp[off + 1] as u32;
                    rr += tmp[off + 2] as u32;
                    a += tmp[off + 3] as u32;
                    n += 1;
                }
                let off = (cy * rw + cx) * 4;
                region[off] = (b / n) as u8;
                region[off + 1] = (g / n) as u8;
                region[off + 2] = (rr / n) as u8;
                region[off + 3] = (a / n) as u8;
            }
        }
        let img = Argb32Image::new(rw as u32, rh as u32, region)?;
        self.draw_image(x0, y0, rw as i32, rh as i32, &img, 255)
    }

    fn push_transform(&mut self, matrix: &[f32; 6]) -> Result<(), String> {
        self.begin_draw_if_needed();
        // Compose: new = current x local (apply the local matrix first).
        let (a, b, c, d, e, f) =
            (matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]);
        let cur = &self.transform_current;
        let composed = d2d::D2D1_MATRIX_3X2_F {
            m11: cur.m11 * a + cur.m21 * b,
            m12: cur.m12 * a + cur.m22 * b,
            m21: cur.m11 * c + cur.m21 * d,
            m22: cur.m12 * c + cur.m22 * d,
            dx: cur.m11 * e + cur.m21 * f + cur.dx,
            dy: cur.m12 * e + cur.m22 * f + cur.dy,
        };
        self.transform_stack.push(self.transform_current);
        self.transform_current = composed;
        d2d::ctx_set_transform(&self.d2d_ctx, &self.transform_current);
        Ok(())
    }

    fn pop_transform(&mut self) -> Result<(), String> {
        let Some(prev) = self.transform_stack.pop() else {
            return Err("transform stack underflow".to_owned());
        };
        self.begin_draw_if_needed();
        self.transform_current = prev;
        d2d::ctx_set_transform(&self.d2d_ctx, &self.transform_current);
        Ok(())
    }

    fn push_opacity(&mut self, opacity: u8) -> Result<(), String> {
        if opacity >= 255 {
            return Ok(());
        }
        self.begin_draw_if_needed();

        let layer = d2d::ctx_create_layer(&self.d2d_ctx).map_err(|err| err.message())?;
        let params = d2d::D2D1_LAYER_PARAMETERS1 {
            content_bounds: d2d::D2D1_RECT_F {
                left: 0.0,
                top: 0.0,
                right: self.width_px.max(0) as f32,
                bottom: self.height_px.max(0) as f32,
            },
            geometric_mask: std::ptr::null_mut(),
            mask_antialias_mode: d2d::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            mask_transform: d2d::D2D1_IDENTITY_MATRIX,
            opacity: (opacity as f32) / 255.0,
            opacity_brush: std::ptr::null_mut(),
            layer_options1: d2d::D2D1_LAYER_OPTIONS1_NONE,
        };

        d2d::ctx_push_layer(&self.d2d_ctx, &params, &layer);
        self.opacity_layers.push(layer);
        // Same ClearType-in-layer failure as clip layers: grayscale.
        if self.in_draw {
            d2d::ctx_set_text_antialias_mode(
                &self.d2d_ctx,
                d2d::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
            );
        }
        Ok(())
    }

    fn pop_opacity(&mut self, opacity: u8) -> Result<(), String> {
        if opacity >= 255 {
            return Ok(());
        }
        if self.opacity_layers.is_empty() {
            return Err("opacity stack underflow".to_owned());
        }

        self.begin_draw_if_needed();
        d2d::ctx_pop_layer(&self.d2d_ctx);
        let _ = self.opacity_layers.pop();
        if self.clip_layers.is_empty() && self.opacity_layers.is_empty() {
            d2d::ctx_set_text_antialias_mode(
                &self.d2d_ctx,
                d2d::D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
            );
        }
        Ok(())
    }

    fn push_clip_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
    ) -> Result<(), String> {
        if std::env::var_os("OAB_CLIP_DIAG").is_some() {
            eprintln!("[pcr] push clip {}x{} @ {},{}", width_px, height_px, x_px, y_px);
        }
        self.begin_draw_if_needed();
        let layer = d2d::ctx_create_layer(&self.d2d_ctx).map_err(|err| err.message())?;
        let params = d2d::D2D1_LAYER_PARAMETERS1 {
            content_bounds: d2d::D2D1_RECT_F {
                left: x_px as f32,
                top: y_px as f32,
                right: x_px.saturating_add(width_px) as f32,
                bottom: y_px.saturating_add(height_px) as f32,
            },
            geometric_mask: std::ptr::null_mut(),
            mask_antialias_mode: d2d::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            mask_transform: d2d::D2D1_IDENTITY_MATRIX,
            // D2D optimizes a full-opacity mask-less layer away (the bounds
            // then never clip); 0.999 forces the layer to materialize while
            // staying visually identical (a 0.1% blend shift).
            opacity: 0.999,
            opacity_brush: std::ptr::null_mut(),
            layer_options1: d2d::D2D1_LAYER_OPTIONS1_NONE,
        };
        d2d::ctx_push_layer(&self.d2d_ctx, &params, &layer);
        self.clip_layers.push(layer);
        // A layer just became active: ClearType text inside it would
        // vanish, so switch the in-flight batch to grayscale.
        if self.in_draw {
            d2d::ctx_set_text_antialias_mode(
                &self.d2d_ctx,
                d2d::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
            );
        }
        Ok(())
    }

    fn pop_clip(&mut self) -> Result<(), String> {
        if self.clip_layers.is_empty() {
            return Err("clip stack underflow".to_owned());
        }
        self.begin_draw_if_needed();
        d2d::ctx_pop_layer(&self.d2d_ctx);
        let _ = self.clip_layers.pop();
        if self.clip_layers.is_empty() && self.opacity_layers.is_empty() {
            d2d::ctx_set_text_antialias_mode(
                &self.d2d_ctx,
                d2d::D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
            );
        }
        Ok(())
    }

    fn fill_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        color: Color,
    ) -> Result<(), String> {
        if width_px <= 0 || height_px <= 0 || color.a == 0 {
            return Ok(());
        }

        self.begin_draw_if_needed();
        let rect = d2d::D2D1_RECT_F {
            left: x_px as f32,
            top: y_px as f32,
            right: x_px.saturating_add(width_px) as f32,
            bottom: y_px.saturating_add(height_px) as f32,
        };
        let brush = self.brush_for(color)?;
        d2d::ctx_fill_rectangle(&self.d2d_ctx, &rect, brush);
        Ok(())
    }

    fn fill_rounded_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
        color: Color,
    ) -> Result<(), String> {
        if width_px <= 0 || height_px <= 0 || color.a == 0 {
            return Ok(());
        }

        self.begin_draw_if_needed();
        let radius = radius_px.max(0) as f32;
        let rect = d2d::D2D1_ROUNDED_RECT {
            rect: d2d::D2D1_RECT_F {
                left: x_px as f32,
                top: y_px as f32,
                right: x_px.saturating_add(width_px) as f32,
                bottom: y_px.saturating_add(height_px) as f32,
            },
            radius_x: radius,
            radius_y: radius,
        };
        let brush = self.brush_for(color)?;
        d2d::ctx_fill_rounded_rectangle(&self.d2d_ctx, &rect, brush);
        Ok(())
    }

    fn stroke_rounded_rect(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        radius_px: i32,
        border_width_px: i32,
        color: Color,
    ) -> Result<(), String> {
        if width_px <= 0 || height_px <= 0 || color.a == 0 {
            return Ok(());
        }
        if border_width_px <= 0 {
            return Ok(());
        }

        self.begin_draw_if_needed();
        let radius = radius_px.max(0) as f32;
        // css-backgrounds-3: the border paints INSIDE the border box — the
        // geometry stroke is centered on its path, so the path is inset by
        // half the border width (a centered stroke on the border box edge
        // would bleed border_width/2 outside the box).
        let half = border_width_px.max(0) as f32 / 2.0;
        let rect = d2d::D2D1_ROUNDED_RECT {
            rect: d2d::D2D1_RECT_F {
                left: x_px as f32 + half,
                top: y_px as f32 + half,
                right: x_px.saturating_add(width_px) as f32 - half,
                bottom: y_px.saturating_add(height_px) as f32 - half,
            },
            radius_x: (radius - half).max(0.0),
            radius_y: (radius - half).max(0.0),
        };
        let brush = self.brush_for(color)?;
        d2d::ctx_draw_rounded_rectangle(&self.d2d_ctx, &rect, brush, border_width_px as f32);
        Ok(())
    }

    fn draw_text(&mut self, x_px: i32, y_px: i32, text: &str, style: TextStyle) -> Result<(), String> {
        if text.is_empty() || style.color.a == 0 {
            return Ok(());
        }

        if style.letter_spacing_px == 0 {
            self.draw_text_run(x_px, y_px, text, style)?;
        } else {
            let mut cursor_x = x_px;
            for ch in text.chars() {
                let mut buf = [0u8; 4];
                let ch = ch.encode_utf8(&mut buf);
                if std::env::var("OAB_TRACE").is_ok() {
                    let advance = self.text_width_no_spacing(ch, style).unwrap_or(-1);
                    std::eprintln!(
                        "[draw-char] {:?} @{} advance={} size={}",
                        ch, cursor_x, advance, style.font_size_px
                    );
                }
                self.draw_text_run(cursor_x, y_px, ch, style)?;
                // CSS adds the letter-spacing AFTER every character, the
                // last one included: the run's width therefore ends one
                // spacing past the final glyph.
                cursor_x = cursor_x
                    .saturating_add(self.text_width_no_spacing(ch, style)?)
                    .saturating_add(style.letter_spacing_px);
            }
        }



                Ok(())
    }

    fn draw_image(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        image: &Argb32Image,
        opacity: u8,
    ) -> Result<(), String> {
        if width_px <= 0 || height_px <= 0 || opacity == 0 {
            return Ok(());
        }
        if image.width == 0 || image.height == 0 {
            return Ok(());
        }

        let stride: u32 = image
            .row_stride_bytes()
            .try_into()
            .map_err(|_| "Image row stride out of range".to_owned())?;
        let bitmap = d2d::ctx_create_bitmap(
            &self.d2d_ctx,
            d2d::D2D1_SIZE_U {
                width: image.width,
                height: image.height,
            },
            Some((image.data.as_ptr(), stride)),
            0,
        )
        .map_err(|err| err.message())?;

        self.begin_draw_if_needed();
        let rect = d2d::D2D1_RECT_F {
            left: x_px as f32,
            top: y_px as f32,
            right: x_px.saturating_add(width_px) as f32,
            bottom: y_px.saturating_add(height_px) as f32,
        };
        // css-backgrounds-3: tiles at 1:1 scale must not blend with
        // their neighbours - LINEAR interpolation at tile edges mixes
        // the border pixels (the ACID2 eyes checkerboard turned orange).
        // css-backgrounds-3: never BLEND when the device-space draw is
        // an upscale of the bitmap (the render target maps CSS px to
        // device px at the DPI scale, so a "1:1" CSS draw is a 1.25x
        // upscale that turned the ACID2 eyes checkerboard orange).
        // NEAREST for any upscale or exact-size draw; LINEAR only for
        // downscale.
        let interp = if width_px >= image.width as i32 && height_px >= image.height as i32 {
            0u32 // D2D1_BITMAP_INTERPOLATION_MODE_NEAREST
        } else {
            1u32 // D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
        };
        d2d::ctx_draw_bitmap(&self.d2d_ctx, &bitmap, &rect, (opacity as f32) / 255.0, interp);
        Ok(())
    }

    fn draw_svg(
        &mut self,
        x_px: i32,
        y_px: i32,
        width_px: i32,
        height_px: i32,
        svg_xml: &str,
        opacity: u8,
    ) -> Result<(), String> {
        if width_px <= 0 || height_px <= 0 || opacity == 0 {
            return Ok(());
        }

        let svg_xml = svg_xml.trim();
        if svg_xml.is_empty() {
            return Ok(());
        }

        self.begin_draw_if_needed();

        let svg_xml = svg::ensure_xlink_namespace(svg_xml);
        let trace_svg = std::env::var("OAB_TRACE").is_ok();
        let svg_t0 = std::time::Instant::now();
        let stream = stream::create_istream_from_bytes(svg_xml.as_ref().as_bytes())
            .map_err(|err| err.message())?;

        let doc = match d2d::ctx_create_svg_document(
            &self.d2d_ctx,
            stream.as_ptr().cast::<c_void>(),
            d2d::D2D1_SIZE_F {
                width: width_px as f32,
                height: height_px as f32,
            },
        ) {
            Ok(doc) => doc,
            Err(err) => {
                debug::log(
                    debug::Target::Render,
                    debug::Level::Warn,
                    format_args!(
                        "SVG render failed: {}",
                        debug::shorten(&err.message(), 120)
                    ),
                );
                return Ok(());
            }
        };
        let svg_parse_ms = svg_t0.elapsed().as_millis();

        let needs_local_opacity = opacity < 255;
        if needs_local_opacity {
            self.push_opacity(opacity)?;
        }

        // The SVG document's viewport sits at (x, y) in the CURRENT
        // coordinate space: the translation must compose with the active
        // transform (a parent's animated bob/scale). Replacing it froze
        // every transformed subtree's SVG content in place, and resetting
        // to identity afterwards dropped the transform for the commands
        // that follow in the same context.
        let cur = self.transform_current;
        let translate = d2d::D2D1_MATRIX_3X2_F {
            m11: cur.m11,
            m12: cur.m12,
            m21: cur.m21,
            m22: cur.m22,
            dx: cur.m11 * (x_px as f32) + cur.m21 * (y_px as f32) + cur.dx,
            dy: cur.m12 * (x_px as f32) + cur.m22 * (y_px as f32) + cur.dy,
        };
        d2d::ctx_set_transform(&self.d2d_ctx, &translate);
        let svg_d0 = std::time::Instant::now();
        d2d::ctx_draw_svg_document(&self.d2d_ctx, &doc);
        let svg_draw_ms = svg_d0.elapsed().as_millis();
        d2d::ctx_set_transform(&self.d2d_ctx, &self.transform_current);
        if trace_svg {
            std::eprintln!(
                "[svg-cost] parse={}ms draw={}ms len={}",
                svg_parse_ms,
                svg_draw_ms,
                svg_xml.len()
            );
        }

        if needs_local_opacity {
            self.pop_opacity(opacity)?;
        }

        Ok(())
    }

    fn flush(&mut self) -> Result<(), String> {
        if self.in_draw {
            d2d::ctx_end_draw(&self.d2d_ctx).map_err(|err| err.message())?;
            self.in_draw = false;
        }

        if !self.opacity_layers.is_empty() {
            debug::log(
                debug::Target::Render,
                debug::Level::Warn,
                format_args!(
                    "Windows painter: opacity stack was not empty after flush (depth={})",
                    self.opacity_layers.len()
                ),
            );
            while self.opacity_layers.pop().is_some() {
                d2d::ctx_pop_layer(&self.d2d_ctx);
            }
        }
        while self.clip_layers.pop().is_some() {
            d2d::ctx_pop_layer(&self.d2d_ctx);
        }

        let row_bytes = (self.width_px as usize)
            .checked_mul(4)
            .ok_or_else(|| "Back buffer row size overflow".to_owned())?;
        let height_usize: usize = self
            .height_px
            .try_into()
            .map_err(|_| "Back buffer height out of range".to_owned())?;
        let expected_len = row_bytes
            .checked_mul(height_usize)
            .ok_or_else(|| "Back buffer size overflow".to_owned())?;
        if self.bgra.len() != expected_len {
            self.bgra.resize(expected_len, 0);
        }

        // Live window (async present): queue this frame's copy and return.
        // The map + blit of the PREVIOUS frame's copy happen in
        // `present_pending`, which the caller runs before the next paint — by
        // then the GPU has had a whole frame to drain, so the Map never
        // stalls. Screenshot capture and headless runs need the CURRENT
        // frame and keep the synchronous copy → map order below.
        if self.async_present() {
            d2d::bitmap_copy_from_bitmap(&self.d2d_readback, &self.d2d_target)
                .map_err(|err| err.message())?;
            return Ok(());
        }

        // Present-cost measurement gate (OAB_SKIP_PRESENT): raster only —
        // skip the GPU→CPU copy, the Map and the GDI blit to attribute the
        // paint time between rasterisation and the present path.
        if std::env::var_os("OAB_SKIP_PRESENT").is_some() && self.hwnd.is_some() {
            return Ok(());
        }

        d2d::bitmap_copy_from_bitmap(&self.d2d_readback, &self.d2d_target).map_err(|err| err.message())?;
        let mapped = d2d::bitmap_map(&self.d2d_readback, d2d::D2D1_MAP_OPTIONS_READ).map_err(|err| err.message())?;
        if mapped.bits.is_null() {
            let _ = d2d::bitmap_unmap(&self.d2d_readback);
            return Err("ID2D1Bitmap1::Map returned null bits".to_owned());
        }

        // Present straight from the mapped bits when the rows are contiguous;
        // the extra full-frame memcpy only runs when CPU pixels are needed
        // (screenshot capture) or the pitch forces row-by-row assembly.
        let contiguous = mapped.pitch as usize == row_bytes;
        let want_cpu_copy = self.cpu_copy_enabled || self.hwnd.is_none() || !contiguous;
        if want_cpu_copy {
            self.fill_bgra_from_map(&mapped);
        }

        if let Some(hwnd) = self.hwnd {
            if contiguous && !want_cpu_copy {
                let src = unsafe {
                    std::slice::from_raw_parts(mapped.bits.cast::<u8>(), expected_len)
                };
                gdi::blit_bgra(hwnd, self.width_px, self.height_px, src)?;
            } else {
                gdi::blit_bgra(hwnd, self.width_px, self.height_px, &self.bgra)?;
            }
        }

        d2d::bitmap_unmap(&self.d2d_readback).map_err(|err| err.message())?;

        Ok(())
    }
}

fn validate_viewport(viewport: Viewport) -> Result<(i32, i32), String> {
    let width_px = viewport.width_px;
    let height_px = viewport.height_px;
    if width_px <= 0 || height_px <= 0 {
        return Err(format!("Invalid viewport size: {width_px}x{height_px}"));
    }
    Ok((width_px, height_px))
}

fn create_back_buffers(
    ctx: &ComPtr<d2d::ID2D1DeviceContext5>,
    width_px: i32,
    height_px: i32,
) -> Result<(ComPtr<d2d::ID2D1Bitmap1>, ComPtr<d2d::ID2D1Bitmap1>, Vec<u8>), String> {
    let width: u32 = width_px
        .try_into()
        .map_err(|_| "Viewport width out of range".to_owned())?;
    let height: u32 = height_px
        .try_into()
        .map_err(|_| "Viewport height out of range".to_owned())?;
    let size = d2d::D2D1_SIZE_U { width, height };

    let target = d2d::ctx_create_bitmap(ctx, size, None, d2d::D2D1_BITMAP_OPTIONS_TARGET).map_err(|err| err.message())?;
    let (readback, bgra) = create_readback_buffer(ctx, width_px, height_px)?;

    Ok((target, readback, bgra))
}

/// CPU-read mirror used by the screenshot capture path (`capture_back_buffer_rgb`).
fn create_readback_buffer(    ctx: &ComPtr<d2d::ID2D1DeviceContext5>,
    width_px: i32,
    height_px: i32,
) -> Result<(ComPtr<d2d::ID2D1Bitmap1>, Vec<u8>), String> {
    let width: u32 = width_px
        .try_into()
        .map_err(|_| "Viewport width out of range".to_owned())?;
    let height: u32 = height_px
        .try_into()
        .map_err(|_| "Viewport height out of range".to_owned())?;
    let readback = d2d::ctx_create_bitmap(
        ctx,
        d2d::D2D1_SIZE_U { width, height },
        None,
        d2d::D2D1_BITMAP_OPTIONS_CPU_READ | d2d::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    )
    .map_err(|err| err.message())?;

    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "Back buffer size overflow".to_owned())?;
    Ok((readback, vec![0u8; len]))
}

fn to_d2d_color(color: Color) -> d2d::D2D1_COLOR_F {
    d2d::D2D1_COLOR_F {
        r: (color.r as f32) / 255.0,
        g: (color.g as f32) / 255.0,
        b: (color.b as f32) / 255.0,
        a: (color.a as f32) / 255.0,
    }
}
