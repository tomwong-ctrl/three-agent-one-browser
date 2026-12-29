use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct Args {
    pub target: Option<Target>,
    pub screenshot_path: Option<PathBuf>,
    pub headless: bool,
    pub width_px: Option<i32>,
    pub height_px: Option<i32>,
    pub wait_ms: Option<u64>,
    /// The time lock: the process force-exits after this many seconds
    /// (a watchdog thread) -- hung instances self-clean.
    pub max_runtime_secs: Option<u64>,
    /// The typing test hook: click at (x,y) then type these characters
    /// (the input pipeline's DL-verified drive — the same forward path
    /// the window's message loop uses).
    pub test_click_xy: Option<(i32, i32)>,
    pub test_type_text: Option<String>,
    /// The #fragment from a file target (path.html#anchor) — the initial
    /// scroll target (css-viewport-1 section 6: the fragment scroll).
    pub file_fragment: Option<String>,
}

#[derive(Debug)]
pub enum Target {
    File(PathBuf),
    Url(String),
}

pub fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut parsed = Args::default();

    while let Some(arg) = args.next() {
        if let Some(flag) = arg.to_str() {
            if let Some(value) = flag.strip_prefix("--width=") {
                if parsed.width_px.is_some() {
                    return Err("Duplicate --width flag".to_owned());
                }
                parsed.width_px = Some(parse_dimension_px(value, "--width")?);
                continue;
            }

            if flag == "--width" {
                let value = args
                    .next()
                    .ok_or_else(|| "Missing value for --width".to_owned())?;
                let value = value.to_string_lossy();
                if parsed.width_px.is_some() {
                    return Err("Duplicate --width flag".to_owned());
                }
                parsed.width_px = Some(parse_dimension_px(&value, "--width")?);
                continue;
            }

            if let Some(value) = flag.strip_prefix("--height=") {
                if parsed.height_px.is_some() {
                    return Err("Duplicate --height flag".to_owned());
                }
                parsed.height_px = Some(parse_dimension_px(value, "--height")?);
                continue;
            }

            if flag == "--height" {
                let value = args
                    .next()
                    .ok_or_else(|| "Missing value for --height".to_owned())?;
                let value = value.to_string_lossy();
                if parsed.height_px.is_some() {
                    return Err("Duplicate --height flag".to_owned());
                }
                parsed.height_px = Some(parse_dimension_px(&value, "--height")?);
                continue;
            }

        if let Some(value) = flag.strip_prefix("--max-runtime=") {
            parsed.max_runtime_secs = Some(
                value.parse::<u64>().map_err(|_| "Invalid --max-runtime value".to_owned())?,
            );
            continue;
        }

            if let Some(value) = flag.strip_prefix("--click=") {
                if parsed.test_click_xy.is_some() {
                    return Err("Duplicate --click flag".to_owned());
                }
                let parts: Vec<&str> = value.split(',').collect();
                if parts.len() != 2 {
                    return Err("--click expects x,y".to_owned());
                }
                let x = parts[0].trim().parse::<i32>().map_err(|_| "--click x not a number")?;
                let y = parts[1].trim().parse::<i32>().map_err(|_| "--click y not a number")?;
                parsed.test_click_xy = Some((x, y));
                continue;
            }

            if let Some(value) = flag.strip_prefix("--type=") {
                if parsed.test_type_text.is_some() {
                    return Err("Duplicate --type flag".to_owned());
                }
                parsed.test_type_text = Some(value.to_owned());
                continue;
            }

            if let Some(value) = flag.strip_prefix("--wait-ms=") {
                if parsed.wait_ms.is_some() {
                    return Err("Duplicate --wait-ms flag".to_owned());
                }
                parsed.wait_ms = Some(parse_duration_ms(value, "--wait-ms")?);
                continue;
            }

            if flag == "--wait-ms" {
                let value = args
                    .next()
                    .ok_or_else(|| "Missing value for --wait-ms".to_owned())?;
                let value = value.to_string_lossy();
                if parsed.wait_ms.is_some() {
                    return Err("Duplicate --wait-ms flag".to_owned());
                }
                parsed.wait_ms = Some(parse_duration_ms(&value, "--wait-ms")?);
                continue;
            }

            if let Some(path) = flag.strip_prefix("--screenshot=") {
                if path.is_empty() {
                    return Err("Invalid --screenshot=... value: path is empty".to_owned());
                }
                if parsed.screenshot_path.is_some() {
                    return Err("Duplicate --screenshot flag".to_owned());
                }
                parsed.screenshot_path = Some(PathBuf::from(path));
                continue;
            }

            if flag == "--screenshot" {
                let path = args
                    .next()
                    .ok_or_else(|| "Missing value for --screenshot".to_owned())?;
                if parsed.screenshot_path.is_some() {
                    return Err("Duplicate --screenshot flag".to_owned());
                }
                parsed.screenshot_path = Some(PathBuf::from(path));
                continue;
            }

            if flag == "--headless" {
                if parsed.headless {
                    return Err("Duplicate --headless flag".to_owned());
                }
                parsed.headless = true;
                continue;
            }

            if flag.starts_with('-') {
                return Err(format!("Unknown flag: {flag}"));
            }
        }

        if parsed.target.is_some() {
            return Err("Unexpected extra argument (expected a single HTML file path)".to_owned());
        }

        if let Some(s) = arg.to_str() {
            if s.starts_with("http://") || s.starts_with("https://") {
                // css-viewport-1 section 6: a trailing #fragment on a URL
                // target names the initial scroll anchor (the acid2's
                // test.html#top lands on the face below the intro).
                if let Some(hash) = s.rfind('#') {
                    parsed.target = Some(Target::Url(s[..hash].to_owned()));
                    parsed.file_fragment = Some(s[hash + 1..].to_owned());
                } else {
                    parsed.target = Some(Target::Url(s.to_owned()));
                }
                continue;
            }
            // css-viewport-1 section 6: a trailing #fragment on the file
            // target names the initial scroll anchor.
            if let Some(hash) = s.rfind('#') {
                parsed.target = Some(Target::File(PathBuf::from(&s[..hash])));
                parsed.file_fragment = Some(s[hash + 1..].to_owned());
                continue;
            }
        }
        parsed.target = Some(Target::File(PathBuf::from(arg)));
    }

    Ok(parsed)
}

fn parse_dimension_px(value: &str, flag: &str) -> Result<i32, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("Invalid {flag} value: empty"));
    }
    let px: i32 = value
        .parse()
        .map_err(|_| format!("Invalid {flag} value: expected an integer, got {value:?}"))?;
    if px <= 0 {
        return Err(format!("Invalid {flag} value: must be > 0, got {px}"));
    }
    Ok(px)
}

fn parse_duration_ms(value: &str, flag: &str) -> Result<u64, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("Invalid {flag} value: empty"));
    }
    let ms: u64 = value.parse().map_err(|_| {
        format!("Invalid {flag} value: expected a non-negative integer, got {value:?}")
    })?;
    Ok(ms)
}
