# three-agent-one-browser

An experimental, minimal web browser built in Rust. It combines HTML parsing,
CSS layout and rendering, JavaScript execution, and network loading in a native
window. This project is an extension of
[`embedding-shapes/one-agent-one-browser`](https://github.com/embedding-shapes/one-agent-one-browser)
and is developed primarily with open-source models.

> **Experimental:** the JavaScript engine's x64 emitter currently limits the
> supported platform to Windows x64. The source remains closed until the engine
> reaches a satisfactory quality bar.

## Features

- Native HTML and CSS rendering
- JavaScript execution and a JavaScript-to-browser bridge
- HTTP and HTTPS page loading
- Windowed and headless rendering
- PNG screenshots with configurable viewport size
- Cross-platform rendering tests for layout and browser behavior

## Build

Requirements:

- Windows x64
- A stable Rust toolchain
- `make`

Build the release binary:

```powershell
make build
```

The output is `target/release/one-agent-one-browser.exe`.

## Usage

Open the default Hello World page:

```powershell
target\release\one-agent-one-browser.exe
```

Open a local HTML file or an HTTPS/HTTP URL:

```powershell
target\release\one-agent-one-browser.exe page.html
target\release\one-agent-one-browser.exe https://example.com
```

Render headlessly and save a PNG screenshot:

```powershell
target\release\one-agent-one-browser.exe page.html --headless ^
  --width=1280 --height=960 --wait-ms=100 ^
  --screenshot=page.png
```

## Testing

Run the test suite:

```powershell
make test
```

Rendering baselines are stored in `tests/cases/`. The main test suite covers
layout, CSS behavior, JavaScript/browser integration, and resource loading.

## Screenshots

### ACID2

<img width="317" height="341" alt="image" src="https://github.com/user-attachments/assets/c75fa56c-9daa-400a-9304-28c26ef8c5ec" />


### WebGPU

<img width="954" height="573" alt="WebGPU test" src="https://github.com/user-attachments/assets/01bdb850-aef0-4b94-ab67-c5337a266c75" />

### Flappy Bird

<img width="1274" height="954" alt="Flappy Bird test" src="https://github.com/user-attachments/assets/d7f539e4-487e-4e87-bee1-533c6f053a56" />

