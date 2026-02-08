use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::{fs, path::PathBuf};
use walkdir::WalkDir;

const VST3_PATH: &str = r"C:\Program Files\Common Files\VST3_TEST";
const VST3_DISABLED_PATH: &str = r"C:\Program Files\Common Files\VST3_TEST_DISABLED";

#[derive(Debug)]
struct Plugin {
    name: String,
    plugin_format: PluginFormat,
    path: PathBuf,
    state: PluginState,
    vendor: Option<String>,
    version: Option<String>,
    categroies: Option<Vec<String>>,
}

impl Plugin {
    fn new(
        name: String,
        plugin_format: PluginFormat,
        path: PathBuf,
        state: PluginState,
        vendor: Option<String>,
        version: Option<String>,
        categroies: Option<Vec<String>>,
    ) -> Self {
        Self {
            name,
            plugin_format,
            path,
            state,
            vendor,
            version,
            categroies,
        }
    }
    fn disable(&mut self) -> Result<(), &str> {
        match self.state {
            PluginState::Disabled => Err("This plugin is already disabled."),
            PluginState::Enabled => {
                let current_path = &self.path;
                let disabled_path = PathBuf::from(VST3_DISABLED_PATH);
                if current_path == &disabled_path {
                    return Err("This plugin is already disabled.");
                }
                fs::create_dir_all(&disabled_path);
                let new_path = disabled_path.join(current_path.file_name().unwrap());
                let rename = fs::rename(&current_path, &new_path);
                // println!("{:?}", new_path);
                // let rename: Result<(), &str> = Ok(());
                match rename {
                    Ok(()) => {
                        self.path = new_path;
                        self.state = PluginState::Disabled;
                        Ok(())
                    }
                    Err(error) => Err("This plugin could not be disabled."),
                }
            }
        }
    }
    fn enable(&mut self) -> Result<(), &str> {
        match self.state {
            PluginState::Enabled => Err("This plugin is already enabled."),
            PluginState::Disabled => {
                let current_path = &self.path;
                let enabled_path = PathBuf::from(VST3_PATH);
                if current_path == &enabled_path {
                    return Err("This plugin is already enabled.");
                }
                // fs::create_dir_all(&enabled_path);
                let new_path = enabled_path.join(current_path.file_name().unwrap());
                let rename = fs::rename(&current_path, &new_path);
                // println!("{:?}", new_path);
                // let rename: Result<(), &str> = Ok(());
                match rename {
                    Ok(()) => {
                        self.path = new_path;
                        self.state = PluginState::Enabled;
                        Ok(())
                    }
                    Err(error) => Err("This plugin could not be enabled."),
                }
            }
        }
    }
}

impl Default for Plugin {
    fn default() -> Self {
        Self {
            name: String::new(),
            plugin_format: PluginFormat::VST3,
            path: PathBuf::new(),
            state: PluginState::Enabled,
            vendor: None,
            version: None,
            categroies: None,
        }
    }
}

#[derive(Clone, Debug)]
enum PluginFormat {
    VST3,
    VST2,
    AAX,
    CLAP,
}

#[derive(Debug, Clone)]
enum PluginState {
    Enabled,
    Disabled,
}

fn main() {
    let path = PathBuf::from(VST3_PATH);
    let disabled_path = PathBuf::from(VST3_DISABLED_PATH);

    let mut plugin_list: Vec<Plugin> = Vec::new();
    plugin_list.append(&mut scan_plugins(
        &path,
        &PluginState::Enabled,
        &PluginFormat::VST3,
    ));
    plugin_list.append(&mut scan_plugins(
        &disabled_path,
        &PluginState::Disabled,
        &PluginFormat::VST3,
    ));

    println!("{:?}", plugin_list);
    // for plugin in plugin_list {
    //     println!("{}", plugin.name);
    // }
    // plugin_list[0].disable();
    // plugin_list.sort();

    // count_plugins(VST3_PATH, "vst3");
    // count_plugins(VST3_ARCHIVE_PATH, "vst3");

    fn scan_plugins(
        path: &PathBuf,
        plugin_state: &PluginState,
        plugin_format: &PluginFormat,
    ) -> Vec<Plugin> {
        let mut plugins: Vec<Plugin> = Vec::new();
        let extension = match plugin_format {
            PluginFormat::VST3 => ".vst3",
            _ => "",
        };
        // if let Ok(entries) = fs::read_dir(path) {
        //     for entry in entries.flatten() {
        //         // .flatten() ignores errors in the iterator.
        //         let plugin_path = entry.path();
        //         if plugin_path.extension().and_then(|s| s.to_str()) == Some(extension) {
        //             plugins.push(Plugin::new(
        //                 plugin_path
        //                     .file_stem()
        //                     .unwrap()
        //                     .to_string_lossy()
        //                     .into_owned(),
        //                 plugin_format.clone(),
        //                 plugin_path,
        //                 plugin_state.clone(),
        //                 None,
        //                 None,
        //                 None,
        //             ))
        //         } else if plugin_path.is_dir() {
        //             // Scan sub-directories for plugins.
        //             scan_plugins(&plugin_path, &plugin_state, &plugin_format);
        //         }
        //     }
        // }
        // IMPLEMENT IN WALKDIR - Switch to .filter_entry()
        let mut directory_iterator = WalkDir::new(path).into_iter();

        loop {
            let entry = match directory_iterator.next() {
                None => break,
                Some(Ok(e)) => e,
                Some(Err(_)) => continue,
            };
            let plugin_path = entry.path();
            // FUNCTION TO CHECK EXTENSION
            if entry
                .file_name()
                .to_str()
                .unwrap_or("")
                .ends_with(extension)
            {
                // println!("Plugin Found: {}", entry.path().display());
                plugins.push(Plugin::new(
                    plugin_path
                        .file_stem()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    plugin_format.clone(),
                    plugin_path.to_path_buf(),
                    plugin_state.clone(),
                    None,
                    None,
                    None,
                ));
                if entry.file_type().is_dir() {
                    directory_iterator.skip_current_dir();
                } // This is the magic "stop scanning deeper" button
            }
        }
        plugins
    }
}
