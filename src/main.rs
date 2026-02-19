use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::{
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

const VST3_PATH: &str = r"C:\Program Files\Common Files\VST3_TEST";

struct PluginList {
    plugins: Vec<Plugin>,
    sort: SortColumn,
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
    categories: Option<Vec<String>>,
    staged: bool,
}

#[derive(Clone, Copy, Debug)]
enum PluginFormat {
    VST3,
    VST2,
    AAX,
    CLAP,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, PartialOrd, Ord)]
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
        categories: Option<Vec<String>>,
        staged: bool,
    ) -> Self {
        Self {
            name,
            plugin_format,
            path,
            state,
            vendor,
            version,
            categories,
            staged,
        }
    }
    fn disable(&mut self) -> Result<(), &str> {
        match self.state {
            PluginState::Disabled => Err("This plugin is already disabled."),
            PluginState::Enabled => {
                let current_path = &self.path;
                let enabled_path = Path::new(VST3_PATH);
                let disabled_path = {
                    let mut new_name = enabled_path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    new_name.push_str("_DISABLED");
                    enabled_path.with_file_name(new_name)
                };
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
                let disabled_path = {
                    let mut new_name = enabled_path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    new_name.push_str("_DISABLED");
                    enabled_path.with_file_name(new_name)
                };
                if current_path == &enabled_path {
                    return Err("This plugin is already enabled.");
                }
                // fs::create_dir_all(&enabled_path);
                let new_path = enabled_path.join(current_path.strip_prefix(disabled_path).unwrap());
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
            sort: SortColumn::Name(SortOrder::Ascending),
            enabled: 0,
            staged_disabled: 0,
            disabled: 0,
            staged_enabled: 0,
        };
        plugin_list.update_counts();
        plugin_list.sort();
        plugin_list
    }
    fn add(&mut self, plugins: Vec<Plugin>) {
        self.plugins.extend(plugins);
        self.update_counts();
        self.sort();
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
        match self.sort {
            SortColumn::Name(SortOrder::Ascending) => {
                self.plugins.sort_by(|a, b| a.name.cmp(&b.name))
            }
            SortColumn::Name(SortOrder::Descending) => {
                self.plugins.sort_by(|a, b| b.name.cmp(&a.name))
            }
            SortColumn::Status(SortOrder::Ascending) => {
                self.plugins.sort_by(|a, b| a.name.cmp(&b.name));
                self.plugins.sort_by(|a, b| a.state.cmp(&b.state));
            }
            SortColumn::Status(SortOrder::Descending) => {
                self.plugins.sort_by(|a, b| a.name.cmp(&b.name));
                self.plugins.sort_by(|a, b| b.state.cmp(&a.state));
            }
            SortColumn::Staged(SortOrder::Ascending) => {
                self.plugins.sort_by(|a, b| a.name.cmp(&b.name));
                self.plugins.sort_by(|a, b| b.staged.cmp(&a.staged));
            }
            SortColumn::Staged(SortOrder::Descending) => {
                self.plugins.sort_by(|a, b| a.name.cmp(&b.name));
                self.plugins.sort_by(|a, b| a.staged.cmp(&b.staged));
            }
        }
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
        self.sort();
    }
    fn clear(&mut self) {
        self.plugins.clear();
    }
    fn scan(&mut self, path: &PathBuf, plugin_format: &PluginFormat) {
        if !path.exists() {
            return todo!();
        }
        fn scan_dir(
            path: &PathBuf,
            plugin_state: &PluginState,
            plugin_format: &PluginFormat,
        ) -> Vec<Plugin> {
            let mut plugins: Vec<Plugin> = Vec::new();
            let extension = match plugin_format {
                PluginFormat::VST3 => ".vst3",
                _ => "",
            };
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
                        *plugin_format,
                        plugin_path.to_path_buf(),
                        *plugin_state,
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
        self.add(scan_dir(path, &PluginState::Enabled, plugin_format));
        if let Some(folder_name) = path.file_name() {
            let mut new_name = folder_name.to_string_lossy().into_owned();
            new_name.push_str("_DISABLED");
            if path.with_file_name(&new_name).exists() {
                self.add(scan_dir(
                    &path.with_file_name(new_name),
                    &PluginState::Disabled,
                    plugin_format,
                ));
            }
        }
    }
}

impl Default for PluginList {
    fn default() -> Self {
        Self {
            plugins: Vec::new(),
            sort: SortColumn::Name(SortOrder::Ascending),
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
            categories: None,
            staged: false,
        }
    }
}

impl AppState {
    fn new(plugin_list: PluginList) -> Self {
        Self {
            plugin_list,
            error: None,
        }
    }
}

impl eframe::App for AppState {
    // The `update` function is called repeatedly, once per frame.
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut update_counts = false;
        let mut update_sorts = false;
        egui::TopBottomPanel::bottom("footer")
            .resizable(false)
            .show(ctx, |ui| {
                // ui.add_space(4.0); // Visual padding
                ui.horizontal(|ui| {
                    if ui.button("Rescan Plugins").clicked() {
                        self.plugin_list.clear();
                        self.plugin_list
                            .scan(&PathBuf::from(VST3_PATH), &PluginFormat::VST3);
                    }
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
                        let selected = match self.plugin_list.sort {
                            SortColumn::Name(_) => true,
                            _ => false,
                        };
                        if ui.selectable_label(selected, "Name").clicked() {
                            self.plugin_list.sort = match self.plugin_list.sort {
                                SortColumn::Name(SortOrder::Ascending) => {
                                    SortColumn::Name(SortOrder::Descending)
                                }
                                _ => SortColumn::Name(SortOrder::Ascending),
                            };
                            self.plugin_list.sort();
                        }
                    });
                    header.col(|ui| {
                        let selected = match self.plugin_list.sort {
                            SortColumn::Status(_) => true,
                            _ => false,
                        };
                        if ui.selectable_label(selected, "Status").clicked() {
                            self.plugin_list.sort = match self.plugin_list.sort {
                                SortColumn::Status(SortOrder::Ascending) => {
                                    SortColumn::Status(SortOrder::Descending)
                                }
                                _ => SortColumn::Status(SortOrder::Ascending),
                            };
                            self.plugin_list.sort();
                        }
                    });
                    header.col(|ui| {
                        let selected = match self.plugin_list.sort {
                            SortColumn::Staged(_) => true,
                            _ => false,
                        };
                        if ui.selectable_label(selected, "Enable/Disable").clicked() {
                            self.plugin_list.sort = match self.plugin_list.sort {
                                SortColumn::Staged(SortOrder::Ascending) => {
                                    SortColumn::Staged(SortOrder::Descending)
                                }
                                _ => SortColumn::Staged(SortOrder::Ascending),
                            };
                            self.plugin_list.sort();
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
                                update_sorts = true;
                            }
                        });
                    });
                });
            if update_counts {
                self.plugin_list.update_counts();
            }
            if update_sorts {
                self.plugin_list.sort();
            }
        });
    }
}

fn main() -> Result<(), eframe::Error> {
    let path = PathBuf::from(VST3_PATH);

    let mut plugin_list = PluginList::default();
    plugin_list.scan(&path, &PluginFormat::VST3);

    let ui_options = eframe::NativeOptions::default();

    eframe::run_native(
        "Plugin Manager",
        ui_options,
        Box::new(|_cc| Ok(Box::new(AppState::new(plugin_list)))),
    )
}
