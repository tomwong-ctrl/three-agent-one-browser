use one_agent_one_browser::app::App;
use one_agent_one_browser::{browser, cli, platform};

/// The JS engine's recursive parser needs a large stack; run the whole app
/// on a dedicated thread with the same configuration as js_core_test.
const JS_ENGINE_STACK_SIZE: usize = 64 * 1024 * 1024;

fn main() {
    let handle = std::thread::Builder::new()
        .stack_size(JS_ENGINE_STACK_SIZE)
        .spawn(run_main)
        .expect("Failed to spawn the main thread");
    handle.join().unwrap();
}

fn run_main() {
    /// The CLI viewport when both dimensions were given: page scripts read
    /// window.innerWidth/innerHeight while the document loads, so the size
    /// must reach the app before its first tick.
    fn cli_viewport(args: &cli::Args) -> Option<one_agent_one_browser::render::Viewport> {
        match (args.width_px, args.height_px) {
            (Some(width_px), Some(height_px)) => Some(one_agent_one_browser::render::Viewport {
                width_px,
                height_px,
            }),
            _ => None,
        }
    }
    let args = match cli::parse_args(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(2);
        }
    };

    // The time lock: --max-runtime=SECONDS -- a watchdog thread force-exits
    // the process (the hung instances self-clean; the zombie prevention).
    if let Some(max_secs) = args.max_runtime_secs {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(max_secs));
            eprintln!("[time-lock] max runtime reached; exiting");
            std::process::exit(0);
        });
    }

    let app = match args.target {
        Some(cli::Target::File(ref path)) => {
            browser::BrowserApp::from_file_with_viewport(path, cli_viewport(&args))
        }
        Some(cli::Target::Url(ref url)) => browser::BrowserApp::from_url(url),
        None => browser::BrowserApp::from_html("Hello World", "<p>Hello World</p>"),
    };

    let mut app = match app {
        Ok(app) => app,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };

    app.set_wait_ms(args.wait_ms.unwrap_or(0));
    // css-viewport-1 section 6: a file target's #fragment scrolls to the anchor
    // once the first render has built the element rects (the pre-run ticks
    // have no painter, so the layout only materialises in the run loop).
    app.set_pending_fragment(args.file_fragment.clone());
    // The typing test hook: drive the same input path the window loop uses
    // (the click focuses; the per-char key_down fires the value pipeline).
    if args.test_click_xy.is_some() || args.test_type_text.is_some() {
        // A first tick builds the layout (the click hit-testing needs rects).
        // The viewport must MATCH the app's actual viewport: the hover
        // hit-test compares cached.viewport == viewport, and a mismatched
        // default silently disabled :hover in the click-hook path.
        let vp = cli_viewport(&args).unwrap_or_else(|| app.current_viewport());
        let _ = app.tick();
        let _ = app.tick();
        if let Some((x, y)) = args.test_click_xy {
            let _ = app.mouse_move(x, y, vp);
            let _ = app.mouse_down(x, y, vp);
            let _ = app.mouse_up(x, y, vp);
            // Warp the OS cursor: the window loop's mouse messages then
            // carry the hooked position, keeping :hover alive across the
            // run (the platform's real mouse messages would otherwise
            // reset the pointer to wherever the cursor physically is).
            if args.screenshot_path.is_some() {
                platform::set_cursor_pos(x, y);
            }
        }
        if let Some(text) = &args.test_type_text {
            for ch in text.chars() {
                let _ = app.key_down(&ch.to_string(), "");
                let _ = app.key_up(&ch.to_string(), "");
            }
        }
    }
    // The viewport is known here (the CLI or the default), long before the
    // first tick: seed the app so page scripts see real innerWidth/innerHeight.
    if let (Some(w), Some(h)) = (args.width_px, args.height_px) {
        app.set_viewport(one_agent_one_browser::render::Viewport {
            width_px: w,
            height_px: h,
        });
    }

    let title = app.title().to_owned();
    let options = platform::WindowOptions {
        screenshot_path: args.screenshot_path,
        headless: args.headless,
        initial_width_px: args.width_px,
        initial_height_px: args.height_px,
    };
    eprintln!("[timing] pre-run_window host-build-NET1");
    if let Err(err) = platform::run_window(&title, options, &mut app) {
        eprintln!("{err}");
        std::process::exit(1);
    }
    eprintln!("[timing] post-run_window (app drop next)");
    // The screenshot path is complete: skip the remaining drops and the
    // DLL/engine static teardown, which for large parsed scripts costs
    // tens of seconds of 100% CPU after the window is already gone.
    std::process::exit(0);
}
