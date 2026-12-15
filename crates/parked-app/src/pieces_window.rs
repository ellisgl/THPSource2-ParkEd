//! The Custom Pieces window: the THPSource2 mod whose pieces the editor
//! uses, and the pieces in it, made from Blender models (`.glb`).
//!
//! Every change is saved to the mod at once: the project file
//! (`ParkEd/pieces.ini`) and the files the game reads (`Data/...`, see
//! [`parked_import::project`]). The editor then reads its pieces again.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};
use parked_core::{KIND_NO_FLOOR, KIND_NO_GAP, KIND_NO_HIDING, KIND_SOLID, KIND_SUNKEN};
use parked_data::PieceTables;
use parked_import::project::{build_mod, built_files, find_file, game_name, Project, PROJECT_FILE};

use super::{Paths, ReloadRequest, StatusMessage};

#[derive(Resource, Default)]
pub struct PiecesWindow {
    pub open: bool,
    /// The project of the mod in [`Paths::mod_dir`], read when the window
    /// shows a mod it hasn't read.
    project: Option<Project>,
    /// The project as last saved, to tell edits from clicks and to go back to.
    saved: Option<Project>,
    loaded_for: Option<PathBuf>,
    /// What the last change had to say (import warnings and the like).
    notes: Vec<String>,
    /// Why the last change failed.
    error: Option<String>,
}

/// The kind bits a piece can have, with what each does.
const KIND_BITS: [(u8, &str, &str); 5] = [
    (KIND_SOLID, "Solid", "Takes every layer it spans, as the risers and blocks do"),
    (KIND_NO_FLOOR, "No floor under it", "The park's floor isn't drawn under it on its layer"),
    (KIND_SUNKEN, "Sunken", "Above ground level it has no floor under it, as the quarter pipes and kickers"),
    (KIND_NO_HIDING, "Never hidden", "Its sides are never hidden by a neighbour's"),
    (KIND_NO_GAP, "No gap ends", "A gap can't start or end on it"),
];

/// Where THPSource2 keeps mods, from where THawk2.exe is
/// (`<game>/Data/Game/THawk2.exe`, mods in `<game>/Mods`).
fn mods_folder(paths: &Paths) -> Option<PathBuf> {
    let game = paths.exe.as_ref()?.parent()?.parent()?.parent()?;
    let mods = game.join("Mods");
    mods.is_dir().then_some(mods)
}

/// A change to the project, from the window.
enum Change {
    /// Pick a mod folder.
    ChooseMod,
    /// Stop using a mod.
    NoMod,
    /// Add (or copy again) a `.glb`.
    AddFile(PathBuf),
    RemoveSource(String),
    /// Anything else: the project as edited.
    Edited,
}

pub fn pieces_window(
    mut contexts: EguiContexts,
    mut window: ResMut<PiecesWindow>,
    mut paths: ResMut<Paths>,
    mut reload: ResMut<ReloadRequest>,
    mut status: ResMut<StatusMessage>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    if !window.open {
        return;
    }
    if window.loaded_for != paths.mod_dir {
        window.loaded_for = paths.mod_dir.clone();
        window.notes.clear();
        window.error = None;
        window.project = match paths.mod_dir.as_deref().map(|dir| (dir, Project::load(dir))) {
            Some((dir, Ok(_))) if foreign(dir) => {
                window.error = Some(
                    "This mod has piece libraries ParkEd didn't make, and saving here would replace them. \
                     Its pieces are still used; to make your own, choose another (new, empty) folder."
                        .into(),
                );
                None
            }
            Some((_, Ok(project))) => Some(project),
            Some((_, Err(e))) => {
                window.error = Some(format!("{e}"));
                None
            }
            None => None,
        };
        window.saved = window.project.clone();
    }

    let mut open = window.open;
    let mut change = None;
    egui::Window::new("Custom Pieces")
        .open(&mut open)
        .default_width(520.0)
        .resizable(true)
        .show(ctx, |ui| {
            let window = &mut *window;
            ui.label(
                "New pieces for the park editor, made in Blender and exported as .glb. They go in a \
                 THPSource2 mod: turn it on in THPSource2 to build parks with them.",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Mod folder:");
                match &paths.mod_dir {
                    Some(dir) => ui.monospace(dir.display().to_string()),
                    None => ui.weak("none"),
                };
            });
            ui.horizontal(|ui| {
                if ui.button("Choose...").on_hover_text("A folder in THPSource2's Mods folder; a new, empty one starts a mod").clicked() {
                    change = Some(Change::ChooseMod);
                }
                if ui.add_enabled(paths.mod_dir.is_some(), egui::Button::new("Don't use a mod")).clicked() {
                    change = Some(Change::NoMod);
                }
            });
            if let Some(error) = &window.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            for note in &window.notes {
                ui.colored_label(egui::Color32::from_rgb(230, 200, 120), note);
            }
            let Some(project) = window.project.as_mut() else { return };
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Category:").on_hover_text("The heading the pieces go under in the game's park editor");
                let response = ui.add(egui::TextEdit::singleline(&mut project.category).char_limit(31).desired_width(200.0));
                if response.lost_focus() {
                    project.category = game_name(&project.category);
                    change = Some(Change::Edited);
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.strong("Models");
                if ui.button("Add a .glb...").clicked() {
                    if let Some(file) = rfd::FileDialog::new().add_filter("glTF Binary", &["glb", "GLB"]).pick_file() {
                        change = Some(Change::AddFile(file));
                    }
                }
            });
            if project.sources.is_empty() {
                ui.weak("None yet. Each object at the top of a .glb's scene becomes a piece.");
            }
            for source in &project.sources {
                ui.horizontal(|ui| {
                    ui.monospace(&source.file);
                    let from = source.from.clone().filter(|f| f.is_file());
                    let hover = match &source.from {
                        Some(f) => format!("Copy {} again and read its objects", f.display()),
                        None => "Where it came from isn't known".into(),
                    };
                    if ui.add_enabled(from.is_some(), egui::Button::new("Update")).on_hover_text(hover).clicked() {
                        change = from.map(Change::AddFile);
                    }
                    if ui.button("Remove").on_hover_text("Remove its pieces from the mod").clicked() {
                        change = Some(Change::RemoveSource(source.file.clone()));
                    }
                });
            }

            ui.add_space(4.0);
            ui.strong("Pieces");
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                egui::Grid::new("custom pieces").striped(true).num_columns(4).show(ui, |ui| {
                    ui.weak("Name");
                    ui.weak("Kind");
                    ui.weak("Place");
                    ui.weak("From");
                    ui.end_row();
                    for piece in &mut project.pieces {
                        let response = ui.add(egui::TextEdit::singleline(&mut piece.name).char_limit(31).desired_width(160.0));
                        if response.lost_focus() {
                            piece.name = game_name(&piece.name);
                            change = Some(Change::Edited);
                        }
                        ui.menu_button(format!("0x{:02x}", piece.kind), |ui| {
                            for (bit, label, help) in KIND_BITS {
                                let mut on = piece.kind & bit != 0;
                                if ui.checkbox(&mut on, label).on_hover_text(help).changed() {
                                    piece.kind ^= bit;
                                    change = Some(Change::Edited);
                                }
                            }
                        })
                        .response
                        .on_hover_text("How the editor treats the piece: click to change");
                        ui.monospace(format!("0x{:02x}", piece.position))
                            .on_hover_text("Its place in the game's piece list: what a park file keeps");
                        ui.label(format!("{} / {}", piece.source, piece.object));
                        ui.end_row();
                    }
                });
            });
        });
    window.open = open;

    let Some(change) = change else { return };
    if matches!(change, Change::Edited) && window.project == window.saved {
        return;
    }
    match change {
        Change::ChooseMod => {
            let mut dialog = rfd::FileDialog::new();
            if let Some(start) = paths.mod_dir.clone().or_else(|| mods_folder(&paths)) {
                dialog = dialog.set_directory(start);
            }
            if let Some(dir) = dialog.pick_folder() {
                if paths.effective_data_dir().is_some_and(|d| same_folder(&d, &dir)) {
                    window.error = Some("That's the game's data folder; pick a mod's folder".into());
                    return;
                }
                paths.mod_dir = Some(dir);
                *reload = ReloadRequest::Pieces;
            }
            return;
        }
        Change::NoMod => {
            paths.mod_dir = None;
            *reload = ReloadRequest::Pieces;
            return;
        }
        Change::AddFile(_) | Change::RemoveSource(_) | Change::Edited => (),
    }
    let (Some(mod_dir), Some(project)) = (paths.mod_dir.clone(), window.project.as_mut()) else { return };
    let retail = match paths.exe.as_ref().map(PieceTables::from_exe) {
        Some(Ok(t)) => t,
        Some(Err(e)) => {
            window.error = Some(format!("reading THawk2.exe: {e}"));
            return;
        }
        None => {
            window.error = Some("Set THawk2.exe first (File \u{2192} Set THawk2.exe)".into());
            return;
        }
    };
    let Some(data_dir) = paths.effective_data_dir() else {
        window.error = Some("Set the game's data folder first (File \u{2192} Set Data Folder)".into());
        return;
    };
    let mut notes = Vec::new();
    let result = match change {
        Change::AddFile(file) => project.add_file(&mod_dir, &file, &retail).map(|n| notes = n),
        Change::RemoveSource(file) => {
            project.remove_source(&file);
            Ok(())
        }
        _ => Ok(()),
    };
    let result = result.and_then(|()| {
        project.save(&mod_dir)?;
        build_mod(project, &mod_dir, &data_dir, &retail)
    });
    match result {
        Ok(built) => {
            notes.extend(built.warnings);
            window.notes = notes;
            window.error = None;
            window.saved = window.project.clone();
            status.0 = format!("Saved {} custom piece(s) to {}", built.table.pieces.len(), mod_dir.display());
            *reload = ReloadRequest::Pieces;
        }
        Err(e) => {
            // Back to how it was, so the mod still builds.
            if let Some(saved) = window.saved.clone() {
                let _ = saved.save(&mod_dir);
                window.project = Some(saved);
            }
            window.notes = notes;
            window.error = Some(format!("{e}"));
        }
    }
}

/// Whether the mod has files [`build_mod`] would write that ParkEd didn't
/// make (it has no project).
fn foreign(mod_dir: &Path) -> bool {
    if Project::dir(mod_dir).join(PROJECT_FILE).is_file() {
        return false;
    }
    let data = mod_dir.join("Data");
    built_files().iter().any(|name| find_file(&data, name).is_some())
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
