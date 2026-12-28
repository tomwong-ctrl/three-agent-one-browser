//! Rasterizes an SVG document into an `Argb32Image` (premultiplied BGRA, the
//! same layout the WIC decoders produce) with Direct2D's SVG support, so
//! `<img src="*.svg">` can go through the normal image pipeline instead of
//! failing with `unsupported_image`.

use super::d2d;
use super::d3d11;
use super::svg;
use crate::image::Argb32Image;
use crate::win::stream;
use core::ffi::c_void;

/// The intrinsic size an `<img>` gets for this SVG: the svg element's own
/// width/height attributes (px), else the viewBox size, else the CSS default
/// replaced-element size of 300x150.
fn svg_intrinsic_size(xml: &str) -> (u32, u32) {
    let lowercase = xml.to_ascii_lowercase();
    // Only the ROOT <svg …> tag counts: an inner element's width="10" must
    // not shrink the whole raster (the pelican demo has rect width="10").
    let root_end = lowercase.find('>').unwrap_or(lowercase.len());
    let root = &lowercase[..root_end];
    let root_orig = &xml[..root_end.min(xml.len())];
    let attr = |name: &str| -> Option<f32> {
        let key = format!("{name}=\"");
        let start = root.find(&key)? + key.len();
        let rest = &root_orig[start..];
        let end = rest.find('"')?;
        let raw = rest[..end].trim().trim_end_matches("px").trim();
        raw.parse::<f32>().ok().filter(|v| *v > 0.0 && v.is_finite())
    };
    if let (Some(w), Some(h)) = (attr("width"), attr("height")) {
        return (w.round().max(1.0) as u32, h.round().max(1.0) as u32);
    }
    if let Some(vb) = root.find("viewbox=\"") {
        let rest = &root_orig[vb + "viewbox=\"".len()..];
        if let Some(end) = rest.find('"') {
            let nums: Vec<f32> = rest[..end]
                .split([',', ' ', '\t'])
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse::<f32>().ok())
                .collect();
            if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
                return (nums[2].round().max(1.0) as u32, nums[3].round().max(1.0) as u32);
            }
        }
    }
    (300, 150)
}

pub(crate) fn decode_svg_argb32(data: &[u8]) -> Result<Argb32Image, String> {
    let xml = std::str::from_utf8(data).map_err(|_| "SVG is not valid UTF-8".to_owned())?;
    let xml = xml.trim();
    if xml.is_empty() {
        return Err("SVG document is empty".to_owned());
    }
    let (width, height) = svg_intrinsic_size(xml);
    if width == 0 || height == 0 {
        return Err("SVG has an invalid intrinsic size".to_owned());
    }

    // COM must be initialized on this thread before the IStream is created.
    crate::win::com::ensure_initialized().map_err(|err| err)?;

    let d3d = d3d11::create_d3d_devices()?;
    let d2d_factory = d2d::create_factory1()?;
    let d2d_device = d2d::factory_create_device(
        &d2d_factory,
        d3d.dxgi_device.as_ptr().cast::<c_void>(),
    )
    .map_err(|err| err.message())?;
    let d2d_ctx = d2d::device_create_device_context(&d2d_device).map_err(|err| err.message())?;
    d2d::ctx_set_unit_mode(&d2d_ctx, d2d::D2D1_UNIT_MODE_PIXELS);
    d2d::ctx_set_transform(&d2d_ctx, &d2d::D2D1_IDENTITY_MATRIX);

    let size = d2d::D2D1_SIZE_U { width, height };
    let target = d2d::ctx_create_bitmap(
        &d2d_ctx,
        size,
        None,
        d2d::D2D1_BITMAP_OPTIONS_TARGET,
    )
    .map_err(|err| err.message())?;
    let readback = d2d::ctx_create_bitmap(
        &d2d_ctx,
        size,
        None,
        d2d::D2D1_BITMAP_OPTIONS_CPU_READ | d2d::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    )
    .map_err(|err| err.message())?;
    d2d::ctx_set_target(&d2d_ctx, &target);

    let xml = svg::ensure_xlink_namespace(xml);
    let stream = stream::create_istream_from_bytes(xml.as_ref().as_bytes())
        .map_err(|err| err.message())?;
    let doc = d2d::ctx_create_svg_document(
        &d2d_ctx,
        stream.as_ptr().cast::<c_void>(),
        d2d::D2D1_SIZE_F {
            width: width as f32,
            height: height as f32,
        },
    )
    .map_err(|err| err.message())?;

    d2d::ctx_begin_draw(&d2d_ctx);
    // Transparent so the <img> composites over the page like any other image.
    d2d::ctx_clear(
        &d2d_ctx,
        &d2d::D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        },
    );
    d2d::ctx_draw_svg_document(&d2d_ctx, &doc);
    d2d::ctx_end_draw(&d2d_ctx).map_err(|err| err.message())?;

    d2d::bitmap_copy_from_bitmap(&readback, &target).map_err(|err| err.message())?;
    let mapped = d2d::bitmap_map(&readback, d2d::D2D1_MAP_OPTIONS_READ)
        .map_err(|err| err.message())?;
    let mut out = vec![0u8; width as usize * height as usize * 4];
    for row in 0..height as usize {
        let src = unsafe {
            mapped
                .bits
                .add(row * mapped.pitch as usize)
        };
        let dst = &mut out[row * width as usize * 4..(row + 1) * width as usize * 4];
        dst.copy_from_slice(unsafe { std::slice::from_raw_parts(src, width as usize * 4) });
    }
    d2d::bitmap_unmap(&readback).map_err(|err| err.message())?;

    Argb32Image::new(width, height, out)
}

#[cfg(test)]
mod svg_raster_tests {
    use super::*;

    #[test]
    fn rasterizes_red_circle() {
        let img = decode_svg_argb32(
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\"><circle cx=\"50\" cy=\"50\" r=\"40\" fill=\"#ff0000\"/></svg>",
        )
        .expect("mini svg rasterizes");
        // Centre: premultiplied BGRA red = [0, 0, 255, 255].
        let cx = (img.width / 2) as usize;
        let cy = (img.height / 2) as usize;
        let px = &img.data[(cy * img.width as usize + cx) * 4..][..4];
        assert!(
            px[2] > 200 && px[0] < 60 && px[3] == 255,
            "centre should be opaque red, got {:?}",
            px
        );
        // Corner: transparent.
        let corner = &img.data[0..4];
        assert!(corner[3] == 0, "corner should be transparent, got {:?}", corner);
    }

    #[test]
    fn rasterizes_pelican_svg() {
        // The pelican demo's shape mix: a cream body, a red bike frame and a
        // dark outline, over a viewBox-only root (no width/height attrs).
        let svg = concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 520 360\">",
            "<rect width=\"10\" height=\"8\" fill=\"#888888\"/>", // inner size trap
            "<circle cx=\"300\" cy=\"140\" r=\"70\" fill=\"#f7f4ee\" stroke=\"#5b5b5b\" stroke-width=\"4\"/>",
            "<rect x=\"120\" y=\"260\" width=\"240\" height=\"14\" fill=\"#e74c3c\"/>",
            "</svg>"
        );
        let data = svg.as_bytes();
        let img = decode_svg_argb32(data).expect("pelican svg rasterizes");
        // Count non-transparent pixels: a fully black raster means the D2D SVG
        // pipeline failed (e.g. unsupported content painting opaque black).
        let mut opaque = 0usize;
        let mut black_opaque = 0usize;
        for px in img.data.chunks(4) {
            if px[3] > 128 {
                opaque += 1;
                if px[0] < 16 && px[1] < 16 && px[2] < 16 {
                    black_opaque += 1;
                }
            }
        }
        let total = (img.width * img.height) as usize;
        // Colour census: the pelican body (#f7f4ee), the bike (#e74c3c) and
        // black outlines should all be present; a fully-black raster means
        // the D2D SVG pipeline failed.
        let mut cream = 0usize;
        let mut red = 0usize;
        for px in img.data.chunks(4) {
            if px[3] < 128 {
                continue;
            }
            if px[0] > 200 && px[1] > 195 && px[2] > 185 {
                cream += 1;
            }
            // BGRA: the red #e74c3c has R=231 (px[2]), G=76 (px[1]), B=60 (px[0]).
            if px[2] > 130 && px[1] < 110 && px[0] < 130 {
                red += 1;
            }
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("D:/browser/temp/svgcensus.txt")
        {
            use std::io::Write;
            let _ = writeln!(
                f,
                "pelican {}x{}: opaque={} black={} cream={} red={}",
                img.width, img.height, opaque, black_opaque, cream, red
            );
        }
        assert!(opaque > total / 100, "svg has visible content");
        assert!(cream > 50, "pelican body colour present (cream={})", cream);
        assert!(red > 10, "bike colour present (red={})", red);
    }
}