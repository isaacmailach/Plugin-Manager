# Plugin Manager

See, search, enable, disable and repair your audio plugins on Windows, Mac and Linux.
Windows is the main target. The Mac and Linux versions are in beta: they haven't been tried on a real studio computer yet.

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
- **Enables and disables plugins** one at a time or in groups (Ctrl+click, Shift+click, Shift with the arrow keys, or Ctrl+A), by moving them to a folder such as `VST3_DISABLED` beside the real one. AAX uses Pro Tools' own `Plug-Ins (Unused)` folder.
- **Finds and removes duplicates**, such as when an installer restores a plugin you disabled, or when one is installed both for all accounts and for yours. You choose which copy to keep, for one plugin, the selected ones or all of them, and the other moves to the Recycle Bin.
- **Exports the list** as a spreadsheet file (CSV), with whatever search and filters are on.
- **Finds and repairs locked plugins** (Windows): ones that only work for the account that installed them.
- **Shows what needs attention** on one Issues page: locked plugins, folders with the wrong permissions, and duplicates.
- **Offers its own updates** with an "Update available" button. On Windows it downloads and opens the new installer. The portable, Mac and Linux versions open the download page instead.
- **Undoes** any of its changes from the History page. (On a Mac, a removed copy has to be dragged back from the Trash.)

Links to folders elsewhere, such as on another drive, are followed. Plugins you disable there move to a folder beside the one the link leads to.

It reads plugin files but **never loads them**, so it can't trigger iLok or other licence pop-ups.
It only goes online to ask GitHub for its newest version, when it starts and once a day, and to download an update you choose.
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

On Windows, you can install it with [winget](https://learn.microsoft.com/windows/package-manager/winget/):

```
winget install IsaacMailach.PluginManager
```

Or download it from the [Releases page](../../releases/latest). On Windows, `Setup.exe` installs the app and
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
| `crates/core/src/instance.rs` | Keeping the app to one open window |
| `crates/core/src/elevate.rs` | The administrator step |
| `crates/core/src/update.rs` | Finding, checking and opening an update of the app |
| `crates/app/ui` | How the interface looks ([Slint](https://slint.dev) files) |
| `crates/app/src` | Connects the interface to the core |

Settings, undo history and saved permissions are in `%LOCALAPPDATA%\Plugin Manager\data` on Windows.

## How updates work

The app asks GitHub for the latest release, which is never a draft or pre-release. It's an update if it's called
v1.2.3, is newer than the app, and has `Plugin-Manager-1.2.3-Windows-Setup.exe` and its `.sig` attached.

The installer runs as administrator, so the app only opens one that's signed for that version. The signature is
an Ed25519 one, made by `packaging/sign.sh` in the release job, and isn't Windows code signing. The private key is the
repository secret `UPDATE_SIGNING_KEY`, and the public key is in `crates/core/src/update.rs`.

Installed apps depend on the address of the releases, the file names, the signed text and the pair of keys, so these
can't change. If the private key is lost, make a new pair as `packaging/sign.sh` says. The next version then has to be
installed by hand.

## Next

- Update checks, if enough makers turn out to publish version numbers the app can read

## License

[MIT](LICENSE). The open source projects it's built with are listed in
[third-party-licenses.html](packaging/third-party-licenses.html). The interface uses [Slint](https://slint.dev).
