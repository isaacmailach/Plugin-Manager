# Plugin Manager

See, search, enable, disable and repair your VST3 plugins. Windows is the main target.
The code is written to work on Mac and Linux too, but those builds are on hold until the app is more polished.

## What it does

- **Lists your plugins** with manufacturer, category, version and VST version, where the plugin gives them.
  You can fill in the gaps yourself.
- **Enables and disables plugins** in batches, by moving them to a `VST3_DISABLED` folder beside the real one.
- **Finds and repairs locked plugins** (Windows): ones that only work for the account that installed them.
- **Undoes** any of its changes from the History page.

It reads plugin files but **never loads them**, so it can't trigger iLok or other licence pop-ups.
It runs as a normal user, and Windows asks for approval only when a change needs it.

## Try it

Open the latest successful run on the [Actions page](../../actions), then download
**Plugin-Manager-Windows** under *Artifacts*. The app isn't signed, so Windows may warn you the first time.

## Build it

Install [Rust](https://rustup.rs), then:

```
cargo run              # start the app
cargo run -- --demo    # start with made-up plugins, on any system
cargo test             # run the tests
```

On Linux you also need `libfontconfig1-dev` and `libxkbcommon-dev`.

## Where things are

| Path | What's there |
|---|---|
| `crates/core` | Everything the app does, with no interface code |
| `crates/core/src/metadata.rs` | Reading plugin details without loading plugins |
| `crates/core/src/ops.rs` | The only changes the app can make to your files, and how each is reversed |
| `crates/core/src/perms/rules.rs` | How it decides whether permissions are faulty |
| `crates/core/src/elevate.rs` | The administrator step |
| `crates/app/ui` | How the interface looks ([Slint](https://slint.dev) files) |
| `crates/app/src` | Connects the interface to the core |

Settings, edits, undo history and saved permissions are in `%LOCALAPPDATA%\Plugin Manager\data` on Windows.

## Next

1. Update checks from a separate repository of plugin versions, with links to downloads and manufacturer apps
2. Selecting several plugins at once, to enable or disable them together
3. A search box in the manufacturer filter
4. Ctrl+Q to quit
5. Work out makers' file name prefixes (such as `uaudio_`) from the files themselves, instead of a built-in list
6. CLAP, LV2, Audio Units and AAX
7. Installers, and Mac and Linux builds

VST2 won't be supported.
