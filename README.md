# Plugin Manager

See, search, enable, disable and repair your audio plugins on Windows, Mac and Linux.
Windows is the main target. The Mac and Linux versions haven't been tried on a real studio computer yet.

<!-- Slint's royalty-free license asks for this badge here, or for its AboutSlint widget in the app. -->
<a href="https://slint.dev"><img src="packaging/made-with-slint.png" alt="Made with Slint" width="106"></a>

| Format | Windows | Mac | Linux |
|---|---|---|---|
| VST3 | ✓ | ✓ | ✓ |
| CLAP | ✓ | ✓ | ✓ |
| LV2 | ✓ | ✓ | ✓ |
| AAX | ✓ | ✓ | |
| Audio Units | | ✓ | |

VST2 won't be supported. You choose which formats to scan the first time the app starts, and can change it in Settings.

## What it does

- **Lists your plugins** with manufacturer, category, version and VST version, where the plugin gives them.
  It all comes from the plugin files, so there's nothing to fill in.
- **Enables and disables plugins** one at a time or in groups (Ctrl+click, Shift+click or Ctrl+A), by moving them to a folder such as `VST3_DISABLED` beside the real one. AAX uses Pro Tools' own `Plug-Ins (Unused)` folder.
- **Finds and removes duplicates**, such as when an installer restores a plugin you disabled. You choose which copy to keep, for one plugin, the selected ones or all of them, and the other moves to the Recycle Bin.
- **Exports the list** as a spreadsheet file (CSV), with whatever search and filters are on.
- **Finds and repairs locked plugins** (Windows): ones that only work for the account that installed them.
- **Shows what needs attention** on one Issues page: locked plugins, folders with the wrong permissions, and duplicates.
- **Undoes** any of its changes from the History page. (On a Mac, a removed copy has to be dragged back from the Trash.)

It reads plugin files but **never loads them**, so it can't trigger iLok or other licence pop-ups.
It runs as a normal user, and asks for approval or a password only when a change needs it.

## Where plugin details come from

For each detail, the first source that has it wins. They run from the format's own standard to the least certain:

1. The format's own description: `moduleinfo.json` for VST3, the `.ttl` files for LV2, `Info.plist` for Audio Units, and the table inside a CLAP plugin
2. The Windows details you see under Properties > Details
3. Another information file in the plugin's folder, if it refers to the plugin by its file name
4. The digital signature (manufacturer only)
5. Text inside the plugin file (name, category, version and VST version)
6. The folder it's in, if another plugin names the same manufacturer (manufacturer only)
7. The copyright notice in the file's details (manufacturer only)

Nothing here is specific to a manufacturer, and anything not found is left blank.

## Get it

Download it from the [Releases page](../../releases/latest). On Windows, `Setup.exe` installs the app and
`Portable.exe` runs without installing. The app isn't signed, so Windows and Mac may warn you the first time.
The Mac version needs Apple Silicon.

Newer test versions are on the [Actions page](../../actions), under *Artifacts* in each run.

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
| `crates/core/src/format.rs` | The formats and their folders on each system |
| `crates/core/src/metadata.rs` | Reading plugin details without loading plugins |
| `crates/core/src/clap.rs`, `lv2.rs` | The same for the formats with their own kind of description |
| `crates/core/src/ops.rs` | The only changes the app can make to your files, and how each is reversed |
| `crates/core/src/perms/rules.rs` | How it decides whether permissions are faulty |
| `crates/core/src/elevate.rs` | The administrator step |
| `crates/app/ui` | How the interface looks ([Slint](https://slint.dev) files) |
| `crates/app/src` | Connects the interface to the core |

Settings, undo history and saved permissions are in `%LOCALAPPDATA%\Plugin Manager\data` on Windows.

## Next

- Update checks, if enough makers turn out to publish version numbers the app can read

## License

[MIT](LICENSE). The open source projects it's built with are listed in
[third-party-licenses.html](packaging/third-party-licenses.html). The interface uses [Slint](https://slint.dev).
