//! Minimal park viewer: load a `.prk`, piece tables and model bboxes, run the
//! editor model's `layout`, and render each placement as a coloured cube.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use bevy::asset::RenderAssetUsages;
use bevy::input::mouse::{MouseMotion, MouseWheel};
use bevy::mesh::{Indices, PrimitiveTopology};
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
    about = "Load a THPS2 .prk, lay it out, and render every piece as a cube."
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

/// Resolved park + placements, or a load error to surface in the UI.
#[derive(Resource, Default)]
struct LoadState {
    message: String,
    placements: Vec<Placement>,
    library: Option<PsxLibrary>,
    park_name: Option<String>,
    park_size: Option<(u32, u32)>,
    theme: Option<u32>,
}

fn try_load(cli: &Cli) -> anyhow::Result<LoadState> {
    let Some(prk_path) = cli.prk.as_ref() else {
        return Ok(LoadState {
            message: "No --prk given; pass --prk, --exe and optionally --data-dir.".into(),
            ..Default::default()
        });
    };
    let Some(exe_path) = cli.exe.as_ref() else {
        anyhow::bail!("--exe is required when --prk is given");
    };

    let park_bytes =
        std::fs::read(prk_path).with_context(|| format!("reading {}", prk_path.display()))?;
    let park = Park::from_bytes(&park_bytes).context("parsing the .prk")?;
    let tables = PieceTables::from_exe(exe_path).context("loading piece tables")?;

    let data_dir = cli
        .data_dir
        .clone()
        .or_else(|| prk_path.parent().map(PathBuf::from))
        .context("no --data-dir and --prk has no parent directory")?;
    let library_path = data_dir.join(format!("SKED{}.PSX", park.theme + 1));
    let library = PsxLibrary::from_path(&library_path)
        .with_context(|| format!("reading {}", library_path.display()))?;

    // Build the shapes map: piece id (model index) -> PieceShape.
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

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::try_init().ok();
    let cli = Cli::parse();
    let state = match try_load(&cli) {
        Ok(s) => s,
        Err(e) => LoadState {
            message: format!("load error: {e:#}"),
            ..Default::default()
        },
    };

    App::new()
        .insert_resource(state)
        .insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.12)))
        .add_plugins(DefaultPlugins)
        .add_plugins(EguiPlugin::default())
        .add_systems(Startup, setup_scene)
        .add_systems(Update, orbit_camera)
        .add_systems(EguiPrimaryContextPass, info_panel)
        .run();
    Ok(())
}

/// Convert game units (y-down) to Bevy world units (y-up).
fn to_world((x, y, z): (i32, i32, i32)) -> Vec3 {
    Vec3::new(x as f32 * SCENE_SCALE, -(y as f32) * SCENE_SCALE, z as f32 * SCENE_SCALE)
}

/// Build a Bevy mesh from a PSX model. Vertices are moved from game units
/// (y-down) to world units (y-up); triangle winding is reversed to
/// compensate for the axis flip. Normals are computed per face (flat).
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
    let mut indices: Vec<u32> = Vec::with_capacity(model.triangles.len() * 3);
    for tri in &model.triangles {
        // Reverse winding to keep front-faces visible after the y flip.
        indices.push(tri[0]);
        indices.push(tri[2]);
        indices.push(tri[1]);
    }
    // Flat normals require per-triangle vertex copies; duplicate on-the-fly.
    let mut flat_positions: Vec<[f32; 3]> = Vec::with_capacity(indices.len());
    for &i in &indices {
        flat_positions.push(positions[i as usize]);
    }
    let uvs: Vec<[f32; 2]> = vec![[0.0, 0.0]; flat_positions.len()];
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, flat_positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U32((0..indices.len() as u32).collect()))
        .with_computed_flat_normals()
}

#[derive(Component)]
struct OrbitCamera {
    focus: Vec3,
    distance: f32,
    yaw: f32,
    pitch: f32,
}

fn setup_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    state: Res<LoadState>,
) {
    let cube = meshes.add(Cuboid::new(
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
        LAYER_HEIGHT as f32 * SCENE_SCALE * 0.95,
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
    ));

    // Pre-build mesh handles per piece id.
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

    // Per-piece colour palette; floor pieces share a neutral material.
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
        commands.spawn((
            Mesh3d(mesh_handle),
            MeshMaterial3d(material),
            Transform::from_translation(pos)
                .with_rotation(Quat::from_rotation_y(-(p.rotation as f32) * std::f32::consts::FRAC_PI_2)),
        ));
    }

    // Light.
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

    // Camera framed on the park centre.
    let (w, d) = state.park_size.unwrap_or((16, 16));
    let span = ((w.max(d) as f32) * CELL_SIZE as f32 * SCENE_SCALE).max(1.0);
    let focus = Vec3::new(0.0, 0.0, 0.0);
    let orbit = OrbitCamera {
        focus,
        distance: span * 1.5,
        yaw: 0.5,
        pitch: 0.7,
    };
    let transform = orbit_transform(&orbit);
    commands.spawn((Camera3d::default(), transform, orbit));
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
            orbit.pitch =
                (orbit.pitch + ev.delta.y * 0.005).clamp(-1.4, 1.4);
            changed = true;
        }
    } else {
        motion.clear();
    }
    for ev in wheel.read() {
        orbit.distance = (orbit.distance * (1.0 - ev.y * 0.1)).clamp(1.0, 500.0);
        changed = true;
    }
    if changed {
        *transform = orbit_transform(&orbit);
    }
}

fn info_panel(mut contexts: EguiContexts, state: Res<LoadState>) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::SidePanel::left("info")
        .default_width(260.0)
        .show(ctx, |ui| {
            ui.heading("ParkEd");
            ui.separator();
            if let Some(name) = &state.park_name {
                ui.label(format!("Park: {name}"));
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
            ui.label("Right-drag: orbit\nScroll: zoom");
        });
}
