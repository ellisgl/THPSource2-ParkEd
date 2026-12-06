//! ParkEd viewer + editor: load a `.prk`, render it, edit pieces, save.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use bevy::asset::RenderAssetUsages;
use bevy::input::keyboard::KeyCode;
use bevy::input::mouse::{MouseMotion, MouseWheel};
use bevy::mesh::PrimitiveTopology;
use bevy::picking::mesh_picking::MeshPickingPlugin;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPlugin, EguiPrimaryContextPass};
use clap::Parser;

use parked_core::{
    build_park, gaps_by_piece, layout, BuildReport, ParkPiece, PieceShape, Placement,
};
use parked_data::psx::{PsxLibrary, PsxModel};
use parked_data::PieceTables;
use parked_prk::{Park, CELL_SIZE, LAYER_HEIGHT, NUM_LAYERS};

/// One game-unit maps to `SCENE_SCALE` world units.
const SCENE_SCALE: f32 = 0.01;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "parked-app",
    about = "Load a THPS2 .prk, lay it out, and render + edit every placement."
)]
struct Cli {
    #[arg(long)]
    prk: Option<PathBuf>,
    #[arg(long)]
    exe: Option<PathBuf>,
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let paths = Paths { prk: cli.prk, exe: cli.exe, data_dir: cli.data_dir };

    App::new()
        .insert_resource(paths)
        .insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.12)))
        .init_resource::<Selection>()
        .init_resource::<ReloadRequest>()
        .add_plugins(DefaultPlugins)
        .add_plugins(MeshPickingPlugin)
        .add_plugins(EguiPlugin::default())
        .add_systems(Startup, (setup_persistent, request_initial_load))
        .add_systems(
            Update,
            (
                handle_reload,
                handle_edit_input,
                orbit_camera,
                apply_selection_highlight,
            ),
        )
        .add_systems(EguiPrimaryContextPass, (menu_bar, info_panel))
        .run();
    Ok(())
}

// --- Resources ---------------------------------------------------------------

#[derive(Resource, Default, Clone)]
struct Paths {
    prk: Option<PathBuf>,
    exe: Option<PathBuf>,
    data_dir: Option<PathBuf>,
}

impl Paths {
    fn effective_data_dir(&self) -> Option<PathBuf> {
        self.data_dir
            .clone()
            .or_else(|| self.prk.as_ref().and_then(|p| p.parent().map(PathBuf::from)))
    }
}

/// What the next rebuild should do.
#[derive(Resource, Default, PartialEq, Eq)]
enum ReloadRequest {
    #[default]
    None,
    /// Read everything from disk (first load, or user picked new paths).
    FromDisk,
    /// Re-render from the current [`Editor`] contents.
    FromEditor,
}

/// The full editable park model, derived from a loaded `.prk`.
#[derive(Resource)]
struct Editor {
    base: Park,
    tables: PieceTables,
    shapes: HashMap<u8, PieceShape>,
    library: PsxLibrary,
    pieces: Vec<ParkPiece>,
    dirty: bool,
    source: PathBuf,
    /// Latest build report, for the info panel.
    last_report: Option<BuildReport>,
}

/// Non-fatal UI state when there is no loaded park yet.
#[derive(Resource, Default)]
struct StatusMessage(String);

#[derive(Resource, Default)]
struct Selection {
    current: Option<Entity>,
    /// (entity, its base material handle) — lets us restore the base material.
    previous: Option<(Entity, Handle<StandardMaterial>)>,
    /// After a rebuild entities are gone. Hold the piece key so we can reselect.
    sticky_key: Option<PieceKey>,
    dirty: bool,
}

#[derive(Resource)]
struct HighlightMaterial(Handle<StandardMaterial>);

// --- Components --------------------------------------------------------------

#[derive(Component)]
struct SceneEntity;

#[derive(Component, Clone, Copy, Debug)]
struct PieceInfo {
    /// Index into [`Editor::pieces`] (only for non-floor pieces; `None` for floor).
    editor_index: Option<usize>,
    piece_id: u16,
    x: u32,
    z: u32,
    layer: u32,
    rotation: u8,
    is_floor: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct PieceKey {
    x: i32,
    z: i32,
    layer: i32,
}

#[derive(Component)]
struct OrbitCamera {
    focus: Vec3,
    distance: f32,
    yaw: f32,
    pitch: f32,
}

// --- Startup -----------------------------------------------------------------

fn setup_persistent(mut commands: Commands, mut materials: ResMut<Assets<StandardMaterial>>) {
    let orbit = OrbitCamera { focus: Vec3::ZERO, distance: 50.0, yaw: 0.5, pitch: 0.7 };
    let transform = orbit_transform(&orbit);
    commands.spawn((Camera3d::default(), transform, orbit));

    commands.spawn((
        DirectionalLight { illuminance: 12_000.0, shadows_enabled: true, ..default() },
        Transform::from_xyz(20.0, 40.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.insert_resource(AmbientLight {
        color: Color::WHITE,
        brightness: 180.0,
        ..default()
    });

    let highlight = materials.add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.85, 0.2),
        emissive: LinearRgba::new(0.6, 0.45, 0.0, 1.0),
        perceptual_roughness: 0.4,
        ..default()
    });
    commands.insert_resource(HighlightMaterial(highlight));
    commands.insert_resource(StatusMessage(
        "No park loaded. Use File \u{2192} Open Park to start.".into(),
    ));
}

fn request_initial_load(paths: Res<Paths>, mut reload: ResMut<ReloadRequest>) {
    if paths.prk.is_some() && paths.exe.is_some() {
        *reload = ReloadRequest::FromDisk;
    }
}

// --- Loading from disk -------------------------------------------------------

fn load_editor_from_disk(paths: &Paths) -> anyhow::Result<Editor> {
    let prk_path = paths.prk.as_ref().context("no park (.prk) chosen")?;
    let exe_path = paths.exe.as_ref().context("no THawk2.exe chosen")?;

    let park_bytes =
        std::fs::read(prk_path).with_context(|| format!("reading {}", prk_path.display()))?;
    let park = Park::from_bytes(&park_bytes).context("parsing the .prk")?;
    let tables = PieceTables::from_exe(exe_path).context("loading piece tables")?;

    let data_dir = paths
        .effective_data_dir()
        .context("no data folder (and park file has no parent)")?;
    let library_path = data_dir.join(format!("SKED{}.PSX", park.theme + 1));
    let library = PsxLibrary::from_path(&library_path)
        .with_context(|| format!("reading {}", library_path.display()))?;

    let mut shapes: HashMap<u8, PieceShape> = HashMap::new();
    for (piece_id, model) in library.models.iter().enumerate() {
        if piece_id > u8::MAX as usize {
            break;
        }
        let kind = tables.kind(piece_id as u8, park.theme);
        shapes.insert(piece_id as u8, PieceShape::from_bbox(model.bbox, kind));
    }

    let pieces = extract_pieces_from_park(&park, &tables)?;

    Ok(Editor {
        base: park,
        tables,
        shapes,
        library,
        pieces,
        dirty: false,
        source: prk_path.clone(),
        last_report: None,
    })
}

/// Extract the editor-side piece list from a freshly loaded Park: one
/// `ParkPiece` per non-empty cell slot, with its original transform recorded
/// and any gap ends attached.
fn extract_pieces_from_park(park: &Park, tables: &PieceTables) -> anyhow::Result<Vec<ParkPiece>> {
    let (width, depth) = park.size().context("park size")?;
    let gap_lookup = gaps_by_piece(park);
    let mut out = Vec::new();

    for z in 0..depth {
        for x in 0..width {
            let cell = park.cell(x, z).context("cell lookup")?;
            for k in 0..NUM_LAYERS {
                if (k as u8) >= cell.layers {
                    continue;
                }
                if cell.refs[k] == parked_prk::EMPTY_REF {
                    continue;
                }
                let translated = tables.translate(cell.refs[k], park.theme)?;
                if translated == parked_data::pieces::EMPTY {
                    continue;
                }
                let piece_id = translated as u8;
                let rotation = cell.rotations[k];
                let (xi, zi, ki) = (x as i32, z as i32, k as i32);
                let gap_ends = gap_lookup
                    .get(&(x as u8, z as u8, k as u8))
                    .cloned()
                    .unwrap_or_default();
                let mut piece = ParkPiece::new(piece_id, xi, zi, ki, rotation)
                    .with_label(format!("piece@({x},{z},{k})"))
                    .with_original((xi, zi, ki, rotation));
                if !gap_ends.is_empty() {
                    piece = piece.with_gap_ends(gap_ends);
                }
                out.push(piece);
            }
        }
    }
    Ok(out)
}

// --- Reload driver -----------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn handle_reload(
    mut commands: Commands,
    mut reload: ResMut<ReloadRequest>,
    paths: Res<Paths>,
    mut status: ResMut<StatusMessage>,
    mut selection: ResMut<Selection>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    existing: Query<Entity, With<SceneEntity>>,
    mut camera: Query<(&mut OrbitCamera, &mut Transform)>,
    mut editor: Option<ResMut<Editor>>,
) {
    let request = std::mem::take(&mut *reload);
    match request {
        ReloadRequest::None => (),
        ReloadRequest::FromDisk => match load_editor_from_disk(&paths) {
            Ok(new_editor) => {
                commands.insert_resource(new_editor);
                // The editor won't appear in this frame's queries yet, so defer
                // the actual render to next frame by requesting FromEditor.
                *reload = ReloadRequest::FromEditor;
                status.0 = "Loaded.".into();
            }
            Err(e) => {
                status.0 = format!("load error: {e:#}");
                for e in &existing {
                    commands.entity(e).despawn();
                }
                commands.remove_resource::<Editor>();
            }
        },
        ReloadRequest::FromEditor => {
            let Some(ref mut editor) = editor else {
                return;
            };
            // Despawn the previous park scene.
            for e in &existing {
                commands.entity(e).despawn();
            }
            // Capture the sticky key now so despawn doesn't clear it.
            let sticky = selection.sticky_key;
            *selection = Selection::default();
            selection.sticky_key = sticky;

            let report =
                build_park(&editor.base, &editor.pieces, &editor.tables, &editor.shapes);
            let (placements, build_errors) = match report {
                Ok(report) => {
                    let placements = match layout(&report.park, &editor.tables, &editor.shapes, true) {
                        Ok(p) => p,
                        Err(e) => {
                            status.0 = format!("layout error: {e}");
                            Vec::new()
                        }
                    };
                    let messages = report.errors.clone();
                    editor.last_report = Some(report);
                    (placements, messages)
                }
                Err(e) => {
                    status.0 = format!("build error: {e}");
                    editor.last_report = None;
                    (Vec::new(), Vec::new())
                }
            };

            let dirty_mark = if editor.dirty { " *" } else { "" };
            status.0 = format!(
                "{}{dirty_mark}: {} placements, {} errors",
                editor.source.file_name().unwrap_or_default().to_string_lossy(),
                placements.len(),
                build_errors.len(),
            );

            let reselect = spawn_park_scene(
                &mut commands,
                &mut meshes,
                &mut materials,
                &editor.library,
                &editor.pieces,
                &placements,
                sticky,
            );
            if let Some(entity) = reselect {
                selection.current = Some(entity);
                selection.dirty = true;
            }

            if let Ok((mut orbit, mut transform)) = camera.single_mut() {
                if let Some((focus, span)) = placement_bounds(&placements) {
                    orbit.focus = focus;
                    orbit.distance = span * 1.3;
                    *transform = orbit_transform(&orbit);
                }
            }
        }
    }
}

// --- Scene spawning ----------------------------------------------------------

/// Spawn all pieces + floor. Returns the entity to re-select (matching
/// `sticky`), if found.
fn spawn_park_scene(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    library: &PsxLibrary,
    editor_pieces: &[ParkPiece],
    placements: &[Placement],
    sticky: Option<PieceKey>,
) -> Option<Entity> {
    let cube = meshes.add(Cuboid::new(
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
        LAYER_HEIGHT as f32 * SCENE_SCALE * 0.95,
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
    ));

    let mut piece_meshes: HashMap<u16, Handle<Mesh>> = HashMap::new();
    for (piece_id, model) in library.models.iter().enumerate() {
        if piece_id > u16::MAX as usize {
            break;
        }
        if model.triangles.is_empty() {
            continue;
        }
        piece_meshes.insert(piece_id as u16, meshes.add(build_piece_mesh(model)));
    }

    // Build a fast lookup from (piece_id, x, z, layer, rot) to the editor
    // piece index. The scene's non-floor placements come from exactly those
    // pieces, in the order build_park walked the grid; we match by key rather
    // than relying on ordering.
    let mut editor_by_key: HashMap<(u8, i32, i32, i32), usize> = HashMap::new();
    for (i, p) in editor_pieces.iter().enumerate() {
        editor_by_key.insert((p.piece_id, p.x, p.z, p.layer), i);
    }

    let mut palette: HashMap<u16, Handle<StandardMaterial>> = HashMap::new();
    let floor_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.45, 0.45, 0.48),
        perceptual_roughness: 0.9,
        ..default()
    });

    let mut sticky_hit: Option<Entity> = None;

    for p in placements {
        let editor_index = if p.is_floor {
            None
        } else {
            editor_by_key
                .get(&(p.piece_id as u8, p.x as i32, p.z as i32, p.layer as i32))
                .copied()
        };
        let material = if p.is_floor {
            floor_mat.clone()
        } else {
            palette
                .entry(p.piece_id)
                .or_insert_with(|| {
                    let h = (p.piece_id as u32).wrapping_mul(2654435761) as f32 / u32::MAX as f32;
                    materials.add(StandardMaterial {
                        base_color: Color::hsl(h * 360.0, 0.65, 0.55),
                        perceptual_roughness: 0.6,
                        ..default()
                    })
                })
                .clone()
        };
        let mesh_handle = piece_meshes.get(&p.piece_id).cloned().unwrap_or_else(|| cube.clone());
        let pos = to_world(p.position);
        let entity = commands
            .spawn((
                Mesh3d(mesh_handle),
                MeshMaterial3d(material),
                Transform::from_translation(pos).with_rotation(Quat::from_rotation_y(
                    -(p.rotation as f32) * std::f32::consts::FRAC_PI_2,
                )),
                PieceInfo {
                    editor_index,
                    piece_id: p.piece_id,
                    x: p.x,
                    z: p.z,
                    layer: p.layer,
                    rotation: p.rotation,
                    is_floor: p.is_floor,
                },
                Pickable::default(),
                SceneEntity,
            ))
            .observe(on_pick)
            .id();

        if sticky_hit.is_none() && !p.is_floor {
            if let Some(key) = sticky {
                if p.x as i32 == key.x && p.z as i32 == key.z && p.layer as i32 == key.layer {
                    sticky_hit = Some(entity);
                }
            }
        }
    }
    sticky_hit
}

// --- Geometry helpers --------------------------------------------------------

fn to_world((x, y, z): (i32, i32, i32)) -> Vec3 {
    Vec3::new(x as f32 * SCENE_SCALE, -(y as f32) * SCENE_SCALE, z as f32 * SCENE_SCALE)
}

fn build_piece_mesh(model: &PsxModel) -> Mesh {
    let positions: Vec<[f32; 3]> = model
        .vertices
        .iter()
        .map(|v| {
            [
                v[0] as f32 * SCENE_SCALE,
                -(v[1] as f32) * SCENE_SCALE,
                v[2] as f32 * SCENE_SCALE,
            ]
        })
        .collect();
    let mut flat_positions: Vec<[f32; 3]> = Vec::with_capacity(model.triangles.len() * 3);
    for tri in &model.triangles {
        flat_positions.push(positions[tri[0] as usize]);
        flat_positions.push(positions[tri[2] as usize]);
        flat_positions.push(positions[tri[1] as usize]);
    }
    let uvs: Vec<[f32; 2]> = vec![[0.0, 0.0]; flat_positions.len()];
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, flat_positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_computed_flat_normals()
}

fn placement_bounds(placements: &[Placement]) -> Option<(Vec3, f32)> {
    let mut iter = placements.iter();
    let first = to_world(iter.next()?.position);
    let (mut min, mut max) = (first, first);
    for p in iter {
        let v = to_world(p.position);
        min = min.min(v);
        max = max.max(v);
    }
    let centre = (min + max) * 0.5;
    let size = max - min;
    let span = size.x.max(size.y).max(size.z).max(1.0);
    Some((centre, span))
}

fn orbit_transform(c: &OrbitCamera) -> Transform {
    let eye = c.focus
        + Vec3::new(
            c.distance * c.pitch.cos() * c.yaw.sin(),
            c.distance * c.pitch.sin(),
            c.distance * c.pitch.cos() * c.yaw.cos(),
        );
    Transform::from_translation(eye).looking_at(c.focus, Vec3::Y)
}

// --- Systems -----------------------------------------------------------------

fn orbit_camera(
    buttons: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    mut q: Query<(&mut OrbitCamera, &mut Transform)>,
) {
    let Ok((mut orbit, mut transform)) = q.single_mut() else {
        return;
    };
    let mut changed = false;
    if buttons.pressed(MouseButton::Right) || buttons.pressed(MouseButton::Middle) {
        for ev in motion.read() {
            orbit.yaw -= ev.delta.x * 0.005;
            orbit.pitch = (orbit.pitch + ev.delta.y * 0.005).clamp(-1.4, 1.4);
            changed = true;
        }
    } else {
        motion.clear();
    }
    for ev in wheel.read() {
        orbit.distance = (orbit.distance * (1.0 - ev.y * 0.1)).clamp(1.0, 2_000.0);
        changed = true;
    }
    if changed {
        *transform = orbit_transform(&orbit);
    }
}

fn on_pick(event: On<Pointer<Click>>, mut selection: ResMut<Selection>) {
    selection.current = Some(event.event().entity);
    selection.dirty = true;
}

fn apply_selection_highlight(
    mut selection: ResMut<Selection>,
    highlight: Res<HighlightMaterial>,
    mut q_mat: Query<&mut MeshMaterial3d<StandardMaterial>>,
    q_info: Query<&PieceInfo>,
) {
    if !selection.dirty {
        return;
    }
    selection.dirty = false;

    if let Some((prev_entity, prev_handle)) = selection.previous.take() {
        if let Ok(mut mat) = q_mat.get_mut(prev_entity) {
            mat.0 = prev_handle;
        }
    }
    if let Some(entity) = selection.current {
        if let Ok(mut mat) = q_mat.get_mut(entity) {
            let original = mat.0.clone();
            selection.previous = Some((entity, original));
            mat.0 = highlight.0.clone();
        }
        if let Ok(info) = q_info.get(entity) {
            if !info.is_floor {
                selection.sticky_key = Some(PieceKey {
                    x: info.x as i32,
                    z: info.z as i32,
                    layer: info.layer as i32,
                });
            }
        }
    }
}

/// Keyboard edit actions on the selected piece.
fn handle_edit_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut editor: Option<ResMut<Editor>>,
    mut selection: ResMut<Selection>,
    mut reload: ResMut<ReloadRequest>,
    q_info: Query<&PieceInfo>,
) {
    let Some(ref mut editor) = editor else { return };
    let Some(entity) = selection.current else { return };
    let Ok(info) = q_info.get(entity) else { return };
    let Some(index) = info.editor_index else { return };
    if index >= editor.pieces.len() {
        return;
    }

    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let piece = &mut editor.pieces[index];
    let mut changed = false;

    if keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::KeyX) {
        editor.pieces.remove(index);
        editor.dirty = true;
        selection.sticky_key = None;
        selection.current = None;
        *reload = ReloadRequest::FromEditor;
        return;
    }

    if keys.just_pressed(KeyCode::KeyR) {
        piece.rotation = if shift {
            (piece.rotation + 3) & 3
        } else {
            (piece.rotation + 1) & 3
        };
        changed = true;
    }

    let mut dx = 0i32;
    let mut dz = 0i32;
    let mut dy = 0i32;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        dx -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        dx += 1;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        dz -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        dz += 1;
    }
    if keys.just_pressed(KeyCode::KeyE) || keys.just_pressed(KeyCode::PageUp) {
        dy += 1;
    }
    if keys.just_pressed(KeyCode::KeyQ) || keys.just_pressed(KeyCode::PageDown) {
        dy -= 1;
    }
    if dx != 0 || dz != 0 || dy != 0 {
        piece.x += dx;
        piece.z += dz;
        piece.layer += dy;
        selection.sticky_key = Some(PieceKey { x: piece.x, z: piece.z, layer: piece.layer });
        changed = true;
    }

    if changed {
        editor.dirty = true;
        *reload = ReloadRequest::FromEditor;
    }
}

// --- UI ----------------------------------------------------------------------

fn menu_bar(
    mut contexts: EguiContexts,
    mut paths: ResMut<Paths>,
    mut reload: ResMut<ReloadRequest>,
    mut editor: Option<ResMut<Editor>>,
    mut status: ResMut<StatusMessage>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::TopBottomPanel::top("menu").show(ctx, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open Park (.prk)...").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("THPS2 Custom Park", &["prk", "PRK"])
                        .pick_file()
                    {
                        paths.prk = Some(p);
                        *reload = ReloadRequest::FromDisk;
                    }
                    ui.close();
                }
                if ui.button("Set THawk2.exe...").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Executable", &["exe", "EXE"])
                        .pick_file()
                    {
                        paths.exe = Some(p);
                        *reload = ReloadRequest::FromDisk;
                    }
                    ui.close();
                }
                if ui.button("Set Data Folder...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        paths.data_dir = Some(p);
                        *reload = ReloadRequest::FromDisk;
                    }
                    ui.close();
                }
                ui.separator();
                let can_reload = paths.prk.is_some() && paths.exe.is_some();
                if ui
                    .add_enabled(can_reload, egui::Button::new("Reload"))
                    .clicked()
                {
                    *reload = ReloadRequest::FromDisk;
                    ui.close();
                }
                let can_save = editor.is_some();
                if ui
                    .add_enabled(can_save, egui::Button::new("Save"))
                    .clicked()
                {
                    if let Some(ref mut editor) = editor {
                        match save_editor(editor) {
                            Ok(()) => {
                                status.0 =
                                    format!("Saved {}", editor.source.display());
                            }
                            Err(e) => status.0 = format!("save error: {e:#}"),
                        }
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(can_save, egui::Button::new("Save As..."))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("THPS2 Custom Park", &["prk", "PRK"])
                        .save_file()
                    {
                        if let Some(ref mut editor) = editor {
                            editor.source = path;
                            match save_editor(editor) {
                                Ok(()) => {
                                    status.0 =
                                        format!("Saved {}", editor.source.display());
                                }
                                Err(e) => status.0 = format!("save error: {e:#}"),
                            }
                        }
                    }
                    ui.close();
                }
            });
        });
    });
}

fn save_editor(editor: &mut Editor) -> anyhow::Result<()> {
    let report = build_park(&editor.base, &editor.pieces, &editor.tables, &editor.shapes)
        .context("rebuilding park")?;
    if !report.errors.is_empty() {
        anyhow::bail!("cannot save: {} error(s): {}", report.errors.len(), report.errors.join("; "));
    }
    let bytes = report.park.to_bytes().context("serialising park")?;
    std::fs::write(&editor.source, &bytes)
        .with_context(|| format!("writing {}", editor.source.display()))?;
    editor.base = report.park.clone();
    editor.last_report = Some(report);
    editor.dirty = false;
    Ok(())
}

fn info_panel(
    mut contexts: EguiContexts,
    paths: Res<Paths>,
    status: Res<StatusMessage>,
    editor: Option<Res<Editor>>,
    selection: Res<Selection>,
    q: Query<&PieceInfo>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::SidePanel::left("info")
        .default_width(280.0)
        .show(ctx, |ui| {
            ui.heading("ParkEd");
            ui.separator();
            if let Some(editor) = editor.as_deref() {
                ui.label(format!(
                    "Park: {}{}",
                    editor
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    if editor.dirty { " *" } else { "" }
                ));
                let n = parked_prk::THEME_NAMES
                    .get(editor.base.theme as usize)
                    .copied()
                    .unwrap_or("?");
                ui.label(format!("Theme: {n} ({})", editor.base.theme));
                if let Ok((w, d)) = editor.base.size() {
                    ui.label(format!("Grid: {w} x {d}"));
                }
                ui.label(format!("Pieces: {}", editor.pieces.len()));
                if let Some(report) = &editor.last_report {
                    if !report.errors.is_empty() {
                        ui.separator();
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            format!("{} build error(s):", report.errors.len()),
                        );
                        for e in &report.errors {
                            ui.label(format!("  {e}"));
                        }
                    }
                    if !report.warnings.is_empty() {
                        ui.separator();
                        ui.colored_label(
                            egui::Color32::YELLOW,
                            format!("{} warning(s):", report.warnings.len()),
                        );
                        for w in &report.warnings {
                            ui.label(format!("  {w}"));
                        }
                    }
                }
            } else {
                ui.label("No park loaded.");
            }
            ui.separator();
            ui.label(&status.0);
            ui.separator();
            ui.collapsing("Paths", |ui| {
                ui.label(format!(
                    "Park: {}",
                    paths
                        .prk
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "\u{2014}".into())
                ));
                ui.label(format!(
                    "Exe:  {}",
                    paths
                        .exe
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "\u{2014}".into())
                ));
                ui.label(format!(
                    "Data: {}",
                    paths
                        .effective_data_dir()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "\u{2014}".into())
                ));
            });
            ui.separator();
            ui.label(
                "Left-click: select\nRight-drag: orbit\nScroll: zoom\n\
                 R / Shift+R: rotate\nArrows: move XZ\nQ/E (or PgUp/PgDn): layer\nDelete or X: remove",
            );
            ui.separator();
            ui.heading("Selection");
            match selection.current.and_then(|e| q.get(e).ok()) {
                Some(info) => {
                    let kind = if info.is_floor { "floor (generated)" } else { "piece" };
                    ui.label(format!("Kind: {kind}"));
                    ui.label(format!("Piece id: {} (0x{:02x})", info.piece_id, info.piece_id));
                    ui.label(format!("Cell: ({}, {})", info.x, info.z));
                    ui.label(format!("Layer: {}", info.layer));
                    ui.label(format!("Rotation: {} quarter turn(s)", info.rotation));
                }
                None => {
                    ui.label("Nothing selected");
                }
            }
        });
}
