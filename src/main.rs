use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::{
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

const VST3_PATH: &str = r"C:\Program Files\Common Files\VST3_TEST";
const VST3_DISABLED_PATH: &str = r"C:\Program Files\Common Files\VST3_TEST_DISABLED";

struct PluginList {
    plugins: Vec<Plugin>,
    enabled: usize,
    staged_disabled: usize,
    disabled: usize,
    staged_enabled: usize,
}

#[derive(Clone, Debug)]
struct Plugin {
    name: String,
    plugin_format: PluginFormat,
    path: PathBuf,
    state: PluginState,
    vendor: Option<String>,
    version: Option<String>,
    categroies: Option<Vec<String>>,
    staged: bool,
}

#[derive(Clone, Debug)]
enum PluginFormat {
    VST3,
    VST2,
    AAX,
    CLAP,
}

#[derive(Debug, Clone, Eq, PartialEq, PartialOrd, Ord)]
enum PluginState {
    Enabled,
    Disabled,
}

enum SortColumn {
    Name(SortOrder),
    Status(SortOrder),
    Staged(SortOrder),
}
enum SortOrder {
    Ascending,
    Descending,
}
struct AppState {
    plugin_list: PluginList,
    sort: SortColumn,
    error: Option<AppError>,
}
enum AppError {
    Io(std::io::Error),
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
        staged: bool,
    ) -> Self {
        Self {
            name,
            plugin_format,
            path,
            state,
            vendor,
            version,
            categroies,
            staged,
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
                let _ = fs::create_dir_all(&disabled_path);
                let new_path =
                    disabled_path.join(current_path.strip_prefix(Path::new(VST3_PATH)).unwrap());
                let _ = fs::create_dir_all(new_path.parent().unwrap());
                let rename = fs::rename(&current_path, &new_path);
                match rename {
                    Ok(()) => {
                        self.path = new_path;
                        self.state = PluginState::Disabled;
                        self.staged = false;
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
                let new_path = enabled_path.join(
                    current_path
                        .strip_prefix(Path::new(VST3_DISABLED_PATH))
                        .unwrap(),
                );
                let _ = fs::create_dir_all(new_path.parent().unwrap());
                let rename = fs::rename(&current_path, &new_path);
                // println!("{:?}", new_path);
                // let rename: Result<(), &str> = Ok(());
                match rename {
                    Ok(()) => {
                        self.path = new_path;
                        self.state = PluginState::Enabled;
                        self.staged = false;
                        Ok(())
                    }
                    Err(error) => Err("This plugin could not be enabled."),
                }
            }
        }
    }
}

impl PluginList {
    fn new(plugins: Vec<Plugin>) -> Self {
        let mut plugin_list = Self {
            plugins,
            enabled: 0,
            staged_disabled: 0,
            disabled: 0,
            staged_enabled: 0,
        };
        plugin_list.update_counts();
        plugin_list
    }
    fn add(&mut self, plugins: Vec<Plugin>) {
        self.plugins.extend(plugins);
        self.update_counts();
    }
    fn update_counts(&mut self) {
        self.enabled = self
            .plugins
            .iter()
            .filter(|&p| matches!(p.state, PluginState::Enabled))
            .count();
        self.staged_disabled = self
            .plugins
            .iter()
            .filter(|&p| matches!(p.state, PluginState::Enabled) && p.staged == true)
            .count();
        self.disabled = self.plugins.len() - self.enabled;
        self.staged_enabled = self
            .plugins
            .iter()
            .filter(|&p| matches!(p.state, PluginState::Disabled) && p.staged == true)
            .count();
    }
    fn sort(&mut self) {
        self.plugins.sort_by(|a, b| a.name.cmp(&b.name));
    }
    fn toggle_states(&mut self) {
        let staged_plugins: Vec<&mut Plugin> = self
            .plugins
            .iter_mut()
            .filter(|plugin| plugin.staged == true)
            .collect();
        for plugin in staged_plugins {
            let _ = match plugin.state {
                PluginState::Enabled => plugin.disable(),
                PluginState::Disabled => plugin.enable(),
            };
        }
        self.update_counts();
    }
}

impl Default for PluginList {
    fn default() -> Self {
        Self {
            plugins: Vec::new(),
            enabled: 0,
            staged_disabled: 0,
            disabled: 0,
            staged_enabled: 0,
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
            staged: false,
        }
    }
}

impl AppState {
    fn new(plugin_list: PluginList) -> Self {
        Self {
            plugin_list,
            sort: SortColumn::Name(SortOrder::Ascending),
            error: None,
        }
    }
}

impl eframe::App for AppState {
    // The `update` function is called repeatedly, once per frame.
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut update_counts = false;
        egui::TopBottomPanel::bottom("footer")
            .resizable(false)
            .show(ctx, |ui| {
                // ui.add_space(4.0); // Visual padding
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} enabled plugins. {} disabled plugins.",
                        self.plugin_list.enabled, self.plugin_list.disabled
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Commit Changes").clicked() {
                            self.plugin_list.toggle_states();
                        }
                        ui.label(format!(
                            "Enable {} plugins. Disable {} plugins.",
                            self.plugin_list.staged_enabled, self.plugin_list.staged_disabled
                        ));
                    });
                })
                // ui.add_space(4.0);
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            let table = TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .column(Column::auto().at_least(200.0))
                .column(Column::auto().at_least(100.0))
                .column(Column::remainder());
            table
                .header(20.0, |mut header| {
                    header.col(|ui| {
                        let selected = match self.sort {
                            SortColumn::Name(_) => true,
                            _ => false,
                        };
                        if ui.selectable_label(selected, "Name").clicked() {
                            match self.sort {
                                SortColumn::Name(SortOrder::Ascending) => {
                                    self.sort = SortColumn::Name(SortOrder::Descending);
                                    self.plugin_list.plugins.sort_by(|a, b| b.name.cmp(&a.name));
                                }
                                _ => {
                                    self.sort = SortColumn::Name(SortOrder::Ascending);
                                    self.plugin_list.plugins.sort_by(|a, b| a.name.cmp(&b.name));
                                }
                            }
                        }
                    });
                    header.col(|ui| {
                        let selected = match self.sort {
                            SortColumn::Status(_) => true,
                            _ => false,
                        };
                        if ui.selectable_label(selected, "Status").clicked() {
                            match self.sort {
                                SortColumn::Status(SortOrder::Ascending) => {
                                    self.sort = SortColumn::Status(SortOrder::Descending);
                                    self.plugin_list
                                        .plugins
                                        .sort_by(|a, b| b.state.cmp(&a.state));
                                }
                                _ => {
                                    self.sort = SortColumn::Status(SortOrder::Ascending);
                                    self.plugin_list
                                        .plugins
                                        .sort_by(|a, b| a.state.cmp(&b.state));
                                }
                            }
                        }
                    });
                    header.col(|ui| {
                        let selected = match self.sort {
                            SortColumn::Staged(_) => true,
                            _ => false,
                        };
                        if ui.selectable_label(selected, "Enable/Disable").clicked() {
                            match self.sort {
                                SortColumn::Staged(SortOrder::Ascending) => {
                                    self.sort = SortColumn::Staged(SortOrder::Descending);
                                    self.plugin_list
                                        .plugins
                                        .sort_by(|a, b| a.staged.cmp(&b.staged));
                                }
                                _ => {
                                    self.sort = SortColumn::Staged(SortOrder::Ascending);
                                    self.plugin_list
                                        .plugins
                                        .sort_by(|a, b| b.staged.cmp(&a.staged));
                                }
                            }
                        }
                    });
                })
                .body(|mut body| {
                    body.rows(18.0, self.plugin_list.plugins.len(), |mut row| {
                        let plugin = &mut self.plugin_list.plugins[row.index()];
                        row.set_selected(plugin.staged);
                        row.col(|ui| {
                            ui.label(&plugin.name);
                        });
                        row.col(|ui| match &plugin.state {
                            PluginState::Enabled => {
                                ui.colored_label(egui::Color32::GREEN, "Enabled");
                            }
                            PluginState::Disabled => {
                                ui.colored_label(egui::Color32::RED, "Disabled");
                            }
                        });
                        row.col(|ui| {
                            if ui.checkbox(&mut plugin.staged, "").changed() {
                                update_counts = true;
                            }
                        });
                    });
                });
            if update_counts {
                self.plugin_list.update_counts();
            }
        });
    }
}

fn main() -> Result<(), eframe::Error> {
    let path = PathBuf::from(VST3_PATH);
    let disabled_path = PathBuf::from(VST3_DISABLED_PATH);

    let mut plugin_list = PluginList::default();
    plugin_list.add(scan_plugins(
        &path,
        &PluginState::Enabled,
        &PluginFormat::VST3,
    ));
    plugin_list.add(scan_plugins(
        &disabled_path,
        &PluginState::Disabled,
        &PluginFormat::VST3,
    ));
    plugin_list.sort();

    let ui_options = eframe::NativeOptions::default();

    eframe::run_native(
        "Plugin Manager",
        ui_options,
        Box::new(|_cc| Ok(Box::new(AppState::new(plugin_list)))),
    )
}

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
                false,
            ));
            if entry.file_type().is_dir() {
                directory_iterator.skip_current_dir();
            } // This is the magic "stop scanning deeper" button
        }
    }
    plugins
}
