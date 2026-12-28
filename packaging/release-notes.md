**Which file to download**
- **Windows:** `Setup.exe` installs the app and adds it to the Start menu. `Portable.exe` runs without installing.
- **Mac (Apple Silicon only):** `Mac.zip`
- **Linux (64-bit Intel or AMD):** `Linux.tar.gz`

The app isn't signed, so Windows and Mac may warn you the first time you open it.

**New in this version**
- Reads more details from the plugin files, especially categories for VST3 and CLAP plugins. The first start rescans everything.
- Plugin details can no longer be edited by hand. Anything you typed in before is ignored.

**Fixed in this version**
- The Windows app now starts on PCs that don't have Microsoft's C++ runtime (`VCRUNTIME140.dll`).
- Locked LV2 plugins are no longer missing from the list.

The Mac and Linux versions pass their tests but haven't been tried with real plugins on a studio computer.
