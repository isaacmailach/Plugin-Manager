mod plugins;

use eframe::egui;
use egui_extras::{Column, TableBuilder};
use plugins::{Plugin, PluginFormat, PluginList, PluginScan, PluginState, SortColumn, SortOrder};
use std::path::PathBuf;

const VST3_PATH: &str = r"C:\Program Files\Common Files\VST3_TEST";

struct AppState {
    plugin_list: PluginList,
    query: String,
    error: Option<AppError>,
}
enum AppError {
    Io(std::io::Error),
}

impl AppState {
    fn new(plugin_list: PluginList) -> Self {
        Self {
            plugin_list,
            query: String::new(),
            error: None,
        }
    }
}

impl eframe::App for AppState {
    // The `update` function is called repeatedly, once per frame.
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut update_counts = false;
        let mut update_sorts = false;
        egui::TopBottomPanel::top("header")
            .min_height(32.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label("Search:");
                    // This directly modifies our search_query string
                    ui.text_edit_singleline(&mut self.query);

                    if ui.button("x").clicked() {
                        self.query.clear();
                    }
                });
            });
        egui::TopBottomPanel::bottom("footer")
            .min_height(32.0)
            .resizable(false)
            .show(ctx, |ui| {
                // ui.add_space(4.0); // Visual padding
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.button("Rescan Plugins").clicked() {
                        self.plugin_list.clear();
                        self.plugin_list.scan();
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
                .column(Column::auto().at_least(100.0))
                .column(Column::auto().at_least(100.0))
                .column(Column::remainder());
            table
                .header(24.0, |mut header| {
                    header.col(|ui| {
                        ui.centered_and_justified(|ui| {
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
                                update_sorts = true;
                            }
                        });
                    });
                    header.col(|ui| {
                        ui.centered_and_justified(|ui| {
                            let selected = match self.plugin_list.sort {
                                SortColumn::Format(_) => true,
                                _ => false,
                            };
                            if ui.selectable_label(selected, "Format").clicked() {
                                self.plugin_list.sort = match self.plugin_list.sort {
                                    SortColumn::Format(SortOrder::Ascending) => {
                                        SortColumn::Format(SortOrder::Descending)
                                    }
                                    _ => SortColumn::Format(SortOrder::Ascending),
                                };
                                update_sorts = true;
                            }
                        });
                    });
                    header.col(|ui| {
                        ui.centered_and_justified(|ui| {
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
                                update_sorts = true;
                            }
                        });
                    });
                    header.col(|ui| {
                        ui.centered_and_justified(|ui| {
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
                                update_sorts = true;
                            }
                        });
                    });
                    header.col(|ui| {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label("Path");
                        });
                    });
                })
                .body(|mut body| {
                    let mut list = self.plugin_list.list(self.query.as_str());
                    body.rows(24.0, list.len(), |mut row| {
                        let plugin = &mut list[row.index()];
                        row.set_selected(plugin.staged);
                        row.col(|ui| {
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.label(&plugin.name);
                                },
                            );
                        });
                        row.col(|ui| {
                            ui.centered_and_justified(|ui| {
                                ui.label(match &plugin.plugin_format {
                                    PluginFormat::VST3 => "VST3",
                                    _ => "",
                                });
                            });
                        });
                        row.col(|ui| {
                            ui.centered_and_justified(|ui| match &plugin.state {
                                PluginState::Enabled => {
                                    ui.colored_label(egui::Color32::GREEN, "Enabled");
                                }
                                PluginState::Disabled => {
                                    ui.colored_label(egui::Color32::RED, "Disabled");
                                }
                            });
                        });
                        row.col(|ui| {
                            ui.centered_and_justified(|ui| {
                                if ui.checkbox(&mut plugin.staged, "").changed() {
                                    update_counts = true;
                                    update_sorts = true;
                                }
                            });
                        });
                        row.col(|ui| {
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(plugin.path.to_string_lossy())
                                            .wrap_mode(egui::TextWrapMode::Truncate),
                                    );
                                },
                            );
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
    let plugin_scan = vec![PluginScan {
        format: PluginFormat::VST3,
        path: PathBuf::from(VST3_PATH),
        extension: ".vst3".to_string(),
    }];

    let plugin_list = PluginList::new(plugin_scan);

    let ui_options = eframe::NativeOptions::default();

    eframe::run_native(
        "Plugin Manager",
        ui_options,
        Box::new(|_cc| Ok(Box::new(AppState::new(plugin_list)))),
    )
}
