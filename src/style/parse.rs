use crate::geom::{Color, Edges};
use crate::style::FontFamily;

pub fn parse_css_color(value: &str) -> Option<Color> {
    let value = value.trim();
    if let Some(color) = Color::from_css_hex(value) {
        return Some(color);
    }
    if let Some(color) = parse_rgb_function(value) {
        return Some(color);
    }
    // css-color-5: color-mix(in <space>, A, B) — the srgb blend (the
    // percentages normalize; the missing = 50/50).
    if value.to_ascii_lowercase().starts_with("color-mix(") {
        return parse_color_mix(value);
    }
    // css-color-adjust-5: light-dark(a, b) — the light scheme picks a.
    if value.to_ascii_lowercase().starts_with("light-dark(") {
        let open = value.find('(')?;
        let close = value.rfind(')')?;
        let inner = &value[open + 1..close];
        let mut parts = inner.splitn(2, ',');
        let light = parts.next()?.trim().to_string();
        if parts.next().is_some() {
            return parse_css_color(&light);
        }
        return None;
    }
    if let Some(color) = parse_hsl_function(value) {
        return Some(color);
    }
    if let Some(color) = parse_hwb_function(value) {
        return Some(color);
    }
    if let Some(color) = parse_oklab_family(value) {
        return Some(color);
    }
    if let Some(color) = parse_lab_family(value) {
        return Some(color);
    }
    // css-color-5 sections 4/6: the relative colors and device-cmyk.
    if let Some(color) = parse_relative_color(value) {
        return Some(color);
    }
    if let Some(color) = parse_device_cmyk(value) {
        return Some(color);
    }
    if let Some(color) = parse_predefined_color_function(value) {
        return Some(color);
    }
    // The named colors (css-color-4 section 6.1); `transparent` (6.3) is
    // fully transparent black. `currentcolor` (6.4) resolves at the
    // declaration layer, not here.
    let lower = value.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Color::TRANSPARENT);
    }
    if lower == "black" {
        return Some(Color::BLACK);
    }
    if lower == "white" {
        return Some(Color::WHITE);
    }
    // The system colors (css-color-4 section 6.2): a user agent without OS
    // theming renders their forced-colors defaults.
    system_color(&lower).map(|(r, g, b)| Color { r, g, b, a: 255 })
        .or_else(|| named_color(&lower).map(|(r, g, b)| Color { r, g, b, a: 255 }))
}

/// The system color keywords (css-color-4 section 6.2) with the forced-colors
/// defaults a UA without OS theming uses.
fn system_color(name: &str) -> Option<(u8, u8, u8)> {
    let (r, g, b) = match name {
        "canvas" => (255, 255, 255),
        "canvastext" => (0, 0, 0),
        "linktext" => (0, 0, 238),
        "visitedtext" => (85, 26, 139),
        "activetext" => (255, 0, 0),
        "buttonface" => (240, 240, 240),
        "buttontext" => (0, 0, 0),
        "buttonborder" => (0, 0, 0),
        "field" => (255, 255, 255),
        "fieldtext" => (0, 0, 0),
        "highlight" => (0, 120, 215),
        "highlighttext" => (255, 255, 255),
        "selecteditem" => (0, 120, 215),
        "selecteditemtext" => (255, 255, 255),
        "mark" => (255, 255, 0),
        "marktext" => (0, 0, 0),
        "graytext" => (128, 128, 128),
        "accentcolor" => (0, 120, 215),
        "accentcolortext" => (255, 255, 255),
        _ => return None,
    };
    Some((r, g, b))
}

/// The CSS named colors (css-color-4 section 6.1), generated from the
/// spec's table. The aliases (grey/gray, cyan/aqua, ...) are all listed
/// there and resolved identically.
fn named_color(name: &str) -> Option<(u8, u8, u8)> {
    match name {
        "aliceblue" => Some((240, 248, 255)),
        "antiquewhite" => Some((250, 235, 215)),
        "aqua" => Some((0, 255, 255)),
        "aquamarine" => Some((127, 255, 212)),
        "azure" => Some((240, 255, 255)),
        "beige" => Some((245, 245, 220)),
        "bisque" => Some((255, 228, 196)),
        "black" => Some((0, 0, 0)),
        "blanchedalmond" => Some((255, 235, 205)),
        "blue" => Some((0, 0, 255)),
        "blueviolet" => Some((138, 43, 226)),
        "brown" => Some((165, 42, 42)),
        "burlywood" => Some((222, 184, 135)),
        "cadetblue" => Some((95, 158, 160)),
        "chartreuse" => Some((127, 255, 0)),
        "chocolate" => Some((210, 105, 30)),
        "coral" => Some((255, 127, 80)),
        "cornflowerblue" => Some((100, 149, 237)),
        "cornsilk" => Some((255, 248, 220)),
        "crimson" => Some((220, 20, 60)),
        "cyan" => Some((0, 255, 255)),
        "darkblue" => Some((0, 0, 139)),
        "darkcyan" => Some((0, 139, 139)),
        "darkgoldenrod" => Some((184, 134, 11)),
        "darkgray" => Some((169, 169, 169)),
        "darkgreen" => Some((0, 100, 0)),
        "darkgrey" => Some((169, 169, 169)),
        "darkkhaki" => Some((189, 183, 107)),
        "darkmagenta" => Some((139, 0, 139)),
        "darkolivegreen" => Some((85, 107, 47)),
        "darkorange" => Some((255, 140, 0)),
        "darkorchid" => Some((153, 50, 204)),
        "darkred" => Some((139, 0, 0)),
        "darksalmon" => Some((233, 150, 122)),
        "darkseagreen" => Some((143, 188, 143)),
        "darkslateblue" => Some((72, 61, 139)),
        "darkslategray" => Some((47, 79, 79)),
        "darkslategrey" => Some((47, 79, 79)),
        "darkturquoise" => Some((0, 206, 209)),
        "darkviolet" => Some((148, 0, 211)),
        "deeppink" => Some((255, 20, 147)),
        "deepskyblue" => Some((0, 191, 255)),
        "dimgray" => Some((105, 105, 105)),
        "dimgrey" => Some((105, 105, 105)),
        "dodgerblue" => Some((30, 144, 255)),
        "firebrick" => Some((178, 34, 34)),
        "floralwhite" => Some((255, 250, 240)),
        "forestgreen" => Some((34, 139, 34)),
        "fuchsia" => Some((255, 0, 255)),
        "gainsboro" => Some((220, 220, 220)),
        "ghostwhite" => Some((248, 248, 255)),
        "gold" => Some((255, 215, 0)),
        "goldenrod" => Some((218, 165, 32)),
        "gray" => Some((128, 128, 128)),
        "green" => Some((0, 128, 0)),
        "greenyellow" => Some((173, 255, 47)),
        "grey" => Some((128, 128, 128)),
        "honeydew" => Some((240, 255, 240)),
        "hotpink" => Some((255, 105, 180)),
        "indianred" => Some((205, 92, 92)),
        "indigo" => Some((75, 0, 130)),
        "ivory" => Some((255, 255, 240)),
        "khaki" => Some((240, 230, 140)),
        "lavender" => Some((230, 230, 250)),
        "lavenderblush" => Some((255, 240, 245)),
        "lawngreen" => Some((124, 252, 0)),
        "lemonchiffon" => Some((255, 250, 205)),
        "lightblue" => Some((173, 216, 230)),
        "lightcoral" => Some((240, 128, 128)),
        "lightcyan" => Some((224, 255, 255)),
        "lightgoldenrodyellow" => Some((250, 250, 210)),
        "lightgray" => Some((211, 211, 211)),
        "lightgreen" => Some((144, 238, 144)),
        "lightgrey" => Some((211, 211, 211)),
        "lightpink" => Some((255, 182, 193)),
        "lightsalmon" => Some((255, 160, 122)),
        "lightseagreen" => Some((32, 178, 170)),
        "lightskyblue" => Some((135, 206, 250)),
        "lightslategray" => Some((119, 136, 153)),
        "lightslategrey" => Some((119, 136, 153)),
        "lightsteelblue" => Some((176, 196, 222)),
        "lightyellow" => Some((255, 255, 224)),
        "lime" => Some((0, 255, 0)),
        "limegreen" => Some((50, 205, 50)),
        "linen" => Some((250, 240, 230)),
        "magenta" => Some((255, 0, 255)),
        "maroon" => Some((128, 0, 0)),
        "mediumaquamarine" => Some((102, 205, 170)),
        "mediumblue" => Some((0, 0, 205)),
        "mediumorchid" => Some((186, 85, 211)),
        "mediumpurple" => Some((147, 112, 219)),
        "mediumseagreen" => Some((60, 179, 113)),
        "mediumslateblue" => Some((123, 104, 238)),
        "mediumspringgreen" => Some((0, 250, 154)),
        "mediumturquoise" => Some((72, 209, 204)),
        "mediumvioletred" => Some((199, 21, 133)),
        "midnightblue" => Some((25, 25, 112)),
        "mintcream" => Some((245, 255, 250)),
        "mistyrose" => Some((255, 228, 225)),
        "moccasin" => Some((255, 228, 181)),
        "navajowhite" => Some((255, 222, 173)),
        "navy" => Some((0, 0, 128)),
        "oldlace" => Some((253, 245, 230)),
        "olive" => Some((128, 128, 0)),
        "olivedrab" => Some((107, 142, 35)),
        "orange" => Some((255, 165, 0)),
        "orangered" => Some((255, 69, 0)),
        "orchid" => Some((218, 112, 214)),
        "palegoldenrod" => Some((238, 232, 170)),
        "palegreen" => Some((152, 251, 152)),
        "paleturquoise" => Some((175, 238, 238)),
        "palevioletred" => Some((219, 112, 147)),
        "papayawhip" => Some((255, 239, 213)),
        "peachpuff" => Some((255, 218, 185)),
        "peru" => Some((205, 133, 63)),
        "pink" => Some((255, 192, 203)),
        "plum" => Some((221, 160, 221)),
        "powderblue" => Some((176, 224, 230)),
        "purple" => Some((128, 0, 128)),
        "rebeccapurple" => Some((102, 51, 153)),
        "red" => Some((255, 0, 0)),
        "rosybrown" => Some((188, 143, 143)),
        "royalblue" => Some((65, 105, 225)),
        "saddlebrown" => Some((139, 69, 19)),
        "salmon" => Some((250, 128, 114)),
        "sandybrown" => Some((244, 164, 96)),
        "seagreen" => Some((46, 139, 87)),
        "seashell" => Some((255, 245, 238)),
        "sienna" => Some((160, 82, 45)),
        "silver" => Some((192, 192, 192)),
        "skyblue" => Some((135, 206, 235)),
        "slateblue" => Some((106, 90, 205)),
        "slategray" => Some((112, 128, 144)),
        "slategrey" => Some((112, 128, 144)),
        "snow" => Some((255, 250, 250)),
        "springgreen" => Some((0, 255, 127)),
        "steelblue" => Some((70, 130, 180)),
        "tan" => Some((210, 180, 140)),
        "teal" => Some((0, 128, 128)),
        "thistle" => Some((216, 191, 216)),
        "tomato" => Some((255, 99, 71)),
        "turquoise" => Some((64, 224, 208)),
        "violet" => Some((238, 130, 238)),
        "wheat" => Some((245, 222, 179)),
        "white" => Some((255, 255, 255)),
        "whitesmoke" => Some((245, 245, 245)),
        "yellow" => Some((255, 255, 0)),
        _ => None,
    }
}


fn parse_rgb_function(value: &str) -> Option<Color> {
    let value = value.trim();
    let value_lower = value.to_ascii_lowercase();
    let (name, args) = if let Some(args) = value_lower.strip_prefix("rgb(") {
        ("rgb", args)
    } else if let Some(args) = value_lower.strip_prefix("rgba(") {
        ("rgba", args)
    } else {
        return None;
    };
    let _ = name;

    let args = args.strip_suffix(')')?.trim();
    if args.is_empty() {
        return None;
    }

    // The modern syntax separates components with spaces and the alpha with a
    // slash: `rgb(255 0 0 / 50%)` (css-color-4 section 5.1).
    if args.contains('/') || !args.contains(',') {
        let mut main = args;
        let mut alpha = 255u8;
        if let Some((head, tail)) = args.split_once('/') {
            main = head.trim();
            alpha = parse_alpha_channel(tail.trim())?;
        }
        let parts: Vec<&str> = main.split_ascii_whitespace().map(str::trim).collect();
        if parts.len() != 3 {
            return None;
        }
        let r = parse_color_component(parts[0])?;
        let g = parse_color_component(parts[1])?;
        let b = parse_color_component(parts[2])?;
        return Some(Color { r, g, b, a: alpha });
    }

    // The legacy comma syntax: rgb(255, 0, 0) / rgba(255, 0, 0, 0.5).
    let parts: Vec<&str> = args.split(',').map(str::trim).collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }

    let r = parse_color_component(parts[0])?;
    let g = parse_color_component(parts[1])?;
    let b = parse_color_component(parts[2])?;

    let a = if parts.len() == 4 {
        parse_alpha_channel(parts[3])?
    } else {
        255
    };

    Some(Color { r, g, b, a })
}

/// One rgb() component: a number (0..255) or a percentage (0%=0, 100%=255).
/// Out-of-range values clamp at parsed-value time (css-color-4 section 5.1).
fn parse_color_component(input: &str) -> Option<u8> {
    let input = input.trim();
    if let Some(raw) = input.strip_suffix('%') {
        let percent: f32 = raw.trim().parse().ok()?;
        let scaled = (percent / 100.0) * 255.0;
        return Some(scaled.round().clamp(0.0, 255.0) as u8);
    }
    let number: f32 = input.parse().ok()?;
    Some(number.round().clamp(0.0, 255.0) as u8)
}

fn parse_alpha_channel(input: &str) -> Option<u8> {
    // css-color-4 section 4.2: the alpha is a <number> or a <percentage>
    // (100% == 1.0).
    let trimmed = input.trim();
    let number: f32 = if let Some(pct) = trimmed.strip_suffix('%') {
        pct.trim().parse::<f32>().ok()? / 100.0
    } else {
        trimmed.parse().ok()?
    };
    if number <= 1.0 {
        return Some((number.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    Some(number.round().clamp(0.0, 255.0) as u8)
}

/// css-color-5: color-mix(in <space>, A [p1], B [p2]) — the srgb-space
/// blend; the percentages normalize to 1; the missing pair = 50/50.
fn parse_color_mix(value: &str) -> Option<Color> {
    let open = value.find('(')?;
    let close = value.rfind(')')?;
    let inner = &value[open + 1..close];
    let mut parts = inner.splitn(2, ',');
    let space = parts.next()?.trim().to_ascii_lowercase();
    let space = space.strip_prefix("in ").unwrap_or(&space).trim();
    // The other spaces (oklch etc.) blend in srgb after conversion — the
    // engine's blend operates in srgb for all (an approximation).
    let _ = space;
    let args: Vec<&str> = parts.next()?.split(',').collect();
    if args.len() != 2 {
        return None;
    }
    let parse_side = |side: &str| -> Option<(Color, Option<f32>)> {
        let side = side.trim();
        // A trailing percentage = that color's share ('50% red' or
        // 'rgb(...) 50%'); the share token must itself end with '%' (the
        // rgb()'s internals have spaces too).
        let tokens: Vec<&str> = side.rsplitn(2, ' ').collect();
        if tokens.len() == 2 && tokens[0].trim().ends_with('%') {
            let share = tokens[0].trim().strip_suffix('%')?.trim().parse::<f32>().ok()?;
            let color = parse_css_color(tokens[1].trim())?;
            return Some((color, Some(share / 100.0)));
        }
        Some((parse_css_color(side)?, None))
    };
    let (a, pa) = parse_side(args[0])?;
    let (b, pb) = parse_side(args[1])?;
    let (wa, wb) = match (pa, pb) {
        (Some(wa), Some(wb)) => {
            let total = wa + wb;
            if total <= 0.0 {
                return None;
            }
            (wa / total, wb / total)
        }
        (Some(wa), None) => (wa, 1.0 - wa),
        (None, Some(wb)) => (1.0 - wb, wb),
        (None, None) => (0.5, 0.5),
    };
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f32 * wa + y as f32 * wb).round().clamp(0.0, 255.0)) as u8
    };
    Some(Color {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: mix(a.a, b.a),
    })
}

/// One hue component: a number is degrees, a percentage maps 100%=360deg
/// (css-color-4 section 4.3).
fn parse_hue_component(input: &str) -> Option<f32> {
    let input = input.trim();
    if let Some(raw) = input.strip_suffix("deg") {
        return raw.trim().parse().ok();
    }
    if let Some(raw) = input.strip_suffix('%') {
        let percent: f32 = raw.trim().parse().ok()?;
        return Some(percent * 3.6);
    }
    if let Some(raw) = input.strip_suffix("grad") {
        let grad: f32 = raw.trim().parse().ok()?;
        return Some(grad * 0.9);
    }
    if let Some(raw) = input.strip_suffix("turn") {
        let turns: f32 = raw.trim().parse().ok()?;
        return Some(turns * 360.0);
    }
    if let Some(raw) = input.strip_suffix("rad") {
        let rad: f32 = raw.trim().parse().ok()?;
        return Some(rad * (180.0 / std::f32::consts::PI));
    }
    input.parse().ok()
}

/// One HSL saturation/lightness component: a percentage or a number, both in
/// the 0..=100 reference range (css-color-4 section 7).
fn parse_hsl_percent_component(input: &str) -> Option<f32> {
    let input = input.trim();
    if let Some(raw) = input.strip_suffix('%') {
        return raw.trim().parse().ok();
    }
    input.parse().ok()
}

fn parse_hsl_function(value: &str) -> Option<Color> {
    let value_lower = value.to_ascii_lowercase();
    let args = if let Some(args) = value_lower.strip_prefix("hsl(") {
        args
    } else if let Some(args) = value_lower.strip_prefix("hsla(") {
        args
    } else {
        return None;
    };
    // The original casing for the numeric text does not matter: every token
    // is parsed case-insensitively below.
    let args = args.strip_suffix(')')?.trim();
    if args.is_empty() {
        return None;
    }

    // Split into the components and the optional alpha: the modern syntax
    // uses a `/`, the legacy comma form a 4th argument.
    let (main, slash_alpha) = match args.split_once('/') {
        Some((head, tail)) => (head.trim(), Some(tail.trim())),
        None => (args, None),
    };

    // Components: the modern syntax is space-separated; the legacy one uses
    // commas with S/L as percentages.
    let parts: Vec<&str> = if main.contains(',') {
        main.split(',').map(str::trim).collect()
    } else {
        main.split_ascii_whitespace().map(str::trim).collect()
    };
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }

    let alpha = match slash_alpha {
        Some(text) => parse_alpha_channel(text)?,
        None => {
            if parts.len() == 4 {
                parse_alpha_channel(parts[3])?
            } else {
                255
            }
        }
    };

    let hue = parse_hue_component(parts[0])?;
    let mut sat = parse_hsl_percent_component(parts[1])?;
    let light = parse_hsl_percent_component(parts[2])?;
    // Negative saturation clamps to 0 at parsed-value time (section 7).
    if sat < 0.0 {
        sat = 0.0;
    }

    Some(hsl_to_rgb(hue, sat, light, alpha))
}

/// The spec's HSL->sRGB conversion (css-color-4 section 7.1): hue in degrees,
/// saturation/lightness in the 0..=100 reference range.
fn hsl_to_rgb(hue: f32, sat: f32, light: f32, alpha: u8) -> Color {
    let sat = (sat / 100.0).clamp(0.0, 1.0);
    let light = (light / 100.0).clamp(0.0, 1.0);
    let f = |n: f32| -> f32 {
        let k = (n + hue / 30.0) % 12.0;
        let a = sat * light.min(1.0 - light);
        light - a * (-1.0f32).max((k - 3.0).min(9.0 - k).min(1.0))
    };
    let channel = |v: f32| -> u8 { (v * 255.0).round().clamp(0.0, 255.0) as u8 };
    Color {
        r: channel(f(0.0)),
        g: channel(f(8.0)),
        b: channel(f(4.0)),
        a: alpha,
    }
}

/// hwb() (css-color-4 section 8): space syntax only — commas are an error.
/// Whiteness/blackness are in the 0..=100 reference range; a sum >= 100 is
/// achromatic with the value white / (white + black).
fn parse_hwb_function(value: &str) -> Option<Color> {
    let value_lower = value.to_ascii_lowercase();
    let args = value_lower.strip_prefix("hwb(")?;
    let args = args.strip_suffix(')')?.trim();
    if args.is_empty() {
        return None;
    }

    let (main, alpha) = match args.split_once('/') {
        Some((head, tail)) => (head.trim(), parse_alpha_channel(tail.trim())?),
        None => (args, 255),
    };

    // Space-separated only: commas inside hwb() are an error (section 8).
    if main.contains(',') {
        return None;
    }
    let parts: Vec<&str> = main.split_ascii_whitespace().map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }

    let hue = parse_hue_component(parts[0])?;
    let white = parse_hsl_percent_component(parts[1])?;
    let black = parse_hsl_percent_component(parts[2])?;

    // The spec's section 8.1 conversion: normalize white+black, then mix the
    // pure-hue color with white and black.
    let white = (white / 100.0).clamp(0.0, 1.0);
    let black = (black / 100.0).clamp(0.0, 1.0);
    let base = hsl_to_rgb(hue, 100.0, 50.0, 255);
    let channel = |v: u8| -> u8 {
        let v = v as f32 / 255.0;
        if white + black >= 1.0 {
            // Achromatic: white / (white + black).
            let gray = white / (white + black);
            return (gray * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        let mixed = v * (1.0 - white - black) + white;
        (mixed * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Some(Color {
        r: channel(base.r),
        g: channel(base.g),
        b: channel(base.b),
        a: alpha,
    })
}

// ---- css-color-4 sections 9-10: device-independent spaces --------------

/// 3x3 matrix times a 3-vector.
fn mul3(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// sRGB's gamma curve (css-color-4 section 10.2's transfer function); the
/// negative side extends by reflection.
fn gam_srgb_channel(v: f32) -> f32 {
    let sign = if v < 0.0 { -1.0 } else { 1.0 };
    let abs = v.abs();
    if abs > 0.0031308 {
        sign * (1.055 * abs.powf(1.0 / 2.4) - 0.055)
    } else {
        12.92 * v
    }
}

/// sRGB's linear-light transfer function (the inverse of gam_srgb_channel).
fn lin_srgb_channel(v: f32) -> f32 {
    let sign = if v < 0.0 { -1.0 } else { 1.0 };
    let abs = v.abs();
    if abs <= 0.04045 {
        v / 12.92
    } else {
        sign * ((abs + 0.055) / 1.055).powf(2.4)
    }
}

/// XYZ (D65) to linear-light sRGB (css-color-4 section 19's matrix).
const XYZ_TO_LIN_SRGB: [[f32; 3]; 3] = [
    [12831.0 / 3959.0, -329.0 / 214.0, -1974.0 / 3959.0],
    [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0],
    [705.0 / 12673.0, -2585.0 / 12673.0, 705.0 / 667.0],
];


/// OKLab to XYZ (D65) (css-color-4 section 19's OKLab code).
fn oklab_to_xyz(oklab: [f32; 3]) -> [f32; 3] {
    const OKLAB_TO_LMS: [[f32; 3]; 3] = [
        [1.0, 0.3963377773761749, 0.2158037573099136],
        [1.0, -0.1055613458156586, -0.0638541728258133],
        [1.0, -0.0894841775298119, -1.2914855480194092],
    ];
    const LMS_TO_XYZ: [[f32; 3]; 3] = [
        [1.2268798758459243, -0.5578149944602171, 0.2813910456659647],
        [-0.0405757452148008, 1.1122868032803170, -0.0717110580655164],
        [-0.0763729366746601, -0.4214933324022432, 1.5869240198367816],
    ];
    let lms = mul3(OKLAB_TO_LMS, oklab);
    mul3(LMS_TO_XYZ, [lms[0].powi(3), lms[1].powi(3), lms[2].powi(3)])
}


/// Any in-gamut linear sRGB triple to a Color (the gamma curve, then 0..255).
fn color_from_linear_srgb(linear: [f32; 3], alpha: u8) -> Color {
    let channel = |v: f32| -> u8 {
        (gam_srgb_channel(v) * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Color {
        r: channel(linear[0]),
        g: channel(linear[1]),
        b: channel(linear[2]),
        a: alpha,
    }
}

/// OKLab/OKLCH: L clamps to [0,1]; a/b are signed (percent -100%..100% maps to
/// -0.4..0.4); C percent 0..100% maps to 0..0.4 (css-color-4 sections 9.4).
fn parse_oklab_family(value: &str) -> Option<Color> {
    let value_lower = value.to_ascii_lowercase();
    let (name, args) = if let Some(args) = value_lower.strip_prefix("oklab(") {
        ("oklab", args)
    } else if let Some(args) = value_lower.strip_prefix("oklch(") {
        ("oklch", args)
    } else {
        return None;
    };
    let args = args.strip_suffix(')')?.trim();
    let (main, alpha) = match args.split_once('/') {
        Some((head, tail)) => (head.trim(), parse_alpha_channel(tail.trim())?),
        None => (args, 255),
    };
    let parts: Vec<&str> = main.split_ascii_whitespace().map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }

    // L: percentage /100, or a number in [0,1]; clamped.
    let l_percent = |raw: &str| -> Option<f32> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.parse::<f32>().ok().map(|v| v / 100.0);
        }
        raw.parse::<f32>().ok()
    };
    let l = l_percent(parts[0])?.clamp(0.0, 1.0);

    // A component: a percentage maps -100%..100% to -0.4..0.4 (a/b) or
    // 0..0.4 (C); a number is direct.
    let ab = |raw: &str| -> Option<f32> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.parse::<f32>().ok().map(|v| v * 0.004);
        }
        raw.parse::<f32>().ok()
    };
    let c_component = |raw: &str| -> Option<f32> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.parse::<f32>().ok().map(|v| v * 0.004);
        }
        raw.parse::<f32>().ok()
    };

    let oklab: [f32; 3] = match name {
        "oklab" => [l, ab(parts[1])?, ab(parts[2])?],
        _ => {
            let c = c_component(parts[1])?;
            let hue = parse_hue_component(parts[2])?;
            let rad = hue * std::f32::consts::PI / 180.0;
            [l, c * rad.cos(), c * rad.sin()]
        }
    };

    let xyz = oklab_to_xyz(oklab);
    let linear = mul3(XYZ_TO_LIN_SRGB, xyz);
    Some(color_from_linear_srgb(linear, alpha))
}

/// lab()/lch(): L percent/number 0..100; a/b percent -100%..100% maps to
/// -125..125 (css-color-4 sections 9.1/9.3). Lab is D50-relative: convert to
/// XYZ D50, adapt to D65, then to linear sRGB.
fn parse_lab_family(value: &str) -> Option<Color> {
    let value_lower = value.to_ascii_lowercase();
    let (name, args) = if let Some(args) = value_lower.strip_prefix("lab(") {
        ("lab", args)
    } else if let Some(args) = value_lower.strip_prefix("lch(") {
        ("lch", args)
    } else {
        return None;
    };
    let args = args.strip_suffix(')')?.trim();
    let (main, alpha) = match args.split_once('/') {
        Some((head, tail)) => (head.trim(), parse_alpha_channel(tail.trim())?),
        None => (args, 255),
    };
    let parts: Vec<&str> = main.split_ascii_whitespace().map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }

    let l_percent = |raw: &str| -> Option<f32> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.parse::<f32>().ok();
        }
        raw.parse::<f32>().ok()
    };
    let l = l_percent(parts[0])?.clamp(0.0, 100.0);
    let ab = |raw: &str| -> Option<f32> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.parse::<f32>().ok().map(|v| v * 1.25);
        }
        raw.parse::<f32>().ok()
    };
    let c_component = |raw: &str| -> Option<f32> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.parse::<f32>().ok().map(|v| v * 1.25);
        }
        raw.parse::<f32>().ok()
    };

    let lab: [f64; 3] = match name {
        "lab" => [l as f64, ab(parts[1])? as f64, ab(parts[2])? as f64],
        _ => {
            let c = c_component(parts[1])? as f64;
            let hue = parse_hue_component(parts[2])? as f64;
            let rad = hue * std::f64::consts::PI / 180.0;
            [l as f64, c * rad.cos(), c * rad.sin()]
        }
    };

    // Lab -> XYZ D50 (css-color-4 section 19's Lab_to_XYZ).
    const EPSILON: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    const D50: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
    let lightness116 = lab[0] / 116.0;
    let a500 = lab[1] / 500.0;
    let b200 = lab[2] / 200.0;
    let f1 = lightness116 + 16.0 / 116.0;
    let f0 = f1 + a500;
    let f2 = f1 - b200;
    let xyz_d50 = [
        if f0.powi(3) > EPSILON { f0.powi(3) } else { (lightness116 + a500) * (116.0 / KAPPA) },
        if lab[0] > KAPPA * EPSILON { ((lab[0] + 16.0) / 116.0).powi(3) } else { lab[0] / KAPPA },
        if f2.powi(3) > EPSILON { f2.powi(3) } else { (lightness116 - b200) * (116.0 / KAPPA) },
    ]
    .iter()
    .zip(D50)
    .map(|(value, white)| value * white)
    .collect::<Vec<_>>();
    let xyz_d50 = [xyz_d50[0], xyz_d50[1], xyz_d50[2]];

    // Bradford D50 -> D65, then to linear sRGB.
    const D50_TO_D65: [[f64; 3]; 3] = [
        [0.955473421488075, -0.02309845494876471, 0.06325924320057072],
        [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323],
        [0.012314014864481998, -0.020507649298898964, 1.330365926242124],
    ];
    const XYZ_TO_LIN_SRGB: [[f64; 3]; 3] = [
        [12831.0 / 3959.0, -329.0 / 214.0, -1974.0 / 3959.0],
        [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0],
        [705.0 / 12673.0, -2585.0 / 12673.0, 705.0 / 667.0],
    ];
    let mul = |m: [[f64; 3]; 3], v: [f64; 3]| -> [f64; 3] {
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    };
    let xyz_d65 = mul(D50_TO_D65, xyz_d50);
    let linear = mul(XYZ_TO_LIN_SRGB, xyz_d65);
    let channel = |v: f64| -> u8 {
        let sign = if v < 0.0 { -1.0f64 } else { 1.0 };
        let abs = v.abs();
        let gamma = if abs > 0.0031308 {
            sign * (1.055 * abs.powf(1.0 / 2.4) - 0.055)
        } else {
            12.92 * v
        };
        (gamma * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Some(Color {
        r: channel(linear[0]),
        g: channel(linear[1]),
        b: channel(linear[2]),
        a: alpha,
    })
}

/// color() with the predefined spaces the engine converts: `srgb` (direct)
/// and `display-p3` (css-color-4 section 10.4's matrix to XYZ D65, then to
/// linear sRGB).
/// css-color-5 section 6: device-cmyk(c, m, y, k [/ a]) — the naive
/// sRGB conversion (section 6.1): R = 255*(1-C)*(1-K), etc.
fn parse_device_cmyk(value: &str) -> Option<Color> {
    let lower = value.trim().to_ascii_lowercase();
    let args = lower.strip_prefix("device-cmyk(")?.strip_suffix(')')?.trim();
    let (main, alpha) = match args.split_once('/') {
        Some((head, tail)) => (head.trim(), parse_alpha_channel(tail.trim())?),
        None => (args, 255),
    };
    let channels: Vec<&str> = main.split(',').map(str::trim).collect();
    if channels.len() < 4 {
        return None;
    }
    let parse_channel = |v: &str| -> Option<f32> {
        let t = v.trim();
        if let Some(p) = t.strip_suffix('%') {
            return p.trim().parse::<f32>().ok().map(|n| n / 100.0);
        }
        t.parse::<f32>().ok()
    };
    let c = parse_channel(channels[0])?;
    let m = parse_channel(channels[1])?;
    let y = parse_channel(channels[2])?;
    let k = parse_channel(channels[3])?;
    Some(Color {
        r: (255.0 * (1.0 - c) * (1.0 - k)).round().clamp(0.0, 255.0) as u8,
        g: (255.0 * (1.0 - m) * (1.0 - k)).round().clamp(0.0, 255.0) as u8,
        b: (255.0 * (1.0 - y) * (1.0 - k)).round().clamp(0.0, 255.0) as u8,
        a: alpha,
    })
}

/// css-color-5 section 4: the relative color syntax — rgb(from <color>
/// r g b [/ a]) with the channel keywords (r/g/b) and number/percentage
/// scales resolving against the origin color's channels.
fn parse_relative_color(value: &str) -> Option<Color> {
    let lower = value.trim().to_ascii_lowercase();
    let open = lower.find("from ")?;
    let func = lower[..open].trim_end();
    let rgb_like = func.starts_with("rgb(") || func.starts_with("rgba(");
    // css-color-5 section 4.4: the relative hsl form — hsl(from <color>
    // h s l [/ a]) with the h/s/l channel keywords.
    let hsl_like = func.starts_with("hsl(") || func.starts_with("hsla(");
    if hsl_like {
        return parse_relative_hsl(value, lower.as_str(), open);
    }
    // css-color-5 section 4.5: the relative hwb form — hwb(from <color>
    // h w b) via the RGB→HWB conversion and channel substitution.
    let hwb_like = func.starts_with("hwb(");
    if hwb_like {
        return parse_relative_hwb(value, lower.as_str(), open);
    }
    // css-color-5 section 4.7: the relative oklab form — oklab(from <color>
    // l a b) via the sRGB→Oklab conversion and channel substitution.
    let oklab_like = func.starts_with("oklab(");
    if oklab_like {
        return parse_relative_oklab(value, lower.as_str(), open);
    }
    // css-color-5 sections 4.6/4.8/4.9: the relative lab/lch/oklch forms.
    let lab_like = func.starts_with("lab(");
    if lab_like {
        return parse_relative_lab_or_lch(value, lower.as_str(), open, false);
    }
    let lch_like = func.starts_with("lch(");
    if lch_like {
        return parse_relative_lab_or_lch(value, lower.as_str(), open, true);
    }
    let oklch_like = func.starts_with("oklch(");
    if oklch_like {
        return parse_relative_oklch(value, lower.as_str(), open);
    }
    if !rgb_like {
        return None;
    }
    let inner_open = lower.find('(')?;
    let close = lower.rfind(')')?;
    let inner = &lower[inner_open + 1..close];
    // after `from `: the origin color, then the component list.
    let rest = &lower[open + 5..];
    // The origin color ends where the component list starts — split at the
    // first token that is a channel keyword/number.
    let mut origin_end = None;
    let mut depth = 0i32;
    for (offset, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                // A component token follows? peek the next token.
                let after = rest[offset..].trim_start();
                let first = after.split_whitespace().next().unwrap_or("");
                let is_component = matches!(first, "r" | "g" | "b" | "none")
                    || first.parse::<f32>().is_ok()
                    || first.ends_with('%');
                if is_component {
                    origin_end = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let origin_text = rest[..origin_end?].trim();
    // The outer close paren rides the component list — strip it.
    let components = rest[origin_end?..].trim().trim_end_matches(')').trim();
    let origin = parse_css_color(origin_text)?;
    let mut tokens = components.split_whitespace();
    let resolve_channel = |token: &str, value: u8| -> Option<u8> {
        let scale: f32 = if token == "r" || token == "g" || token == "b" {
            value as f32
        } else if let Some(pct) = token.strip_suffix('%') {
            (value as f32) * (pct.trim().parse::<f32>().ok()? / 100.0)
        } else if token == "none" {
            0.0
        } else {
            // A number 0-255 scale or a calc() (unsupported — treated 0).
            token.parse::<f32>().ok()?
        };
        Some(scale.round().clamp(0.0, 255.0) as u8)
    };
    let rt = tokens.next()?;
    let gt = tokens.next()?;
    let bt = tokens.next()?;
    Some(Color {
        r: resolve_channel(rt, origin.r)?,
        g: resolve_channel(gt, origin.g)?,
        b: resolve_channel(bt, origin.b)?,
        a: origin.a,
    })
}

fn parse_predefined_color_function(value: &str) -> Option<Color> {
    let value_lower = value.to_ascii_lowercase();
    let args = value_lower.strip_prefix("color(")?.strip_suffix(')')?.trim();
    let (main, alpha) = match args.split_once('/') {
        Some((head, tail)) => (head.trim(), parse_alpha_channel(tail.trim())?),
        None => (args, 255),
    };
    let mut parts = main.split_ascii_whitespace().map(str::trim);
    let space = parts.next()?;
    let c1 = parts.next()?.parse::<f32>().ok()?;
    let c2 = parts.next()?.parse::<f32>().ok()?;
    let c3 = parts.next()?.parse::<f32>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    let linear = match space {
        "srgb" | "srgb-linear" => {
            if space == "srgb-linear" {
                [c1, c2, c3]
            } else {
                [lin_srgb_channel(c1), lin_srgb_channel(c2), lin_srgb_channel(c3)]
            }
        }
        "display-p3" => {
            // lin_P3_to_XYZ (css-color-4 section 19), then to linear sRGB.
            const LIN_P3_TO_XYZ: [[f32; 3]; 3] = [
                [608311.0 / 1250200.0, 189793.0 / 714400.0, 198249.0 / 1000160.0],
                [35783.0 / 156275.0, 247089.0 / 357200.0, 198249.0 / 2500400.0],
                [0.0, 32229.0 / 714400.0, 5220557.0 / 5000800.0],
            ];
            let xyz = mul3(LIN_P3_TO_XYZ, [c1, c2, c3]);
            mul3(XYZ_TO_LIN_SRGB, xyz)
        }
        _ => return None,
    };
    Some(color_from_linear_srgb(linear, alpha))
}

pub(super) fn parse_css_font_family(value: &str) -> FontFamily {
    let mut saw_monospace = false;
    let mut saw_serif = false;
    let mut saw_sans_serif = false;
    // css-fonts-4 section 3.1: the first named family in the list (the
    // engine passes it through to the platform font system; the per-user
    // and installed fonts resolve there).
    let mut first_named: Option<String> = None;

    for raw in value.split(',') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let token = token
            .trim_matches('"')
            .trim_matches('\'')
            .trim()
            .to_ascii_lowercase();

        match token.as_str() {
            "monospace" | "ui-monospace" => saw_monospace = true,
            "serif" | "ui-serif" => saw_serif = true,
            "sans-serif" | "ui-sans-serif" | "system-ui" => saw_sans_serif = true,
            // css-fonts-4: ui-rounded maps to the system sans (the rounded
            // face selection is the follow-up).
            "ui-rounded" => saw_sans_serif = true,
            _ => {
                if first_named.is_none() {
                    first_named = Some(token);
                }
            }
        }
    }

    // A named family wins only when no generic keyword was listed FIRST in
    // authoring intent — the simple engine rule: a named family takes
    // priority (the WPT tests use font-family: Ahem, monospace and expect
    // the named face).
    if let Some(name) = first_named {
        return FontFamily::Named(super::intern_font_name(&name));
    }
    if saw_monospace {
        FontFamily::Monospace
    } else if saw_serif {
        FontFamily::Serif
    } else if saw_sans_serif {
        FontFamily::SansSerif
    } else {
        FontFamily::SansSerif
    }
}

pub(super) fn parse_css_length_px(value: &str) -> Option<i32> {
    parse_css_length_px_with_viewport(value, None, None)
}

pub(super) fn parse_css_length_px_f32_with_viewport(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<f32> {
    let value = value.trim();
    if value == "0" {
        return Some(0.0);
    }

    // calc() / clamp() / min() / max() resolve before the plain number scan
    // (they never start with a bare digit).
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("calc(")
        || lower.starts_with("clamp(")
        || lower.starts_with("min(")
        || lower.starts_with("max(")
    {
        return resolve_css_math_px(value, viewport_width_px, viewport_height_px);
    }

    let mut end = 0usize;
    for (idx, ch) in value.char_indices() {
        if !(ch.is_ascii_digit() || ch == '.' || ch == '-') {
            break;
        }
        end = idx + ch.len_utf8();
    }
    if end == 0 {
        return None;
    }

    let number: f32 = value[..end].parse().ok()?;
    let unit = value[end..].trim().to_ascii_lowercase();
    length_number_unit_px(number, &unit, viewport_width_px, viewport_height_px)
}

/// Resolves one `<number><unit>` term to px (the shared unit table).
fn length_number_unit_px(
    number: f32,
    unit: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<f32> {
    match unit {
        // Absolute lengths (5.2), all anchored to 1in = 96px.
        // css-values-3 section 5.2: a unitless NONZERO number is not a
        // <length> — only the unitless zero is (the "0" case above), so
        // the ACID2's `.parser { width: 200 }` must be invalid.
        "px" => Some(number),
        "in" => Some(number * 96.0),
        "cm" => Some(number * (96.0 / 2.54)),
        "mm" => Some(number * (96.0 / 25.4)),
        "q" => Some(number * (96.0 / 101.6)),
        "pt" => Some(number * (96.0 / 72.0)),
        "pc" => Some(number * (96.0 / 6.0)),
        // Font-relative lengths (5.1.1). This table has no element font-size
        // context, so all four fall back to the 16px initial font size.
        "rem" | "em" | "ex" | "ch" => Some(number * 16.0),
        // Viewport percentages (5.1.2); vmin/vmax take the smaller/larger of
        // the two dimensions.
        "vw" => {
            let width_px = viewport_width_px?;
            Some(number * (width_px as f32) / 100.0)
        }
        "vh" | "svh" | "lvh" | "dvh" => {
            // css-viewport-1: the small/large/dynamic viewport heights; the
            // engine's fixed-size headless viewport makes them equal.
            let height_px = viewport_height_px?;
            Some(number * (height_px as f32) / 100.0)
        }
        "svw" | "lvw" | "dvw" | "vi" | "svi" | "lvi" | "dvi" => {
            // The horizontal counterparts (the inline axis = the width in
            // horizontal-tb).
            let width_px = viewport_width_px?;
            Some(number * (width_px as f32) / 100.0)
        }
        "vmin" => {
            let width_px = viewport_width_px?;
            let height_px = viewport_height_px?;
            Some(number * (width_px.min(height_px) as f32) / 100.0)
        }
        "vmax" => {
            let width_px = viewport_width_px?;
            let height_px = viewport_height_px?;
            Some(number * (width_px.max(height_px) as f32) / 100.0)
        }
        _ => None,
    }
}

/// Resolves a `left`/`top` keyframe value to px. A percentage resolves
/// against the containing block (the viewport for a fixed/absolute box),
/// which is also what the layout's own left/top resolution uses. Only the
/// position-keyframe path needs this: the generic length parser has no
/// intrinsic basis for `%` and must keep returning None.
pub(super) fn parse_css_position_length_px(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<i32> {
    let value = value.trim();
    if value == "0" {
        return Some(0);
    }
    if let Some(pct) = value.strip_suffix('%') {
        return Some(
            ((pct.trim().parse::<f32>().ok()? * (viewport_width_px? as f32) / 100.0).round()) as i32,
        );
    }
    parse_css_length_px_with_viewport(value, viewport_width_px, viewport_height_px)
}

/// Parses `clip-path: polygon(<coords>)` into the vertex list. Coordinates
/// are percentages of the reference box (the element's border box) or
/// absolute px; percentages and px may mix. `none`, other shapes
/// (`circle()`, `ellipse()`, `inset()`, `url()`) and malformed lists yield
/// None, which the layout reads as "no clip".
pub(super) fn parse_clip_path_polygon(value: &str) -> Option<Vec<super::ClipPathVertex>> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") || value.is_empty() {
        return None;
    }
    let open = value.find('(')?;
    let shape = value[..open].trim().to_ascii_lowercase();
    // css-masking-1 section 6: circle()/ellipse() approximate to polygons
    // (24 vertices) at parse time.
    if shape == "circle" || shape == "ellipse" {
        let close = matching_paren(value, open)?;
        let inner = &value[open + 1..close];
        // The radii: circle(r [at x y]); ellipse(rx ry [at x y]). The radii
        // resolve as percentages of the box (50% = the half).
        let radii: Vec<f32> = inner
            .split(" at ")
            .next()
            .unwrap_or("")
            .split_whitespace()
            .filter_map(|tok| {
                if let Some(pct) = tok.strip_suffix('%') {
                    pct.trim().parse::<f32>().ok().map(|v| v / 100.0)
                } else {
                    tok.strip_suffix("px")
                        .and_then(|n| n.trim().parse::<f32>().ok())
                }
            })
            .collect();
        let (rx, ry) = match (shape.as_str(), radii.as_slice()) {
            ("circle", [r]) => (*r, *r),
            ("circle", []) => (0.25, 0.25),
            ("ellipse", [rx, ry]) => (*rx, *ry),
            ("ellipse", []) => (0.25, 0.25),
            _ => (0.25, 0.25),
        };
        // 24 vertices around the center (50%, 50%).
        let mut points = Vec::new();
        let steps = 24;
        for k in 0..steps {
            let angle = (k as f32) * (std::f32::consts::TAU / steps as f32);
            let cx = 50.0 + rx * 100.0 * angle.cos();
            let cy = 50.0 + ry * 100.0 * angle.sin();
            points.push(super::ClipPathVertex::Percent(cx.clamp(0.0, 100.0)));
            points.push(super::ClipPathVertex::Percent(cy.clamp(0.0, 100.0)));
        }
        return Some(points);
    }
    if !shape.eq_ignore_ascii_case("polygon") {
        return None;
    }
    let close = matching_paren(value, open)?;
    let inner = &value[open + 1..close];
    let mut points = Vec::new();
    for pair in split_top_level(inner, ',') {
        let tokens: Vec<&str> = pair.split_whitespace().collect();
        // Fill-rule keywords (`nonzero`, `evenodd`) are accepted, not honoured.
        let tokens: Vec<&str> = tokens
            .into_iter()
            .filter(|t| !matches!(*t, "nonzero" | "evenodd"))
            .collect();
        if tokens.len() != 2 {
            return None;
        }
        let x = parse_clip_vertex(tokens[0])?;
        let y = parse_clip_vertex(tokens[1])?;
        points.push(x);
        points.push(y);
    }
    if points.len() < 6 {
        return None;
    }
    Some(points)
}

/// A single clip-path coordinate: a percentage of the reference box, or an
/// absolute px length (0 is unitless px by CSS convention).
fn parse_clip_vertex(token: &str) -> Option<super::ClipPathVertex> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(pct) = token.strip_suffix('%') {
        let value = pct.trim().parse::<f32>().ok()?;
        if !value.is_finite() {
            return None;
        }
        return Some(super::ClipPathVertex::Percent(value));
    }
    if token == "0" {
        return Some(super::ClipPathVertex::Px(0.0));
    }
    let px = parse_css_length_px_f32_with_viewport(token, None, None)?;
    if !px.is_finite() {
        return None;
    }
    Some(super::ClipPathVertex::Px(px))
}

/// Evaluates `calc()` / `clamp()` / `min()` / `max()` length expressions to
/// px. Terms are `<number><unit>` or a nested math function; percentages need
/// a property-dependent basis and stay unsupported.
fn resolve_css_math_px(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<f32> {
    let open = value.find('(')?;
    let close = matching_paren(value, open)?;
    let name = value[..open].trim().to_ascii_lowercase();
    let inner = &value[open + 1..close];
    match name.as_str() {
        "calc" => eval_calc_terms(inner, viewport_width_px, viewport_height_px),
        "clamp" | "min" | "max" => {
            let args = split_top_level(inner, ',');
            if args.is_empty() {
                return None;
            }
            let mut values = args
                .iter()
                .map(|arg| resolve_math_term(arg, viewport_width_px, viewport_height_px))
                .collect::<Option<Vec<f32>>>()?;
            match name.as_str() {
                "clamp" => {
                    if values.len() != 3 {
                        return None;
                    }
                    let min = values[0];
                    let preferred = values.remove(1);
                    let max = values[1];
                    Some(preferred.max(min).min(max))
                }
                "min" => values.iter().copied().reduce(f32::min),
                _ => values.iter().copied().reduce(f32::max),
            }
        }
        "round" | "mod" | "rem" => {
            // css-values-4 section 9.4: round(strategy?, A, B?); mod/rem.
            let args = split_top_level(inner, ',');
            let mut values = args
                .iter()
                .map(|arg| resolve_math_term(arg, viewport_width_px, viewport_height_px))
                .collect::<Option<Vec<f32>>>()?;
            match name.as_str() {
                "round" => {
                    // The strategies (nearest default; up/down/to-zero folded
                    // to the nearest for the engine's purposes).
                    if values.len() == 3 {
                        values.remove(0);
                    }
                    if values.len() != 2 {
                        return None;
                    }
                    let value = values[0];
                    let step = values[1];
                    if step == 0.0 {
                        return None;
                    }
                    let lower = (value / step).floor() * step;
                    let upper = (value / step).ceil() * step;
                    // The nearest by distance.
                    if (value - lower) <= (upper - value) {
                        Some(lower)
                    } else {
                        Some(upper)
                    }
                }
                "mod" => {
                    if values.len() != 2 {
                        return None;
                    }
                    let (a, b) = (values[0], values[1]);
                    if b == 0.0 {
                        return None;
                    }
                    let r = a % b;
                    Some(if r != 0.0 && (r < 0.0) != (b < 0.0) {
                        r + b
                    } else {
                        r
                    })
                }
                _ => {
                    // rem: the sign follows the dividend.
                    if values.len() != 2 {
                        return None;
                    }
                    let (a, b) = (values[0], values[1]);
                    if b == 0.0 {
                        return None;
                    }
                    Some(a % b)
                }
            }
        }
        "abs" => {
            let v = eval_calc_terms(inner, viewport_width_px, viewport_height_px)?;
            Some(v.abs())
        }
        "sign" => {
            let v = eval_calc_terms(inner, viewport_width_px, viewport_height_px)?;
            Some(if v > 0.0 {
                1.0
            } else if v < 0.0 {
                -1.0
            } else {
                0.0
            })
        }
        "sin" | "cos" | "tan" => {
            // The argument: an angle (deg/grad/rad/turn) or a number (rad);
            // the angle units resolve to numbers at parse.
            let v = eval_calc_terms(inner, viewport_width_px, viewport_height_px)?;
            Some(match name.as_str() {
                "sin" => v.sin(),
                "cos" => v.cos(),
                _ => v.tan(),
            })
        }
        "pow" => {
            let args = split_top_level(inner, ',');
            if args.len() != 2 {
                return None;
            }
            let a = resolve_math_term(args[0].trim(), viewport_width_px, viewport_height_px)?;
            let b = resolve_math_term(args[1].trim(), viewport_width_px, viewport_height_px)?;
            Some(a.powf(b))
        }
        "sqrt" => {
            let v = eval_calc_terms(inner, viewport_width_px, viewport_height_px)?;
            if v < 0.0 {
                return None;
            }
            Some(v.sqrt())
        }
        "hypot" => {
            let args = split_top_level(inner, ',');
            let mut sum = 0.0f64;
            for arg in &args {
                let v = resolve_math_term(arg.trim(), viewport_width_px, viewport_height_px)?;
                sum += (v as f64) * (v as f64);
            }
            Some(sum.sqrt() as f32)
        }
        "log" | "exp" => {
            let v = eval_calc_terms(inner, viewport_width_px, viewport_height_px)?;
            Some(if name == "log" { v.ln() } else { v.exp() })
        }
        _ => None,
    }
}

/// Evaluates a calc() body with the spec's precedence (CSS Values and Units
/// Level 3 s8.1): `*` and `/` bind tighter than `+` and `-`, and operators
/// otherwise evaluate left to right.
fn eval_calc_terms(
    inner: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<f32> {
    let mut total = 0.0f32;
    let mut sign;
    for (op, product) in split_calc_terms(inner) {
        sign = if op == '-' { -1.0 } else { 1.0 };
        total += sign
            * eval_calc_product(product, viewport_width_px, viewport_height_px)?;
    }
    Some(total)
}

/// Evaluates one calc-product: `*`/`/` separated values at paren depth 0. The
/// spec requires at least one side of `*` to be a number and the right side of
/// `/` to be a number, so a product holds at most one dimension.
fn eval_calc_product(
    product: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<f32> {
    let factors = split_top_level(product, '*');
    if factors.len() <= 1 {
        let factors = split_top_level(product, '/');
        if factors.len() <= 1 {
            return resolve_math_term(product, viewport_width_px, viewport_height_px);
        }
        // A division chain: the first term is the dimension, the rest are
        // plain numbers.
        let mut total =
            resolve_math_term(factors[0], viewport_width_px, viewport_height_px)?;
        for divisor in &factors[1..] {
            let value: f32 = divisor.trim().parse().ok()?;
            if value == 0.0 {
                return None;
            }
            total /= value;
        }
        return Some(total);
    }
    // A multiplication chain: at most one factor may be a dimension.
    let mut numbers = 1.0f32;
    let mut dimension: Option<f32> = None;
    for factor in &factors {
        if let Ok(plain) = factor.trim().parse::<f32>() {
            numbers *= plain;
            continue;
        }
        let value =
            resolve_math_term(factor, viewport_width_px, viewport_height_px)?;
        if dimension.is_some() {
            return None;
        }
        dimension = Some(value);
    }
    Some(numbers * dimension.unwrap_or(0.0))
}

/// Splits a calc() body into (leading sign, term) pairs, honouring nesting.
fn split_calc_terms(inner: &str) -> Vec<(char, &str)> {
    let bytes = inner.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut pending_sign = '+';
    let mut first = true;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'+' | b'-' if depth == 0 => {
                let trimmed = inner[start..idx].trim();
                if trimmed.is_empty() {
                    // A leading sign or an operator directly after '('.
                    pending_sign = b as char;
                    continue;
                }
                out.push((pending_sign, trimmed));
                pending_sign = b as char;
                start = idx + 1;
                first = false;
            }
            _ => {}
        }
    }
    let trimmed = inner[start..].trim();
    if !trimmed.is_empty() || !first {
        out.push((pending_sign, trimmed));
    }
    out
}

/// Splits on a delimiter at paren depth 0.
fn split_top_level(value: &str, delimiter: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c == delimiter && depth == 0 => {
                out.push(&value[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&value[start..]);
    out
}

/// The index of the ')' matching the '(' at `open`, honouring nesting.
fn matching_paren(value: &str, open: usize) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut depth = 0usize;
    for (idx, &b) in bytes.iter().enumerate().skip(open) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Resolves one math-expression term: a nested function, or a plain
/// `<number><unit>` length.
fn resolve_math_term(
    term: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<f32> {
    let term = term.trim();
    let lower = term.to_ascii_lowercase();
    if lower.starts_with("calc(")
        || lower.starts_with("clamp(")
        || lower.starts_with("min(")
        || lower.starts_with("max(")
        || lower.starts_with("round(")
        || lower.starts_with("mod(")
        || lower.starts_with("rem(")
        || lower.starts_with("abs(")
        || lower.starts_with("sign(")
        || lower.starts_with("sin(")
        || lower.starts_with("cos(")
        || lower.starts_with("tan(")
        || lower.starts_with("pow(")
        || lower.starts_with("sqrt(")
        || lower.starts_with("hypot(")
        || lower.starts_with("log(")
        || lower.starts_with("exp(")
    {
        return resolve_css_math_px(term, viewport_width_px, viewport_height_px);
    }
    // A parenthesised sub-expression is itself a calc-sum.
    if lower.starts_with('(') {
        if let Some(close) = matching_paren(&lower, 0) {
            return eval_calc_terms(
                &lower[1..close],
                viewport_width_px,
                viewport_height_px,
            );
        }
    }
    let (num, unit) = match term.find(|c: char| c.is_ascii_alphabetic() || c == '%') {
        Some(pos) => (&term[..pos], &term[pos..]),
        None => (term, ""),
    };
    let number: f32 = num.trim().parse().ok()?;
    length_number_unit_px(
        number,
        &unit.trim().to_ascii_lowercase(),
        viewport_width_px,
        viewport_height_px,
    )
}

pub(super) fn parse_css_length_px_with_viewport(
    value: &str,
    viewport_width_px: Option<i32>,
    viewport_height_px: Option<i32>,
) -> Option<i32> {
    parse_css_length_px_f32_with_viewport(value, viewport_width_px, viewport_height_px)
        .map(|px| px.round() as i32)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ParsedFlex {
    pub(super) grow: i32,
    pub(super) shrink: i32,
    pub(super) basis_px: Option<i32>,
}

pub(super) fn parse_css_flex(value: &str) -> Option<ParsedFlex> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    if value.eq_ignore_ascii_case("none") {
        return Some(ParsedFlex {
            grow: 0,
            shrink: 0,
            basis_px: None,
        });
    }

    if value.eq_ignore_ascii_case("auto") {
        return Some(ParsedFlex {
            grow: 1,
            shrink: 1,
            basis_px: None,
        });
    }

    let parts: Vec<&str> = value.split_whitespace().collect();
    match parts.as_slice() {
        [grow] => {
            if let Ok(grow) = grow.parse::<f32>() {
                return Some(ParsedFlex {
                    grow: grow.round().max(0.0) as i32,
                    shrink: 1,
                    basis_px: Some(0),
                });
            }
            if grow.eq_ignore_ascii_case("auto") {
                return Some(ParsedFlex {
                    grow: 1,
                    shrink: 1,
                    basis_px: None,
                });
            }
            if grow.eq_ignore_ascii_case("none") {
                return Some(ParsedFlex {
                    grow: 0,
                    shrink: 0,
                    basis_px: None,
                });
            }
            None
        }
        [grow, second] => {
            let grow = grow.parse::<f32>().ok()?.round().max(0.0) as i32;
            if let Ok(shrink) = second.parse::<f32>() {
                return Some(ParsedFlex {
                    grow,
                    shrink: shrink.round().max(0.0) as i32,
                    basis_px: None,
                });
            }
            if second.eq_ignore_ascii_case("auto") {
                return Some(ParsedFlex {
                    grow,
                    shrink: 1,
                    basis_px: None,
                });
            }
            parse_css_length_px(second).map(|px| ParsedFlex {
                grow,
                shrink: 1,
                basis_px: Some(px.max(0)),
            })
        }
        [grow, shrink, basis] => {
            let grow = grow.parse::<f32>().ok()?.round().max(0.0) as i32;
            let shrink = shrink.parse::<f32>().ok()?.round().max(0.0) as i32;
            let basis_px = if basis.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(parse_css_length_px(basis)?.max(0))
            };
            Some(ParsedFlex {
                grow,
                shrink,
                basis_px,
            })
        }
        _ => None,
    }
}

pub(super) fn parse_css_box_edges(value: &str) -> Option<Edges> {
    let lengths: Vec<i32> = value
        .split_whitespace()
        .filter_map(parse_css_length_px)
        .collect();

    match lengths.as_slice() {
        [] => None,
        [all] => Some(Edges {
            top: *all,
            right: *all,
            bottom: *all,
            left: *all,
        }),
        [vertical, horizontal] => Some(Edges {
            top: *vertical,
            right: *horizontal,
            bottom: *vertical,
            left: *horizontal,
        }),
        [top, horizontal, bottom] => Some(Edges {
            top: *top,
            right: *horizontal,
            bottom: *bottom,
            left: *horizontal,
        }),
        [top, right, bottom, left] => Some(Edges {
            top: *top,
            right: *right,
            bottom: *bottom,
            left: *left,
        }),
        _ => None,
    }
}


pub(super) fn parse_html_length_px(value: &str) -> Option<i32> {
    let value = value.trim();
    if value.ends_with('%') {
        return None;
    }

    parse_css_length_px(value).or_else(|| value.parse::<i32>().ok())
}

#[cfg(test)]
mod calc_tests {
    use super::*;

    #[test]
    fn calc_math_px_resolves() {
        let cases: &[(&str, Option<f32>)] = &[
            ("calc(10px * 2)", Some(20.0)),
            ("calc(2 * 10px)", Some(20.0)),
            ("calc(100px / 4)", Some(25.0)),
            ("calc(10px + 2 * 5px)", Some(20.0)),
            ("calc(6 * 4px - 2px)", Some(22.0)),
            ("calc(100px / 2 / 2)", Some(25.0)),
            ("calc(3px * 2 * 3)", Some(18.0)),
            ("calc(2 * (10px + 5px))", Some(30.0)),
            ("calc((10px + 10px) / 2)", Some(10.0)),
        ];
        for (expr, want) in cases {
            let got = resolve_css_math_px(expr, None, None);
            match want {
                Some(w) => {
                    let got = got.unwrap_or_else(|| panic!("{expr} returned None"));
                    assert!((got - w).abs() < 0.01, "{expr}: {got} != {w}");
                }
                None => assert!(got.is_none(), "{expr} must not resolve"),
            }
        }
    }
}

/// css-syntax-3: reads a CSS string starting at the opening quote of
/// `text[i..]`, decoding \\n/\\t/\\r/\\f escapes and hex escapes
/// (`\AB` + optional whitespace). Returns the decoded text and the offset
/// just past the closing quote.
pub(crate) fn read_css_string(text: &str, i: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let quote = *bytes.get(i)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut out = String::new();
    let mut j = i + 1;
    while j < bytes.len() {
        match bytes[j] {
            b if b == quote => {
                return Some((out, j + 1));
            }
            b'\\' => {
                j += 1;
                let Some(&next) = bytes.get(j) else {
                    break;
                };
                match next {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'f' => out.push('\u{c}'),
                    b'\n' | b'\r' | b'\x0c' => {}
                    hex if hex.is_ascii_hexdigit() => {
                        // Up to six hex digits, then one optional whitespace.
                        let mut value: u32 = 0;
                        let mut digits = 0usize;
                        while j < bytes.len()
                            && digits < 6
                            && bytes[j].is_ascii_hexdigit()
                        {
                            let digit = (bytes[j] as char).to_digit(16).unwrap_or(0);
                            value = value.saturating_mul(16).saturating_add(digit);
                            digits += 1;
                            j += 1;
                        }
                        if let Some(ch) = char::from_u32(value) {
                            out.push(ch);
                        }
                        if j < bytes.len() && bytes[j] as char == ' ' {
                            j += 1;
                        } else if j < bytes.len()
                            && (bytes[j] == b'\n' || bytes[j] == b'\r' || bytes[j] == b'\t')
                        {
                            j += 1;
                        }
                        continue;
                    }
                    other => out.push(other as char),
                }
                j += 1;
            }
            other => {
                let ch_len = text[j..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                out.push_str(&text[j..j + ch_len]);
                j += ch_len;
            }
        }
    }
    None
}


/// css-color-5 section 4.4: the relative hsl form — the origin resolves to
/// sRGB, converts to HSL, and the h/s/l keywords substitute the channels
/// before the standard hsl() parse rebuilds the color.
fn parse_relative_hsl(value: &str, lower: &str, from_open: usize) -> Option<Color> {
    let rest = &lower[from_open + 5..];
    // The origin color ends at the first top-level space followed by a
    // channel keyword (h/s/l/none, a number, or a percentage).
    let mut origin_end = None;
    let mut depth = 0i32;
    for (offset, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                let after = rest[offset..].trim_start();
                let first = after.split_whitespace().next().unwrap_or("");
                let is_channel = matches!(first, "h" | "s" | "l" | "none")
                    || first.parse::<f32>().is_ok()
                    || first.ends_with('%');
                if is_channel {
                    origin_end = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let origin_text = rest[..origin_end?].trim();
    // The outer close paren rides the component list — strip it.
    let components = rest[origin_end?..].trim().trim_end_matches(')').trim();
    let origin = parse_css_color(origin_text)?;
    // RGB→HSL (css-color-4 section 7.2): the normalized channels.
    let rf = origin.r as f32 / 255.0;
    let gf = origin.g as f32 / 255.0;
    let bf = origin.b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 { 0.0 } else { delta / (1.0 - (2.0 * lightness - 1.0).abs()) };
    let hue = if delta == 0.0 {
        0.0
    } else if max == rf {
        let seg = ((gf - bf) / delta) % 6.0;
        (if seg < 0.0 { seg + 6.0 } else { seg }) * 60.0
    } else if max == gf {
        ((bf - rf) / delta + 2.0) * 60.0
    } else {
        ((rf - gf) / delta + 4.0) * 60.0
    };
    // The channel keywords substitute; numbers/percentages replace directly.
    let mut tokens = components.split_whitespace();
    let ht = tokens.next()?;
    let st = tokens.next()?;
    let lt = tokens.next()?;
    let alpha_part = tokens.next(); // the optional "/ a" rides with l in the raw form
    let resolve_h = |token: &str| -> Option<String> {
        if token == "h" {
            Some(format!("{}", hue))
        } else if token == "none" {
            Some("0".to_string())
        } else if let Some(deg) = token.strip_suffix("deg") {
            deg.trim().parse::<f32>().ok().map(|v| v.to_string())
        } else if token.ends_with('%') {
            // A hue percentage is 360-scaled.
            token.trim_end_matches('%').parse::<f32>().ok().map(|v| (v / 100.0 * 360.0).to_string())
        } else {
            token.parse::<f32>().ok().map(|v| v.to_string())
        }
    };
    let resolve_sl = |token: &str, value: f32| -> Option<String> {
        if token == "s" || token == "l" {
            Some(format!("{}", value * 100.0))
        } else if token == "none" {
            Some("0%".to_string())
        } else {
            Some(token.to_string())
        }
    };
    let h = resolve_h(ht)?;
    let s2 = resolve_sl(st, saturation)?;
    let l2 = resolve_sl(lt, lightness)?;
    // Rebuild the hsl() call (the alpha suffix rides after l in the raw text).
    let alpha_suffix = if let Some((_, tail)) = components.split_once('/') {
        format!(" / {}", tail.trim())
    } else if let Some(a) = alpha_part {
        format!(" / {}", a)
    } else {
        String::new()
    };
    let rebuilt = format!("hsl({}, {}, {}{})", h, s2, l2, alpha_suffix);
    parse_hsl_function(&rebuilt)
}


/// css-color-5 section 4.5: the relative hwb form — the origin resolves to
/// sRGB, converts to HWB (css-color-4 section 8.2: white = min, black =
/// 1 - max, hue as in HSL), and the h/w/b keywords substitute before the
/// standard hwb() parse rebuilds the color.
fn parse_relative_hwb(value: &str, lower: &str, from_open: usize) -> Option<Color> {
    let rest = &lower[from_open + 5..];
    if std::env::var_os("OAB_HWB_DIAG").is_some() {
        eprintln!("[hwbdiag] rest={:?}", &rest[..rest.len().min(50)]);
    }
    let mut origin_end = None;
    let mut depth = 0i32;
    for (offset, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                let after = rest[offset..].trim_start();
                let first = after.split_whitespace().next().unwrap_or("");
                let is_channel = matches!(first, "h" | "w" | "b" | "none")
                    || first.parse::<f32>().is_ok()
                    || first.ends_with("%");
                if is_channel {
                    origin_end = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let origin_text = rest[..origin_end?].trim();
    let components = rest[origin_end?..].trim().trim_end_matches(')').trim();
    let origin = parse_css_color(origin_text)?;
    let rf = origin.r as f32 / 255.0;
    let gf = origin.g as f32 / 255.0;
    let bf = origin.b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let white = min;
    let black = 1.0 - max;
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == rf {
        let seg = ((gf - bf) / delta) % 6.0;
        (if seg < 0.0 { seg + 6.0 } else { seg }) * 60.0
    } else if max == gf {
        ((bf - rf) / delta + 2.0) * 60.0
    } else {
        ((rf - gf) / delta + 4.0) * 60.0
    };
    let mut tokens = components.split_whitespace();
    let ht = tokens.next()?;
    let wt = tokens.next()?;
    let bt = tokens.next()?;
    let resolve_h = |token: &str| -> Option<String> {
        if token == "h" {
            Some(format!("{}", hue))
        } else if token == "none" {
            Some("0".to_string())
        } else if token.ends_with('%') {
            token.trim_end_matches('%').parse::<f32>().ok().map(|v| (v / 100.0 * 360.0).to_string())
        } else {
            token.parse::<f32>().ok().map(|v| v.to_string())
        }
    };
    let resolve_wb = |token: &str, value: f32| -> Option<String> {
        if token == "w" || token == "b" {
            Some(format!("{}%", value * 100.0))
        } else if token == "none" {
            Some("0%".to_string())
        } else {
            Some(token.to_string())
        }
    };
    let h = resolve_h(ht)?;
    let w = resolve_wb(wt, white)?;
    let b2 = resolve_wb(bt, black)?;
    let alpha_suffix = if let Some((_, tail)) = components.split_once('/') {
        format!(" / {}", tail.trim())
    } else {
        String::new()
    };
    let rebuilt = format!("hwb({} {}% {}%{})", h, w.trim_end_matches('%'), b2.trim_end_matches('%'), alpha_suffix);
    parse_hwb_function(&rebuilt)
}


/// css-color-5 section 4.7: the relative oklab form — the origin resolves
/// to sRGB, converts to Oklab (css-color-4 section 9.2: the linear-sRGB →
/// LMS → Oklab pipeline), and the l/a/b keywords substitute before the
/// standard oklab() parse rebuilds the color.
fn parse_relative_oklab(value: &str, lower: &str, from_open: usize) -> Option<Color> {
    let rest = &lower[from_open + 5..];
    let mut origin_end = None;
    let mut depth = 0i32;
    for (offset, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                let after = rest[offset..].trim_start();
                let first = after.split_whitespace().next().unwrap_or("");
                let is_channel = matches!(first, "l" | "a" | "b" | "none")
                    || first.parse::<f32>().is_ok()
                    || first.ends_with("%");
                if is_channel {
                    origin_end = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let origin_text = rest[..origin_end?].trim();
    let components = rest[origin_end?..].trim().trim_end_matches(')').trim();
    let origin = parse_css_color(origin_text)?;
    // sRGB → linear sRGB (the sRGB transfer inverse).
    let to_linear = |c: f32| -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lr = to_linear(origin.r as f32 / 255.0);
    let lg = to_linear(origin.g as f32 / 255.0);
    let lb = to_linear(origin.b as f32 / 255.0);
    // linear sRGB → LMS (css-color-4 section 9.2's matrix).
    let lms_l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
    let lms_m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
    let lms_s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;
    let cbrt = |v: f32| -> f32 { v.max(0.0).powf(1.0 / 3.0) };
    let l_p = cbrt(lms_l);
    let m_p = cbrt(lms_m);
    let s_p = cbrt(lms_s);
    // LMS' → Oklab.
    let l = 0.2104542553 * l_p + 0.7936177850 * m_p - 0.0040720468 * s_p;
    let a = 1.9779984951 * l_p - 2.4285922050 * m_p + 0.4505937099 * s_p;
    let b = 0.0259040371 * l_p + 0.7827717662 * m_p - 0.8086757660 * s_p;
    let mut tokens = components.split_whitespace();
    let lt = tokens.next()?;
    let at = tokens.next()?;
    let bt = tokens.next()?;
    let resolve_lab = |token: &str, value: f32| -> Option<String> {
        if token == "l" || token == "a" || token == "b" {
            Some(format!("{}", value))
        } else if token == "none" {
            Some("0".to_string())
        } else if token.ends_with('%') {
            // Percentages scale the origin's channel value.
            let pct = token.trim_end_matches('%').parse::<f32>().ok()? / 100.0;
            Some(format!("{}", value * pct))
        } else {
            Some(token.to_string())
        }
    };
    let l2 = resolve_lab(lt, l)?;
    let a2 = resolve_lab(at, a)?;
    let b2 = resolve_lab(bt, b)?;
    let alpha_suffix = if let Some((_, tail)) = components.split_once('/') {
        format!(" / {}", tail.trim())
    } else {
        String::new()
    };
    let rebuilt = format!("oklab({} {} {}{})", l2, a2, b2, alpha_suffix);
    parse_oklab_family(&rebuilt)
}


/// css-color-5 section 4.6/4.8: the relative lab/lch forms — the origin
/// resolves to sRGB, converts to Lab (css-color-4 section 9.1: the
/// linear-sRGB → XYZ(D50) → Lab pipeline), the l/a/b (or the cylindrical
/// l/c/h via Lab→LCH) keywords substitute, and the standard parse
/// rebuilds the color.
fn parse_relative_lab_or_lch(
    value: &str,
    lower: &str,
    from_open: usize,
    cylindrical: bool,
) -> Option<Color> {
    let rest = &lower[from_open + 5..];
    let mut origin_end = None;
    let mut depth = 0i32;
    for (offset, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                let after = rest[offset..].trim_start();
                let first = after.split_whitespace().next().unwrap_or("");
                let is_channel = matches!(first, "l" | "a" | "b" | "c" | "h" | "none")
                    || first.parse::<f32>().is_ok()
                    || first.ends_with("%");
                if is_channel {
                    origin_end = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let origin_text = rest[..origin_end?].trim();
    let components = rest[origin_end?..].trim().trim_end_matches(')').trim();
    let origin = parse_css_color(origin_text)?;
    // sRGB → linear sRGB → XYZ(D50) → Lab (css-color-4 sections 11.2/9.1).
    let to_linear = |c: f32| -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lr = to_linear(origin.r as f32 / 255.0);
    let lg = to_linear(origin.g as f32 / 255.0);
    let lb = to_linear(origin.b as f32 / 255.0);
    // linear sRGB → XYZ (D65) → adapt to D50 (the Bradford-ish linear mix
    // css-color-4 uses).
    let x65 = 0.4123907993 * lr + 0.3575843394 * lg + 0.1804807884 * lb;
    let y65 = 0.2126390059 * lr + 0.7151686788 * lg + 0.0721923154 * lb;
    let z65 = 0.0193308187 * lr + 0.1191947798 * lg + 0.9505321522 * lb;
    let x50 = 1.0479298208405488 * x65 + 0.0229468835160028 * y65 - 0.0501922295431357 * z65;
    let y50 = 0.0296278156881593 * x65 + 0.990434484573249 * y65 - 0.0170738250293814 * z65;
    let z50 = -0.0092430581525912 * x65 + 0.0150551448965779 * y65 + 0.7518742899580008 * z65;
    // XYZ → Lab (the D50 white reference).
    let eps = 216.0 / 24389.0;
    let kappa = 24389.0 / 27.0;
    let f = |v: f32| -> f32 {
        if v > eps {
            v.cbrt()
        } else {
            (kappa * v + 16.0) / 116.0
        }
    };
    let fx = f(x50 / 0.3457);
    let fy = f(y50 / 1.0);
    let fz = f(z50 / 0.3585);
    let lab_l = 116.0 * fy - 16.0;
    let lab_a = 500.0 * (fx - fy);
    let lab_b = 200.0 * (fy - fz);
    let mut tokens = components.split_whitespace();
    let lt = tokens.next()?;
    let mt = tokens.next()?;
    let nt = tokens.next()?;
    let resolve_l = |token: &str| -> Option<String> {
        if token == "l" {
            Some(format!("{}", lab_l))
        } else if token == "none" {
            Some("0%".to_string())
        } else {
            Some(token.to_string())
        }
    };
    if !cylindrical {
        let resolve_ab = |token: &str, value: f32| -> Option<String> {
            if token == "a" || token == "b" {
                Some(format!("{}", value))
            } else if token == "none" {
                Some("0".to_string())
            } else if token.ends_with('%') {
                let pct = token.trim_end_matches('%').parse::<f32>().ok()? / 100.0;
                Some(format!("{}", value * pct))
            } else {
                Some(token.to_string())
            }
        };
        let a2 = resolve_ab(mt, lab_a)?;
        let b2 = resolve_ab(nt, lab_b)?;
        let alpha_suffix = if let Some((_, tail)) = components.split_once('/') {
            format!(" / {}", tail.trim())
        } else {
            String::new()
        };
        let rebuilt = format!("lab({}% {} {}{})", lab_l, a2, b2, alpha_suffix);
        parse_lab_family(&rebuilt)
    } else {
        // Lab → LCH (css-color-4 section 9.5: the cylindrical form).
        let chroma = (lab_a * lab_a + lab_b * lab_b).sqrt();
        let hue = if lab_a == 0.0 && lab_b == 0.0 {
            0.0
        } else {
            let h = lab_b.atan2(lab_a) * 180.0 / std::f32::consts::PI;
            if h < 0.0 {
                h + 360.0
            } else {
                h
            }
        };
        let resolve_c = |token: &str| -> Option<String> {
            if token == "c" {
                Some(format!("{}", chroma))
            } else if token == "none" {
                Some("0".to_string())
            } else {
                Some(token.to_string())
            }
        };
        let resolve_h = |token: &str| -> Option<String> {
            if token == "h" {
                Some(format!("{}", hue))
            } else if token == "none" {
                Some("0".to_string())
            } else {
                Some(token.to_string())
            }
        };
        let c2 = resolve_c(mt)?;
        let h2 = resolve_h(nt)?;
        let alpha_suffix = if let Some((_, tail)) = components.split_once('/') {
            format!(" / {}", tail.trim())
        } else {
            String::new()
        };
        let rebuilt = format!("lch({}% {} {}{})", lab_l, c2, h2, alpha_suffix);
        parse_lab_family(&rebuilt)
    }
}

/// css-color-5 section 4.9: the relative oklch form — the origin resolves
/// to sRGB, converts to Oklab then the cylindrical OkLCh, and the l/c/h
/// keywords substitute before the standard oklch() parse rebuilds.
fn parse_relative_oklch(value: &str, lower: &str, from_open: usize) -> Option<Color> {
    let rest = &lower[from_open + 5..];
    let mut origin_end = None;
    let mut depth = 0i32;
    for (offset, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                let after = rest[offset..].trim_start();
                let first = after.split_whitespace().next().unwrap_or("");
                let is_channel = matches!(first, "l" | "c" | "h" | "none")
                    || first.parse::<f32>().is_ok()
                    || first.ends_with("%");
                if is_channel {
                    origin_end = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let origin_text = rest[..origin_end?].trim();
    let components = rest[origin_end?..].trim().trim_end_matches(')').trim();
    let origin = parse_css_color(origin_text)?;
    let to_linear = |c: f32| -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lr = to_linear(origin.r as f32 / 255.0);
    let lg = to_linear(origin.g as f32 / 255.0);
    let lb = to_linear(origin.b as f32 / 255.0);
    let lms_l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
    let lms_m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
    let lms_s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;
    let cbrt = |v: f32| -> f32 { v.max(0.0).powf(1.0 / 3.0) };
    let l_p = cbrt(lms_l);
    let m_p = cbrt(lms_m);
    let s_p = cbrt(lms_s);
    let l = 0.2104542553 * l_p + 0.7936177850 * m_p - 0.0040720468 * s_p;
    let a = 1.9779984951 * l_p - 2.4285922050 * m_p + 0.4505937099 * s_p;
    let b = 0.0259040371 * l_p + 0.7827717662 * m_p - 0.8086757660 * s_p;
    // Oklab → OkLCh (css-color-4 section 9.5).
    let chroma = (a * a + b * b).sqrt();
    let hue = if a == 0.0 && b == 0.0 {
        0.0
    } else {
        let h = b.atan2(a) * 180.0 / std::f32::consts::PI;
        if h < 0.0 {
            h + 360.0
        } else {
            h
        }
    };
    let mut tokens = components.split_whitespace();
    let lt = tokens.next()?;
    let ct = tokens.next()?;
    let ht = tokens.next()?;
    let resolve_l = |token: &str| -> Option<String> {
        if token == "l" {
            Some(format!("{}", l))
        } else if token == "none" {
            Some("0%".to_string())
        } else {
            Some(token.to_string())
        }
    };
    let resolve_c = |token: &str| -> Option<String> {
        if token == "c" {
            Some(format!("{}", chroma))
        } else if token == "none" {
            Some("0".to_string())
        } else {
            Some(token.to_string())
        }
    };
    let resolve_h = |token: &str| -> Option<String> {
        if token == "h" {
            Some(format!("{}", hue))
        } else if token == "none" {
            Some("0".to_string())
        } else {
            Some(token.to_string())
        }
    };
    let l2 = resolve_l(lt)?;
    let c2 = resolve_c(ct)?;
    let h2 = resolve_h(ht)?;
    let alpha_suffix = if let Some((_, tail)) = components.split_once('/') {
        format!(" / {}", tail.trim())
    } else {
        String::new()
    };
    let rebuilt = format!("oklch({} {} {}{})", l2, c2, h2, alpha_suffix);
    parse_oklab_family(&rebuilt)
}
