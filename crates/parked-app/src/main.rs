//! ParkEd viewer: load a `.prk`, piece tables and model geometry, run the
//! editor model's `layout`, and render each placement.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use bevy::asset::RenderAssetUsages;
use bevy::input::mouse::{MouseMotion, MouseWheel};
use bevy::mesh::PrimitiveTopology;
use bevy::picking::mesh_picking::MeshPickingPlugin;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPlugin, EguiPrimaryContextPass};
use clap::Parser;

use parked_core::{layout, PieceShape, Placement};
use parked_data::psx::{PsxLibrary, PsxModel};
use parked_data::PieceTables;
use parked_prk::{Park, CELL_SIZE, LAYER_HEIGHT};

/// One game-unit maps to `SCENE_SCALE` world units.
const SCENE_SCALE: f32 = 0.01;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "parked-app",
    about = "Load a THPS2 .prk, lay it out, and render every placement."
)]
struct Cli {
    /// Path to a `.prk` custom park.
    #[arg(long)]
    prk: Option<PathBuf>,

    /// Path to the retail `THawk2.exe`.
    #[arg(long)]
    exe: Option<PathBuf>,

    /// Folder with `SKED<n>.PSX`. Defaults to the folder of `--prk`.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let paths = Paths {
        prk: cli.prk,
        exe: cli.exe,
        data_dir: cli.data_dir,
    };

    App::new()
        .insert_resource(paths)
        .insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.12)))
        .init_resource::<Selection>()
        .init_resource::<LoadState>()
        .init_resource::<ReloadFlag>()
        .add_plugins(DefaultPlugins)
        .add_plugins(MeshPickingPlugin)
        .add_plugins(EguiPlugin::default())
        .add_systems(Startup, (setup_persistent, request_initial_reload))
        .add_systems(
            Update,
            (reload_if_requested, orbit_camera, apply_selection_highlight),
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

/// Current park + placements, or a load error message to surface in the UI.
#[derive(Resource, Default)]
struct LoadState {
    message: String,
    placements: Vec<Placement>,
    library: Option<PsxLibrary>,
    park_name: Option<String>,
    park_size: Option<(u32, u32)>,
    theme: Option<u32>,
}

#[derive(Resource, Default)]
struct ReloadFlag {
    pending: bool,
}

#[derive(Resource, Default)]
struct Selection {
    current: Option<Entity>,
    /// (entity, its base material handle) — lets us restore the base material
    /// when the selection moves off the entity.
    previous: Option<(Entity, Handle<StandardMaterial>)>,
    dirty: bool,
}

#[derive(Resource)]
struct HighlightMaterial(Handle<StandardMaterial>);

// --- Components --------------------------------------------------------------

#[derive(Component)]
struct SceneEntity;

#[derive(Component, Clone, Copy, Debug)]
struct PieceInfo {
    piece_id: u16,
    x: u32,
    z: u32,
    layer: u32,
    rotation: u8,
    is_floor: bool,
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
    // Camera, lights and the highlight material persist across park reloads —
    // the camera because egui's renderer needs one on the window, and the
    // lights because they don't depend on park contents.
    let orbit = OrbitCamera {
        focus: Vec3::ZERO,
        distance: 50.0,
        yaw: 0.5,
        pitch: 0.7,
    };
    let transform = orbit_transform(&orbit);
    commands.spawn((Camera3d::default(), transform, orbit));

    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.0,
            shadows_enabled: true,
            ..default()
        },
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
}

fn request_initial_reload(paths: Res<Paths>, mut reload: ResMut<ReloadFlag>) {
    if paths.prk.is_some() && paths.exe.is_some() {
        reload.pending = true;
    }
}

// --- Loading -----------------------------------------------------------------

fn try_load(paths: &Paths) -> anyhow::Result<LoadState> {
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

    let placements = layout(&park, &tables, &shapes, true).context("running park layout")?;
    let size = park.size().ok();

    Ok(LoadState {
        message: format!(
            "{} placements loaded ({} pieces / {} floor)",
            placements.len(),
            placements.iter().filter(|p| !p.is_floor).count(),
            placements.iter().filter(|p| p.is_floor).count(),
        ),
        park_name: Some(prk_path.file_name().unwrap_or_default().to_string_lossy().into()),
        park_size: size,
        theme: Some(park.theme),
        placements,
        library: Some(library),
    })
}

#[allow(clippy::too_many_arguments)]
fn reload_if_requested(
    mut commands: Commands,
    mut reload: ResMut<ReloadFlag>,
    paths: Res<Paths>,
    mut state: ResMut<LoadState>,
    mut selection: ResMut<Selection>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    existing: Query<Entity, With<SceneEntity>>,
    mut camera: Query<(&mut OrbitCamera, &mut Transform)>,
) {
    if !reload.pending {
        return;
    }
    reload.pending = false;

    *selection = Selection::default();
    for e in &existing {
        commands.entity(e).despawn();
    }

    *state = match try_load(&paths) {
        Ok(s) => s,
        Err(e) => LoadState {
            message: format!("load error: {e:#}"),
            ..Default::default()
        },
    };

    spawn_park_scene(&mut commands, &mut meshes, &mut materials, &state);

    // Reframe the persistent camera on the new park.
    if let Ok((mut orbit, mut transform)) = camera.single_mut() {
        if let Some((focus, span)) = placement_bounds(&state.placements) {
            orbit.focus = focus;
            orbit.distance = span * 1.3;
            *transform = orbit_transform(&orbit);
        }
    }
}

fn spawn_park_scene(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    state: &LoadState,
) {
    let cube = meshes.add(Cuboid::new(
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
        LAYER_HEIGHT as f32 * SCENE_SCALE * 0.95,
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
    ));

    let mut piece_meshes: HashMap<u16, Handle<Mesh>> = HashMap::new();
    if let Some(library) = &state.library {
        for (piece_id, model) in library.models.iter().enumerate() {
            if piece_id > u16::MAX as usize {
                break;
            }
            if model.triangles.is_empty() {
                continue;
            }
            let mesh = build_piece_mesh(model);
            piece_meshes.insert(piece_id as u16, meshes.add(mesh));
        }
    }

    let mut palette: HashMap<u16, Handle<StandardMaterial>> = HashMap::new();
    let floor_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.45, 0.45, 0.48),
        perceptual_roughness: 0.9,
        ..default()
    });

    for p in &state.placements {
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
        commands
            .spawn((
                Mesh3d(mesh_handle),
                MeshMaterial3d(material),
                Transform::from_translation(pos).with_rotation(Quat::from_rotation_y(
                    -(p.rotation as f32) * std::f32::consts::FRAC_PI_2,
                )),
                PieceInfo {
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
            .observe(on_pick);
    }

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
    mut q: Query<&mut MeshMaterial3d<StandardMaterial>>,
) {
    if !selection.dirty {
        return;
    }
    selection.dirty = false;

    if let Some((prev_entity, prev_handle)) = selection.previous.take() {
        if let Ok(mut mat) = q.get_mut(prev_entity) {
            mat.0 = prev_handle;
        }
    }
    if let Some(entity) = selection.current {
        if let Ok(mut mat) = q.get_mut(entity) {
            let original = mat.0.clone();
            selection.previous = Some((entity, original));
            mat.0 = highlight.0.clone();
        }
    }
}

// --- UI ----------------------------------------------------------------------

fn menu_bar(
    mut contexts: EguiContexts,
    mut paths: ResMut<Paths>,
    mut reload: ResMut<ReloadFlag>,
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
                        reload.pending = true;
                    }
                    ui.close();
                }
                if ui.button("Set THawk2.exe...").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Executable", &["exe", "EXE"])
                        .pick_file()
                    {
                        paths.exe = Some(p);
                        reload.pending = true;
                    }
                    ui.close();
                }
                if ui.button("Set Data Folder...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        paths.data_dir = Some(p);
                        reload.pending = true;
                    }
                    ui.close();
                }
                ui.separator();
                let can_reload = paths.prk.is_some() && paths.exe.is_some();
                if ui.add_enabled(can_reload, egui::Button::new("Reload")).clicked() {
                    reload.pending = true;
                    ui.close();
                }
            });
        });
    });
}

fn info_panel(
    mut contexts: EguiContexts,
    state: Res<LoadState>,
    paths: Res<Paths>,
    selection: Res<Selection>,
    q: Query<&PieceInfo>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::SidePanel::left("info")
        .default_width(260.0)
        .show(ctx, |ui| {
            ui.heading("ParkEd");
            ui.separator();
            if let Some(name) = &state.park_name {
                ui.label(format!("Park: {name}"));
            } else {
                ui.label("No park loaded.");
                ui.label("Use File → Open Park to start.");
            }
            if let Some(theme) = state.theme {
                let n = parked_prk::THEME_NAMES
                    .get(theme as usize)
                    .copied()
                    .unwrap_or("?");
                ui.label(format!("Theme: {n} ({theme})"));
            }
            if let Some((w, d)) = state.park_size {
                ui.label(format!("Grid: {w} x {d}"));
            }
            ui.separator();
            ui.label(&state.message);
            ui.separator();
            ui.collapsing("Paths", |ui| {
                ui.label(format!(
                    "Park: {}",
                    paths.prk.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "—".into())
                ));
                ui.label(format!(
                    "Exe:  {}",
                    paths.exe.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "—".into())
                ));
                ui.label(format!(
                    "Data: {}",
                    paths
                        .effective_data_dir()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "—".into())
                ));
            });
            ui.separator();
            ui.label("Left-click: select\nRight-drag: orbit\nScroll: zoom");
            ui.separator();
            ui.heading("Selection");
            match selection.current.and_then(|e| q.get(e).ok()) {
                Some(info) => {
                    let kind = if info.is_floor { "floor" } else { "piece" };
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
