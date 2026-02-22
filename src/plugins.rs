use rayon::prelude::*;
use std::sync::Arc;
use std::{
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub struct PluginList {
    plugins: Vec<Plugin>,
    pub sort: SortColumn,
    pub enabled: usize,
    pub staged_disabled: usize,
    pub disabled: usize,
    pub staged_enabled: usize,
    plugin_scan: Vec<Arc<PluginScan>>,
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub name: String,
    pub plugin_format: PluginFormat,
    path: PathBuf,
    pub state: PluginState,
    vendor: Option<String>,
    version: Option<String>,
    categories: Option<Vec<String>>,
    pub staged: bool,
    scan_source: Arc<PluginScan>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub enum PluginFormat {
    VST3,
    VST2,
    AAX,
    CLAP,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, PartialOrd, Ord)]
pub enum PluginState {
    Enabled,
    Disabled,
}

#[derive(Clone, Debug)]
pub struct PluginScan {
    pub format: PluginFormat,
    pub path: PathBuf,
    pub extension: String,
}

pub enum SortColumn {
    Name(SortOrder),
    Format(SortOrder),
    Status(SortOrder),
    Staged(SortOrder),
}
pub enum SortOrder {
    Ascending,
    Descending,
}

impl Plugin {
    pub fn new(
        name: String,
        plugin_format: PluginFormat,
        path: PathBuf,
        state: PluginState,
        vendor: Option<String>,
        version: Option<String>,
        categories: Option<Vec<String>>,
        staged: bool,
        scan_source: Arc<PluginScan>,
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
            scan_source,
        }
    }
    fn disable(&mut self) -> Result<(), &str> {
        match self.state {
            PluginState::Disabled => Err("This plugin is already disabled."),
            PluginState::Enabled => {
                let current_path = &self.path;
                let enabled_path = &self.scan_source.path;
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
                let new_path = disabled_path.join(current_path.strip_prefix(enabled_path).unwrap());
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
                let enabled_path = &self.scan_source.path;
                let disabled_path = {
                    let mut new_name = enabled_path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    new_name.push_str("_DISABLED");
                    enabled_path.with_file_name(new_name)
                };
                if current_path == enabled_path {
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
    pub fn new(plugin_scan: Vec<PluginScan>) -> Self {
        let arc_plugin_scan: Vec<Arc<PluginScan>> = plugin_scan.into_iter().map(Arc::new).collect();
        let mut plugin_list = Self {
            plugins: Vec::new(),
            sort: SortColumn::Name(SortOrder::Ascending),
            enabled: 0,
            staged_disabled: 0,
            disabled: 0,
            staged_enabled: 0,
            plugin_scan: arc_plugin_scan,
        };
        plugin_list.scan();
        plugin_list
    }
    fn add(&mut self, plugins: Vec<Plugin>) {
        self.plugins.extend(plugins);
        self.update_counts();
        self.sort();
    }
    pub fn update_counts(&mut self) {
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
    pub fn sort(&mut self) {
        match self.sort {
            SortColumn::Name(SortOrder::Ascending) => {
                self.plugins.par_sort_by(|a, b| a.name.cmp(&b.name))
            }
            SortColumn::Name(SortOrder::Descending) => {
                self.plugins.par_sort_by(|a, b| b.name.cmp(&a.name))
            }
            SortColumn::Format(SortOrder::Ascending) => {
                self.plugins.par_sort_by(|a, b| {
                    a.plugin_format
                        .cmp(&b.plugin_format)
                        .then(a.name.cmp(&b.name))
                });
            }
            SortColumn::Format(SortOrder::Descending) => {
                self.plugins.par_sort_by(|a, b| {
                    b.plugin_format
                        .cmp(&a.plugin_format)
                        .then(a.name.cmp(&b.name))
                });
            }
            SortColumn::Status(SortOrder::Ascending) => {
                self.plugins
                    .par_sort_by(|a, b| a.state.cmp(&b.state).then(a.name.cmp(&b.name)));
            }
            SortColumn::Status(SortOrder::Descending) => {
                self.plugins
                    .par_sort_by(|a, b| b.state.cmp(&a.state).then(a.name.cmp(&b.name)));
            }
            SortColumn::Staged(SortOrder::Ascending) => {
                self.plugins
                    .par_sort_by(|a, b| b.staged.cmp(&a.staged).then(a.name.cmp(&b.name)));
            }
            SortColumn::Staged(SortOrder::Descending) => {
                self.plugins
                    .par_sort_by(|a, b| a.staged.cmp(&b.staged).then(a.name.cmp(&b.name)));
            }
        }
    }
    pub fn list(&mut self, query: &str) -> Vec<&mut Plugin> {
        let filter = query.to_lowercase();
        self.plugins
            .iter_mut()
            .filter(|p| {
                // If the query is empty, show everything.
                // Otherwise, check if the name contains the query.
                filter.is_empty() || p.name.to_lowercase().contains(&filter)
            })
            .collect()
    }
    pub fn toggle_states(&mut self) {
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
    pub fn clear(&mut self) {
        self.plugins.clear();
    }
    pub fn scan(&mut self) {
        fn scan_dir(path: &Path, plugin_state: PluginState, scan: Arc<PluginScan>) -> Vec<Plugin> {
            if !path.exists() {
                return todo!();
            }
            let mut plugins: Vec<Plugin> = Vec::new();
            let extension = match scan.format {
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
                        scan.format,
                        plugin_path.to_path_buf(),
                        plugin_state,
                        None,
                        None,
                        None,
                        false,
                        scan.clone(),
                    ));
                    if entry.file_type().is_dir() {
                        directory_iterator.skip_current_dir();
                    } // This is the magic "stop scanning deeper" button
                }
            }
            plugins
        }
        // for scan in self.plugin_scan.clone() {
        //     let path = &scan.path;
        //     self.add(scan_dir(path, &PluginState::Enabled, &scan));
        //     if let Some(folder_name) = path.file_name() {
        //         let mut new_name = folder_name.to_string_lossy().into_owned();
        //         new_name.push_str("_DISABLED");
        //         if path.with_file_name(&new_name).exists() {
        //             self.add(scan_dir(
        //                 &path.with_file_name(new_name),
        //                 &PluginState::Disabled,
        //                 &scan,
        //             ));
        //         }
        //     }
        // }
        let scan_tasks: Vec<(PathBuf, PluginState, Arc<PluginScan>)> = self
            .plugin_scan
            .clone()
            .iter()
            .flat_map(|scan| {
                let path = &scan.path;
                let mut scan_task: Vec<(PathBuf, PluginState, Arc<PluginScan>)> = Vec::new();
                scan_task.push((path.clone(), PluginState::Enabled, scan.clone()));
                if let Some(folder_name) = path.file_name() {
                    let mut new_name = folder_name.to_string_lossy().into_owned();
                    new_name.push_str("_DISABLED");
                    if path.with_file_name(&new_name).exists() {
                        scan_task.push((
                            path.with_file_name(new_name),
                            PluginState::Disabled,
                            scan.clone(),
                        ));
                    }
                }
                scan_task
            })
            .collect();
        let scanned_plugins: Vec<Plugin> = scan_tasks
            .par_iter()
            .flat_map(|(path, plugin_state, scan)| scan_dir(path, *plugin_state, scan.clone()))
            .collect();
        self.add(scanned_plugins);
    }
}
