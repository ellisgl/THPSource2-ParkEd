//! ParkEd viewer + editor: load a `.prk`, render it, edit pieces, save.
// A Windows release build is a GUI program: no console window beside the editor.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod pieces_window;

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::MeshAabb;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::RenderTarget;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::image::ImageSampler;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::input::keyboard::KeyCode;
use bevy::input::mouse::{MouseMotion, MouseWheel};
use bevy::light::NotShadowCaster;
use bevy::mesh::PrimitiveTopology;
use bevy::picking::hover::HoverMap;
use bevy::picking::mesh_picking::MeshPickingPlugin;
use bevy::picking::pointer::PointerId;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPlugin, EguiPrimaryContextPass, EguiTextureHandle};
use clap::Parser;

use parked_core::{
    build_park, cell_at, position_of, gaps_by_piece, layout, BuildReport, ParkPiece, PieceShape, Placement,
    FILL_2X1_IDS, FILL_2X2_IDS, FILL_IDS, GAP_PIECE_ID, KIND_NO_GAP, KIND_SOLID,
};
use parked_data::psx::{PsxFace, PsxLibrary, PsxModel};
use parked_data::{GapTables, PieceTables, TextureLibrary};
use parked_prk::{Park, CELL_SIZE, LAYER_HEIGHT, NUM_LAYERS};

/// One game-unit maps to `SCENE_SCALE` world units.
const SCENE_SCALE: f32 = 0.01;
/// How many undo steps to keep.
const UNDO_LIMIT: usize = 200;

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
    /// A THPSource2 mod folder whose custom pieces to use.
    #[arg(long = "mod")]
    mod_dir: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // Paths given on the command line win over the ones saved last time.
    let saved = Paths::load_saved();
    let paths = Paths {
        prk: cli.prk.or(saved.prk),
        exe: cli.exe.or(saved.exe),
        data_dir: cli.data_dir.or(saved.data_dir),
        mod_dir: cli.mod_dir.or(saved.mod_dir),
    };

    App::new()
        .insert_resource(paths)
        .insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.12)))
        .init_resource::<Selection>()
        .init_resource::<ReloadRequest>()
        .init_resource::<Brush>()
        .init_resource::<UiFocus>()
        .init_resource::<PreviewState>()
        .init_resource::<ViewMode>()
        .init_resource::<NewParkDialog>()
        .init_resource::<GapView>()
        .init_resource::<UnsavedPrompt>()
        .init_resource::<Thumbnails>()
        .init_resource::<pieces_window::PiecesWindow>()
        .init_gizmo_group::<GapGizmos>()
        .init_gizmo_group::<SelectedGapGizmos>()
        // The window's close button asks first when there are unsaved changes
        // (on_close_requested), so the window doesn't close by itself.
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            close_when_requested: false,
            ..default()
        }))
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
                save_paths_on_change,
                update_placement_preview,
                dev_screenshot,
                draw_gaps,
                on_close_requested,
                build_thumbnails.after(handle_reload),
            ),
        )
        .add_systems(EguiPrimaryContextPass, (menu_bar, pieces_window::pieces_window, info_panel, palette_panel).chain())
        // Text fields take plain keys, not an input method (see no_ime).
        .add_systems(
            PostUpdate,
            no_ime
                .after(bevy_egui::output::process_output_system)
                .before(bevy_egui::input::process_ime_system),
        )
        .run();
    Ok(())
}

// --- Resources ---------------------------------------------------------------

#[derive(Resource, Default, Clone)]
struct Paths {
    prk: Option<PathBuf>,
    exe: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    /// The THPSource2 mod whose custom pieces the editor uses.
    mod_dir: Option<PathBuf>,
}

impl Paths {
    /// `<config dir>/parked/paths.txt`, one `key=path` per line.
    fn config_file() -> Option<PathBuf> {
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        }?;
        Some(base.join("parked").join("paths.txt"))
    }

    fn load_saved() -> Self {
        let mut out = Self::default();
        let Some(text) = Self::config_file().and_then(|f| std::fs::read_to_string(f).ok()) else {
            return out;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = Some(PathBuf::from(value));
            match key.trim() {
                "prk" => out.prk = value,
                "exe" => out.exe = value,
                "data_dir" => out.data_dir = value,
                "mod" => out.mod_dir = value,
                _ => (),
            }
        }
        out
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(file) = Self::config_file() else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = String::new();
        for (key, value) in [("prk", &self.prk), ("exe", &self.exe), ("data_dir", &self.data_dir), ("mod", &self.mod_dir)] {
            if let Some(p) = value {
                text.push_str(&format!("{key}={}\n", p.display()));
            }
        }
        std::fs::write(file, text)
    }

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
    /// Start an empty, unsaved park.
    New { theme: u32, version: u32 },
    /// Read the pieces again (the custom pieces changed), keeping the park.
    Pieces,
}

/// The full editable park model, derived from a loaded `.prk`.
#[derive(Resource)]
struct Editor {
    base: Park,
    tables: PieceTables,
    shapes: HashMap<u8, PieceShape>,
    library: PsxLibrary,
    /// The theme's `SKED<n>_L.PSX` textures; `None` if it could not be read.
    textures: Option<TextureLibrary>,
    /// Why there are no textures, for the info panel.
    texture_note: Option<String>,
    /// The game's gap types and point values; `None` if the exe lacks them.
    gap_tables: Option<GapTables>,
    pieces: Vec<ParkPiece>,
    dirty: bool,
    /// Where the park is saved; `None` for a new park not saved yet.
    source: Option<PathBuf>,
    /// Latest build report, for the info panel.
    last_report: Option<BuildReport>,
    /// Pieces the user can place in this theme: `(piece_id, name)`.
    palette: Vec<(u8, String)>,
    /// The ids of the mod's custom pieces.
    custom_ids: Vec<u8>,
    /// Why the mod's pieces aren't used, if they aren't.
    mod_note: Option<String>,
    /// Said after the next build's line in the status bar, once.
    notice: Option<String>,
    /// Snapshots of `pieces` before each edit.
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Frame the camera on the park at the next render (fresh load only).
    needs_frame: bool,
    /// Bumped whenever `pieces` changes.
    version: usize,
}

impl Editor {
    /// The park's file name, or "Untitled" before its first save.
    fn display_name(&self) -> String {
        self.source
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { pieces: self.pieces.clone(), items: self.base.items }
    }

    fn restore(&mut self, snap: Snapshot) -> Snapshot {
        let now = self.snapshot();
        self.pieces = snap.pieces;
        self.base.items = snap.items;
        now
    }

    /// Record the pieces and gaps before an edit.
    fn checkpoint(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.version += 1;
    }

    fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        let now = self.restore(prev);
        self.redo.push(now);
        self.dirty = true;
        self.version += 1;
        true
    }

    fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        let now = self.restore(next);
        self.undo.push(now);
        self.dirty = true;
        self.version += 1;
        true
    }

    /// Change gap record `index`, as an undo step. The change goes to the
    /// last build as well, so the park shows it without a rebuild.
    fn edit_gap(&mut self, index: usize, change: impl Fn(&mut parked_prk::ItemRecord)) {
        self.checkpoint();
        change(&mut self.base.items[index]);
        if let Some(report) = &mut self.last_report {
            change(&mut report.park.items[index]);
        }
    }

    /// Why the piece at `key` cannot hold a gap end, or `None` if it can. As
    /// in the game: it must be the top piece of its cell, may not already
    /// hold an end, and its kind must allow one.
    fn gap_end_problem(&self, key: PieceKey) -> Option<String> {
        let Some(piece) = self.pieces.iter().find(|p| (p.x, p.z, p.layer) == (key.x, key.z, key.layer)) else {
            return Some("pick a piece, not the floor".into());
        };
        let theme = self.base.theme;
        let name = self.tables.name(piece.piece_id, theme);
        if self.tables.kind(piece.piece_id, theme) & KIND_NO_GAP != 0 {
            return Some(format!("a {name} cannot hold a gap end"));
        }
        if self.pieces.iter().any(|p| p.x == key.x && p.z == key.z && p.layer > key.layer) {
            return Some("pick the top piece of the cell".into());
        }
        if !piece.gap_ends.is_empty() {
            return Some(format!("this {name} already holds a gap end"));
        }
        None
    }

    /// A free gap record, if the park has one.
    fn free_gap(&self) -> Option<usize> {
        self.base.items.iter().position(|item| !parked_prk::item_is_used(item))
    }

    /// Make a gap from the piece at `first` to the piece at `second`, as the
    /// game's `add_item` does: an Air gap (the first type), no reach, and each
    /// end turned toward the other. Returns the record index.
    fn create_gap(&mut self, first: PieceKey, second: PieceKey) -> Option<usize> {
        let index = self.free_gap()?;
        let number = self.gap_tables.as_ref().map(|t| t.types[0].0).unwrap_or(0x17);
        let (dx, dz) = (second.x - first.x, second.z - first.z);
        let (turn0, turn1) = if dx.abs() > dz.abs() {
            if dx < 0 { (2, 0) } else { (0, 2) }
        } else if dz < 0 {
            (1, 3)
        } else {
            (3, 1)
        };
        let cell = |k: PieceKey| (k.x.clamp(0, 255) as u8, k.layer.clamp(0, 255) as u8, k.z.clamp(0, 255) as u8);
        let (a, b) = (cell(first), cell(second));
        self.edit_gap(index, |item| {
            *item = parked_prk::item_with_end(item, 0, a.0, a.1, a.2);
            *item = parked_prk::item_with_end(item, 1, b.0, b.1, b.2);
            parked_prk::set_gap_end_shape(item, 0, turn0, 0, 0);
            parked_prk::set_gap_end_shape(item, 1, turn1, 0, 0);
            parked_prk::set_gap_type(item, number);
            if parked_prk::item_points_index(item) > 15 {
                parked_prk::set_points_index(item, 0);
            }
        });
        for (key, end) in [(first, 0u8), (second, 1u8)] {
            if let Some(p) = self.pieces.iter_mut().find(|p| (p.x, p.z, p.layer) == (key.x, key.z, key.layer)) {
                p.gap_ends.push((index as u8, end));
            }
        }
        Some(index)
    }

    /// Free gap record `index` and let go of the pieces' claims on it.
    fn delete_gap(&mut self, index: usize) {
        self.edit_gap(index, |item| *item = parked_prk::item_freed(item));
        for piece in &mut self.pieces {
            piece.gap_ends.retain(|&(i, _)| i as usize != index);
        }
    }

    fn place(&mut self, piece_id: u8, x: i32, z: i32, layer: i32, rotation: u8) {
        self.checkpoint();
        let name = self.tables.name(piece_id, self.base.theme);
        self.pieces.push(
            ParkPiece::new(piece_id, x, z, layer, rotation)
                .with_label(format!("{name}@({x},{z},{layer})")),
        );
    }
}

/// What an undo step restores: the pieces and the gap records.
struct Snapshot {
    pieces: Vec<ParkPiece>,
    items: [parked_prk::ItemRecord; parked_prk::NUM_ITEMS],
}

/// The piece the palette has armed for placing, if any.
#[derive(Resource, Default)]
struct Brush {
    piece: Option<u8>,
    rotation: u8,
    filter: String,
}

/// The current scene's piece meshes, by piece id, for the placement preview.
/// Built once per loaded park and reused by every rebuild.
#[derive(Resource, Clone)]
struct PieceMeshes {
    by_id: HashMap<u16, Handle<Mesh>>,
    cube: Handle<Mesh>,
    /// One material over the theme's texture atlas; `None` without textures.
    textured: Option<Handle<StandardMaterial>>,
}

/// Small renders of the palette's pieces, made once for each set of piece
/// meshes (that is, each loaded park), shown beside the names.
#[derive(Resource, Default)]
struct Thumbnails {
    by_id: HashMap<u8, egui::TextureId>,
    images: Vec<Handle<Image>>,
    /// Thumbnails still to render, a few at a time: a camera each costs
    /// a frame time, and the whole palette at once made the app crawl.
    queue: Vec<ThumbnailJob>,
    /// The pieces and cameras rendering the current batch.
    entities: Vec<Entity>,
    frames_left: u32,
    /// Whether a batch has rendered since the meshes were built, so the
    /// material's shaders are ready.
    warm: bool,
    material: Option<Handle<StandardMaterial>>,
}

struct ThumbnailJob {
    mesh: Handle<Mesh>,
    image: Handle<Image>,
    camera: Transform,
}

/// Edge of a thumbnail image, in pixels, and how big the palette shows it.
const THUMB_SIZE: u32 = 96;
const THUMB_SHOWN: f32 = 48.0;
/// Thumbnails rendered at once, and the frames each batch renders for: the
/// first batch longer, for the material's shaders to compile.
const THUMB_BATCH: usize = 12;
const THUMB_FRAMES: u32 = 3;
const THUMB_WARMUP_FRAMES: u32 = 60;

/// State of the File > New Park window.
#[derive(Resource, Default)]
struct NewParkDialog {
    open: bool,
    theme: u32,
    version: u32,
}

/// Which gap the Gaps list has picked, and whether gaps are drawn.
#[derive(Resource)]
struct GapView {
    selected: Option<usize>,
    show: bool,
    /// The name being typed for gap `.0`.
    name_edit: Option<(usize, String)>,
    /// Making a new gap: `Some(None)` waits for the first end's piece,
    /// `Some(Some(key))` for the second.
    creating: Option<Option<PieceKey>>,
}

impl Default for GapView {
    fn default() -> Self {
        Self { selected: None, show: true, name_edit: None, creating: None }
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
struct GapGizmos;

#[derive(Default, Reflect, GizmoConfigGroup)]
struct SelectedGapGizmos;

/// How the park is drawn.
#[derive(Resource)]
struct ViewMode {
    textured: bool,
}

impl Default for ViewMode {
    fn default() -> Self {
        Self { textured: true }
    }
}

/// The see-through piece that shows where a click would place the brush.
#[derive(Component)]
struct PlacementGhost;

#[derive(Resource)]
struct GhostMaterials {
    ok: Handle<StandardMaterial>,
    bad: Handle<StandardMaterial>,
}

/// Last preview, so it is only re-checked when the target changes.
#[derive(Resource, Default)]
struct PreviewState {
    /// `(piece_id, x, z, layer, rotation, pieces version)`.
    key: Option<(u8, i32, i32, i32, u8, usize)>,
    valid: bool,
    /// Why the placement would be refused, for the palette panel.
    problem: Option<String>,
}

/// What egui is using this frame, so the 3D controls can stay out of its way.
#[derive(Resource, Default)]
struct UiFocus {
    /// A text field has focus.
    keyboard: bool,
    /// The pointer is over a panel or menu.
    pointer: bool,
}

/// Something that would throw away the park's unsaved edits.
#[derive(Clone, Debug, PartialEq)]
enum Discard {
    /// Open another park.
    Open(PathBuf),
    /// Point at another THawk2.exe (the park is read from disk again).
    SetExe(PathBuf),
    /// Point at another data folder (the park is read from disk again).
    SetDataDir(PathBuf),
    /// Go back to the park's saved file.
    Revert(PathBuf),
    /// Start a new park.
    New { theme: u32, version: u32 },
    /// Close ParkEd.
    Quit,
}

impl Discard {
    /// How the prompt names what is about to happen.
    fn doing(&self) -> &'static str {
        match self {
            Discard::Open(_) => "opening another park",
            Discard::SetExe(_) => "changing THawk2.exe",
            Discard::SetDataDir(_) => "changing the data folder",
            Discard::Revert(_) => "reverting",
            Discard::New { .. } => "starting a new park",
            Discard::Quit => "quitting",
        }
    }
}

/// A [`Discard`] waiting for the player to save, not save, or cancel.
#[derive(Resource, Default)]
struct UnsavedPrompt {
    pending: Option<Discard>,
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

fn setup_persistent(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut gizmo_store: ResMut<GizmoConfigStore>,
) {
    let (gizmos, _) = gizmo_store.config_mut::<DefaultGizmoConfigGroup>();
    gizmos.line.width = 4.0;
    // Draw the footprint outline over the pieces so a sunken piece still shows.
    gizmos.depth_bias = -1.0;
    let (gap, _) = gizmo_store.config_mut::<GapGizmos>();
    gap.line.width = 2.5;
    gap.depth_bias = -1.0;
    let (gap, _) = gizmo_store.config_mut::<SelectedGapGizmos>();
    gap.line.width = 6.0;
    gap.depth_bias = -1.0;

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

    // Lit (so the shape reads) but strongly emissive (so it stands out on
    // the grey floor).
    let ghost = |materials: &mut Assets<StandardMaterial>, r: f32, g: f32, b: f32| {
        materials.add(StandardMaterial {
            base_color: Color::srgba(r, g, b, 0.7),
            emissive: LinearRgba::new(r * 2.0, g * 2.0, b * 2.0, 1.0),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.5,
            ..default()
        })
    };
    let ok = ghost(&mut materials, 0.2, 1.0, 0.3);
    let bad = ghost(&mut materials, 1.0, 0.15, 0.1);
    commands.spawn((
        Mesh3d::default(),
        MeshMaterial3d(ok.clone()),
        Transform::default(),
        Visibility::Hidden,
        // Never let the preview catch the pointer: picks go to what is under it.
        Pickable::IGNORE,
        PlacementGhost,
    ));
    commands.insert_resource(GhostMaterials { ok, bad });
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
    let park_bytes =
        std::fs::read(prk_path).with_context(|| format!("reading {}", prk_path.display()))?;
    let park = Park::from_bytes(&park_bytes).context("parsing the .prk")?;
    editor_for_park(park, Some(prk_path.clone()), paths)
}

/// An empty park of the given theme and size.
fn new_editor(theme: u32, version: u32, paths: &Paths) -> anyhow::Result<Editor> {
    let park = Park::new_empty(version, theme).context("creating the park")?;
    editor_for_park(park, None, paths)
}

/// What ParkEd knows of a theme's pieces: the tables (with the mod's custom
/// pieces), the models and the textures.
struct ThemeData {
    tables: PieceTables,
    shapes: HashMap<u8, PieceShape>,
    library: PsxLibrary,
    textures: Option<TextureLibrary>,
    texture_note: Option<String>,
    custom_ids: Vec<u8>,
    mod_note: Option<String>,
}

/// Read theme `theme`'s pieces: the game's own from THawk2.exe and the data
/// folder, with the custom pieces of the mod, if one is chosen and has any
/// (its piece libraries in place of the game's).
fn load_theme(theme: u32, paths: &Paths) -> anyhow::Result<ThemeData> {
    use parked_import::project::{find_file, read_built};
    let exe_path = paths.exe.as_ref().context("no THawk2.exe chosen (File \u{2192} Set THawk2.exe)")?;
    let retail = PieceTables::from_exe(exe_path).context("loading piece tables")?;
    let data_dir = paths
        .effective_data_dir()
        .context("no data folder chosen (File \u{2192} Set Data Folder)")?;

    let (mut tables, mut custom_ids, mut mod_note, mut mod_data) = (None, Vec::new(), None, None);
    if let Some(mod_dir) = &paths.mod_dir {
        match read_built(mod_dir) {
            Ok(Some(table)) => {
                let errors = table.validate(&retail);
                if errors.is_empty() {
                    tables = Some(table.apply(&retail));
                    custom_ids = table.pieces.iter().map(|p| p.id).collect();
                    mod_data = Some(mod_dir.join("Data"));
                } else {
                    mod_note = Some(format!("the mod's pieces are left out: {}", errors.join("; ")));
                }
            }
            Ok(None) => (),
            Err(e) => mod_note = Some(format!("the mod's pieces are left out: {e}")),
        }
    }
    let tables = tables.unwrap_or(retail);
    // The mod's file when it has one, else the game's.
    let file = |name: String| {
        mod_data
            .as_deref()
            .and_then(|dir| find_file(dir, &name))
            .unwrap_or_else(|| data_dir.join(name))
    };

    let library_path = file(format!("SKED{}.PSX", theme + 1));
    let library = PsxLibrary::from_path(&library_path)
        .with_context(|| format!("reading {}", library_path.display()))?;
    let texlib_path = file(format!("SKED{}_L.PSX", theme + 1));
    let (textures, texture_note) = match TextureLibrary::from_path(&texlib_path) {
        Ok(t) => (Some(t), None),
        Err(e) => (None, Some(format!("no textures ({}: {e})", texlib_path.display()))),
    };

    let mut shapes: HashMap<u8, PieceShape> = HashMap::new();
    for (piece_id, model) in library.models.iter().enumerate() {
        if piece_id > u8::MAX as usize {
            break;
        }
        let kind = tables.kind(piece_id as u8, theme);
        shapes.insert(piece_id as u8, PieceShape::from_bbox(model.bbox, kind));
    }
    custom_ids.retain(|id| shapes.contains_key(id));
    Ok(ThemeData { tables, shapes, library, textures, texture_note, custom_ids, mod_note })
}

/// Load the piece tables, models and textures `park` needs and wrap it all
/// in an [`Editor`].
fn editor_for_park(mut park: Park, source: Option<PathBuf>, paths: &Paths) -> anyhow::Result<Editor> {
    // Older parks keep their gap records in another layout; edit the current one.
    park.upgrade();
    let exe_path = paths.exe.as_ref().context("no THawk2.exe chosen (File \u{2192} Set THawk2.exe)")?;
    let gap_tables = GapTables::from_exe(exe_path).ok();
    let ThemeData { tables, shapes, library, textures, texture_note, custom_ids, mod_note } =
        load_theme(park.theme, paths)?;

    let pieces = extract_pieces_from_park(&park, &tables).map_err(|e| {
        let hint = if paths.mod_dir.is_none() { " (does it use a mod's custom pieces? Pieces \u{2192} Custom Pieces)" } else { "" };
        anyhow::anyhow!("{e:#}{hint}")
    })?;
    let palette = build_palette(&park, &tables, &shapes);

    Ok(Editor {
        base: park,
        tables,
        shapes,
        library,
        textures,
        texture_note,
        gap_tables,
        pieces,
        dirty: false,
        source,
        last_report: None,
        palette,
        notice: mod_note.clone(),
        custom_ids,
        mod_note,
        undo: Vec::new(),
        redo: Vec::new(),
        needs_frame: true,
        version: 0,
    })
}

/// Read the theme's pieces again, as after the custom pieces change, keeping
/// the park. A piece keeps its place in the piece list (what a `.prk` keeps)
/// while its id may change. Returns how many placed pieces are gone with the
/// custom piece they were.
fn reload_pieces(editor: &mut Editor, paths: &Paths) -> anyhow::Result<usize> {
    let theme = editor.base.theme;
    let data = load_theme(theme, paths)?;
    let old = &editor.tables;
    let remap = |pieces: &mut Vec<ParkPiece>| -> usize {
        let before = pieces.len();
        pieces.retain_mut(|p| {
            let id = old
                .list_position(p.piece_id as u16, theme)
                .and_then(|position| data.tables.translate(position, theme));
            match id {
                Ok(id) if id != parked_data::pieces::EMPTY && data.shapes.contains_key(&(id as u8)) => {
                    p.piece_id = id as u8;
                    true
                }
                _ => false,
            }
        });
        before - pieces.len()
    };
    let dropped = remap(&mut editor.pieces);
    for snap in editor.undo.iter_mut().chain(editor.redo.iter_mut()) {
        remap(&mut snap.pieces);
    }
    if dropped > 0 {
        editor.dirty = true;
    }
    editor.palette = build_palette(&editor.base, &data.tables, &data.shapes);
    editor.tables = data.tables;
    editor.shapes = data.shapes;
    editor.library = data.library;
    editor.textures = data.textures;
    editor.texture_note = data.texture_note;
    editor.custom_ids = data.custom_ids;
    editor.mod_note = data.mod_note;
    editor.version += 1;
    Ok(dropped)
}

/// Every piece of the park's theme that a `.prk` can store, minus the
/// generated floor fill, sorted by name.
fn build_palette(
    park: &Park,
    tables: &PieceTables,
    shapes: &HashMap<u8, PieceShape>,
) -> Vec<(u8, String)> {
    let t = park.theme as usize;
    let mut out: Vec<(u8, String)> = tables
        .records()
        .iter()
        .filter(|r| t < r.ids.len())
        .filter(|r| {
            !FILL_IDS.contains(&r.ids[0])
                && !FILL_2X1_IDS.contains(&r.ids[0])
                && !FILL_2X2_IDS.contains(&r.ids[0])
                && r.ids[0] != GAP_PIECE_ID
        })
        .filter(|r| shapes.contains_key(&r.ids[t]))
        .filter(|r| tables.list_position(r.ids[t] as u16, park.theme).is_ok())
        .map(|r| (r.ids[t], r.name.clone()))
        .collect();
    out.sort_by_key(|p| p.1.to_lowercase());
    out.dedup_by_key(|p| p.0);
    out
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
    mut images: ResMut<Assets<Image>>,
    (piece_meshes, view): (Option<Res<PieceMeshes>>, Res<ViewMode>),
    existing: Query<Entity, With<SceneEntity>>,
    mut camera: Query<(&mut OrbitCamera, &mut Transform)>,
    mut editor: Option<ResMut<Editor>>,
) {
    let request = std::mem::take(&mut *reload);
    match request {
        ReloadRequest::None => (),
        request @ (ReloadRequest::FromDisk | ReloadRequest::New { .. }) => match match request {
            ReloadRequest::New { theme, version } => new_editor(theme, version, &paths),
            _ => load_editor_from_disk(&paths),
        } {
            Ok(new_editor) => {
                commands.insert_resource(new_editor);
                // The new park may have another theme: rebuild the meshes.
                commands.remove_resource::<PieceMeshes>();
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
                commands.remove_resource::<PieceMeshes>();
            }
        },
        ReloadRequest::Pieces => {
            let Some(ref mut editor) = editor else {
                return;
            };
            match reload_pieces(editor, &paths) {
                Ok(dropped) => {
                    // New models: new meshes and thumbnails.
                    commands.remove_resource::<PieceMeshes>();
                    *reload = ReloadRequest::FromEditor;
                    let gone = (dropped > 0)
                        .then(|| format!("{dropped} placed piece(s) whose custom piece is gone were removed"));
                    editor.notice = match (editor.mod_note.clone(), gone) {
                        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
                        (a, b) => a.or(b),
                    };
                }
                Err(e) => status.0 = format!("could not reload the pieces: {e:#}"),
            }
        }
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
                editor.display_name(),
                placements.len(),
                build_errors.len(),
            );
            if let Some(notice) = editor.notice.take() {
                status.0.push_str(&format!(" \u{2014} {notice}"));
            }

            let render = match piece_meshes.as_deref() {
                Some(r) => r.clone(),
                None => {
                    let r = build_render_assets(editor, &mut meshes, &mut materials, &mut images);
                    commands.insert_resource(r.clone());
                    r
                }
            };
            let reselect = spawn_park_scene(
                &mut commands,
                &mut materials,
                &render,
                view.textured,
                &editor.pieces,
                &placements,
                sticky,
            );
            if let Some(entity) = reselect {
                selection.current = Some(entity);
                selection.dirty = true;
            }

            if editor.needs_frame {
                editor.needs_frame = false;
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
}

// --- Scene spawning ----------------------------------------------------------

/// Spawn all pieces + floor. Returns the entity to re-select (matching
/// `sticky`), if found.
fn spawn_park_scene(
    commands: &mut Commands,
    materials: &mut Assets<StandardMaterial>,
    render: &PieceMeshes,
    textured: bool,
    editor_pieces: &[ParkPiece],
    placements: &[Placement],
    sticky: Option<PieceKey>,
) -> Option<Entity> {
    let textured_mat = if textured { render.textured.clone() } else { None };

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
        let mesh = render.by_id.get(&p.piece_id).cloned();
        // The atlas only fits a piece's own mesh: the stand-in cube of a piece
        // without one gets a plain colour, not the whole atlas squeezed on.
        let material = if let (Some(m), Some(_)) = (&textured_mat, &mesh) {
            m.clone()
        } else if p.is_floor {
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
        let mesh_handle = mesh.unwrap_or_else(|| render.cube.clone());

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

/// Where each texture sits in the atlas, in pixels: `(x, y, w, h)`.
struct Atlas {
    image: Image,
    rects: Vec<(u32, u32, u32, u32)>,
    size: (u32, u32),
}

/// Width of the atlas, and the gutter of repeated edge pixels round each
/// texture so filtering never reaches a neighbour.
const ATLAS_WIDTH: u32 = 2048;
const ATLAS_GUTTER: u32 = 2;
/// A plain white block at the atlas origin for untextured faces.
const ATLAS_WHITE: u32 = 4;

/// Pack every texture of the library into one image, in shelves.
///
/// Faces may run their texel coordinates past the texture (up to 255): the
/// PlayStation wraps them, repeating the texture. `extents[i]` is how far the
/// faces reach into texture `i`, and the atlas holds that many repeats, so
/// the coordinates can be used as they are. A rect is `(x, y, w, h)` of the
/// first repeat.
fn build_atlas(textures: &TextureLibrary, extents: &[(u32, u32)]) -> Atlas {
    let list = textures.textures();
    // Size of each texture's slot: whole repeats covering its extent.
    let slot = |i: usize| {
        let (w, h) = (list[i].width.max(1) as u32, list[i].height.max(1) as u32);
        let (eu, ev) = extents.get(i).copied().unwrap_or((0, 0));
        (w * eu.div_ceil(w).max(1), h * ev.div_ceil(h).max(1))
    };
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(slot(i).1));

    let g = ATLAS_GUTTER;
    let mut rects = vec![(0, 0, 0, 0); list.len()];
    let mut slots = vec![(0, 0); list.len()];
    let (mut x, mut y, mut shelf) = (ATLAS_WHITE + 2 * g, 0u32, ATLAS_WHITE + 2 * g);
    for &i in &order {
        let (w, h) = slot(i);
        slots[i] = (w, h);
        if x + w + 2 * g > ATLAS_WIDTH {
            x = 0;
            y += shelf;
            shelf = 0;
        }
        rects[i] = (x + g, y + g, list[i].width as u32, list[i].height as u32);
        x += w + 2 * g;
        shelf = shelf.max(h + 2 * g);
    }
    let height = (y + shelf).next_power_of_two();

    let mut data = vec![0u8; (ATLAS_WIDTH * height * 4) as usize];
    let mut put = |px: u32, py: u32, rgba: &[u8]| {
        let o = ((py * ATLAS_WIDTH + px) * 4) as usize;
        data[o..o + 4].copy_from_slice(rgba);
    };
    for py in 0..ATLAS_WHITE {
        for px in 0..ATLAS_WHITE {
            put(px, py, &[255, 255, 255, 255]);
        }
    }
    for (i, t) in list.iter().enumerate() {
        let (rx, ry, w, h) = rects[i];
        let (sw, sh) = slots[i];
        if w == 0 || h == 0 {
            continue;
        }
        // Fill the repeats and the gutter round them; the gutter repeats the
        // slot's edge pixels.
        for gy in 0..sh + 2 * g {
            for gx in 0..sw + 2 * g {
                let px = (gx as i32 - g as i32).clamp(0, sw as i32 - 1) as u32;
                let py = (gy as i32 - g as i32).clamp(0, sh as i32 - 1) as u32;
                let o = (((py % h) * w + (px % w)) * 4) as usize;
                put(rx - g + gx, ry - g + gy, &t.rgba[o..o + 4]);
            }
        }
    }

    let mut image = Image::new(
        Extent3d { width: ATLAS_WIDTH, height, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    // Crisp texels, like the original.
    image.sampler = ImageSampler::nearest();
    Atlas { image, rects, size: (ATLAS_WIDTH, height) }
}

/// Meshes for every model of the theme, plus the atlas material when the
/// theme's textures loaded.
fn build_render_assets(
    editor: &Editor,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) -> PieceMeshes {
    let cube = meshes.add(Cuboid::new(
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
        LAYER_HEIGHT as f32 * SCENE_SCALE * 0.95,
        CELL_SIZE as f32 * SCENE_SCALE * 0.95,
    ));
    let atlas = editor.textures.as_ref().map(|textures| {
        // How far the faces reach into each texture.
        let mut extents = vec![(0u32, 0u32); textures.textures().len()];
        for model in &editor.library.models {
            for face in shown_faces(model) {
                let Some((tex_index, uv)) = face.texture else { continue };
                let Some(&name) = editor.library.texture_names.get(tex_index as usize) else {
                    continue;
                };
                let Some(i) = textures.index_of(name) else { continue };
                let corners = if face.triangles.len() == 2 { 4 } else { 3 };
                for c in &uv[..corners] {
                    extents[i].0 = extents[i].0.max(c[0] as u32 + 1);
                    extents[i].1 = extents[i].1.max(c[1] as u32 + 1);
                }
            }
        }
        build_atlas(textures, &extents)
    });

    let mut by_id = HashMap::new();
    for (piece_id, model) in editor.library.models.iter().enumerate() {
        if piece_id > u16::MAX as usize {
            break;
        }
        if shown_faces(model).is_empty() {
            continue;
        }
        let mesh = build_piece_mesh(model, &editor.library, editor.textures.as_ref(), atlas.as_ref());
        by_id.insert(piece_id as u16, meshes.add(mesh));
    }

    let textured = atlas.map(|atlas| {
        materials.add(StandardMaterial {
            base_color_texture: Some(images.add(atlas.image)),
            // See-through texels (magenta in the game) are cut out.
            alpha_mode: AlphaMode::Mask(0.5),
            perceptual_roughness: 0.9,
            reflectance: 0.1,
            ..default()
        })
    });
    PieceMeshes { by_id, cube, textured }
}

/// The faces ParkEd draws for a model: its visible ones, or, for a piece
/// made only of faces hidden in play (the start points), those, as the
/// game's park editor shows them.
fn shown_faces(model: &PsxModel) -> &[PsxFace] {
    if model.faces.is_empty() { &model.hidden_faces } else { &model.faces }
}

/// One model as a mesh with atlas UVs and the game's per-corner shading.
fn build_piece_mesh(
    model: &PsxModel,
    library: &PsxLibrary,
    textures: Option<&TextureLibrary>,
    atlas: Option<&Atlas>,
) -> Mesh {
    let position = |i: u32| {
        let v = model.vertices[i as usize];
        [
            v[0] as f32 * SCENE_SCALE,
            -(v[1] as f32) * SCENE_SCALE,
            v[2] as f32 * SCENE_SCALE,
        ]
    };
    // The game multiplies texels by colour/128 in gamma space; in linear
    // space that is roughly (colour/128)^2.2.
    let shade = |c: [u8; 3]| {
        let f = |v: u8| (v as f32 / 128.0).min(2.0).powf(2.2);
        [f(c[0]), f(c[1]), f(c[2]), 1.0]
    };
    let white_uv = [0.5 * ATLAS_WHITE as f32, 0.5 * ATLAS_WHITE as f32];

    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut colours = Vec::new();
    for face in shown_faces(model) {
        // Which atlas rectangle, if any, this face samples.
        let rect = face.texture.and_then(|(tex_index, _)| {
            let name = *library.texture_names.get(tex_index as usize)?;
            let index = textures?.index_of(name)?;
            Some(atlas?.rects[index])
        });
        for tri in &face.triangles {
            // Winding as in the old mesh: the triangle's corners reversed.
            for &c in [tri[0], tri[2], tri[1]].iter() {
                positions.push(position(face.vertices[c]));
                let texel = match (rect, face.texture) {
                    (Some((rx, ry, _, _)), Some((_, uv))) => {
                        [rx as f32 + uv[c][0] as f32, ry as f32 + uv[c][1] as f32]
                    }
                    _ => white_uv,
                };
                let (aw, ah) = atlas.map(|a| a.size).unwrap_or((1, 1));
                uvs.push([texel[0] / aw as f32, texel[1] / ah as f32]);
                colours.push(shade(face.colors[c]));
            }
        }
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colours)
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

/// How far the orbit's focus slides, along the ground, for a mouse drag of
/// `delta` pixels with the camera at `yaw` and `distance`: the park follows the
/// pointer (drag right and it moves right, drag down and it comes closer).
fn pan_offset(delta: Vec2, yaw: f32, distance: f32) -> Vec3 {
    let scale = distance * 0.0015;
    let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
    let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
    (forward * delta.y - right * delta.x) * scale
}

// --- Systems -----------------------------------------------------------------

fn orbit_camera(
    focus: Res<UiFocus>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    mut q: Query<(&mut OrbitCamera, &mut Transform)>,
) {
    let Ok((mut orbit, mut transform)) = q.single_mut() else {
        return;
    };
    // Scrolling or dragging over a panel belongs to the panel.
    if focus.pointer {
        motion.clear();
        wheel.clear();
        return;
    }
    let mut changed = false;
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let right = buttons.pressed(MouseButton::Right);
    // Middle-drag or Shift+right-drag slides the view; right-drag orbits.
    let panning = buttons.pressed(MouseButton::Middle) || (right && shift);
    if panning || right {
        for ev in motion.read() {
            if panning {
                let offset = pan_offset(ev.delta, orbit.yaw, orbit.distance);
                orbit.focus += offset;
            } else {
                orbit.yaw -= ev.delta.x * 0.005;
                orbit.pitch = (orbit.pitch + ev.delta.y * 0.005).clamp(-1.4, 1.4);
            }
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

#[allow(clippy::too_many_arguments)]
fn on_pick(
    event: On<Pointer<Click>>,
    mut selection: ResMut<Selection>,
    brush: Res<Brush>,
    mut editor: Option<ResMut<Editor>>,
    mut reload: ResMut<ReloadRequest>,
    mut status: ResMut<StatusMessage>,
    mut gap_view: ResMut<GapView>,
    q_info: Query<&PieceInfo>,
) {
    if event.button != PointerButton::Primary {
        return;
    }
    let entity = event.event().entity;

    // Making a gap: each click picks the piece for an end.
    if let (Some(first), Some(editor)) = (gap_view.creating, editor.as_mut()) {
        let Ok(info) = q_info.get(entity) else { return };
        let key = PieceKey { x: info.x as i32, z: info.z as i32, layer: info.layer as i32 };
        let problem = if info.is_floor {
            Some("pick a piece, not the floor".to_string())
        } else if first == Some(key) {
            Some("pick a different piece for the second end".to_string())
        } else {
            editor.gap_end_problem(key)
        };
        if let Some(problem) = problem {
            status.0 = format!("Can't put a gap end here: {problem}");
            return;
        }
        match first {
            None => {
                gap_view.creating = Some(Some(key));
                status.0 = "Now click the piece for the gap's second end.".into();
            }
            Some(first) => {
                gap_view.creating = None;
                match editor.create_gap(first, key) {
                    Some(index) => {
                        gap_view.selected = Some(index);
                        gap_view.name_edit = None;
                        status.0 = "Gap made. Set its name, type and points in the Gaps list.".into();
                        *reload = ReloadRequest::FromEditor;
                    }
                    None => status.0 = "The park already has 10 gaps.".into(),
                }
            }
        }
        return;
    }

    // With a brush armed, a click places a piece instead of selecting.
    if let (Some(piece_id), Some(editor)) = (brush.piece, editor.as_mut()) {
        let Ok(info) = q_info.get(entity) else { return };
        let Some((x, z, layer)) = placement_target(editor, info, event.hit.position) else {
            return;
        };
        // Like the game's editor, refuse a spot the park would not take.
        if let Some(problem) = placement_problem(editor, piece_id, (x, z, layer), brush.rotation) {
            status.0 = format!("Can't place here: {problem}");
            return;
        }
        editor.place(piece_id, x, z, layer, brush.rotation);
        selection.sticky_key = Some(PieceKey { x, z, layer });
        selection.current = None;
        *reload = ReloadRequest::FromEditor;
        return;
    }

    selection.current = Some(entity);
    selection.dirty = true;
}

/// The cell and layer a click on `info` at world point `hit` places a piece
/// in: the cell under the pointer; on the floor that floor's layer, on a solid
/// piece the layer above its top, on any other piece the next layer up.
fn placement_target(editor: &Editor, info: &PieceInfo, hit: Option<Vec3>) -> Option<(i32, i32, i32)> {
    let size = editor.base.size().ok()?;
    let (x, z) = match hit {
        Some(hit) => {
            // Back to game units (y down), then to the cell under the hit.
            let game = (
                (hit.x / SCENE_SCALE).round() as i32,
                (-hit.y / SCENE_SCALE).round() as i32,
                (hit.z / SCENE_SCALE).round() as i32,
            );
            let (cx, cz, _) = cell_at(game, size);
            (cx, cz)
        }
        None => (info.x as i32, info.z as i32),
    };
    let layer = if info.is_floor {
        info.layer as i32
    } else {
        let theme = editor.base.theme;
        let solid = editor.tables.kind(info.piece_id as u8, theme) & KIND_SOLID != 0;
        let height = editor.shapes.get(&(info.piece_id as u8)).map(|s| s.layers).unwrap_or(1);
        info.layer as i32 + if solid { height } else { 1 }
    };
    Some((x, z, layer))
}

/// Why the park would refuse `piece_id` at that spot, or `None` if it takes it.
fn placement_problem(
    editor: &Editor,
    piece_id: u8,
    (x, z, layer): (i32, i32, i32),
    rotation: u8,
) -> Option<String> {
    // Build with the piece added and look for errors that name it.
    const LABEL: &str = "the new piece";
    let mut pieces = editor.pieces.clone();
    pieces.push(ParkPiece::new(piece_id, x, z, layer, rotation).with_label(LABEL));
    match build_park(&editor.base, &pieces, &editor.tables, &editor.shapes) {
        Ok(report) => report.errors.into_iter().find(|e| e.contains(LABEL)),
        Err(e) => Some(e.to_string()),
    }
}

/// Show the armed piece where a click would put it: blue if the park would
/// accept it there, red if not.
#[allow(clippy::too_many_arguments)]
fn update_placement_preview(
    brush: Res<Brush>,
    focus: Res<UiFocus>,
    editor: Option<Res<Editor>>,
    hover: Res<HoverMap>,
    piece_meshes: Option<Res<PieceMeshes>>,
    ghost_materials: Res<GhostMaterials>,
    mut state: ResMut<PreviewState>,
    mut gizmos: Gizmos,
    q_info: Query<&PieceInfo>,
    mut q_ghost: Query<
        (&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>, &mut Transform, &mut Visibility),
        With<PlacementGhost>,
    >,
) {
    let Ok((mut mesh, mut material, mut transform, mut visibility)) = q_ghost.single_mut() else {
        return;
    };

    // Closest thing under the mouse, with where the ray hit it.
    let target = (|| {
        let piece_id = brush.piece?;
        let editor = editor.as_deref()?;
        if focus.pointer {
            return None;
        }
        let hits = hover.get(&PointerId::Mouse)?;
        let (info, hit) = hits
            .iter()
            .filter_map(|(e, h)| q_info.get(*e).ok().map(|i| (i, h)))
            .min_by(|a, b| a.1.depth.total_cmp(&b.1.depth))?;
        let (x, z, layer) = placement_target(editor, info, hit.position)?;
        Some((editor, piece_id, x, z, layer))
    })();

    let Some((editor, piece_id, x, z, layer)) = target else {
        *visibility = Visibility::Hidden;
        state.key = None;
        state.problem = None;
        return;
    };

    let rotation = brush.rotation;
    let key = (piece_id, x, z, layer, rotation, editor.version);
    if state.key != Some(key) {
        state.key = Some(key);
        let problem = placement_problem(editor, piece_id, (x, z, layer), rotation);
        state.valid = problem.is_none();
        state.problem = problem;
    }

    let Some(shape) = editor.shapes.get(&piece_id).copied() else {
        *visibility = Visibility::Hidden;
        return;
    };
    let Ok(size) = editor.base.size() else { return };
    // The cell may be off the grid; position_of still gives a sensible spot.
    let position = position_of(
        x.max(0) as u32,
        z.max(0) as u32,
        layer.max(0) as u32,
        rotation,
        shape,
        size,
    );
    let mut world = to_world(position);
    // Lift a hair so it does not z-fight with the piece it duplicates.
    world.y += 0.01;
    *transform = Transform::from_translation(world)
        .with_rotation(Quat::from_rotation_y(-(rotation as f32) * std::f32::consts::FRAC_PI_2));

    if let Some(meshes) = piece_meshes.as_deref() {
        let handle = meshes.by_id.get(&(piece_id as u16)).cloned().unwrap_or_else(|| meshes.cube.clone());
        if mesh.0 != handle {
            mesh.0 = handle;
        }
    }
    // Outline the cells the piece covers, at the level it sits on.
    let (w, d) = shape.footprint(rotation);
    let (width, depth) = (size.0 as i32, size.1 as i32);
    let corner = |cx: i32, cz: i32| {
        Vec3::new(
            ((cx - width / 2) * CELL_SIZE) as f32 * SCENE_SCALE,
            (layer * LAYER_HEIGHT) as f32 * SCENE_SCALE + 0.02,
            ((depth / 2 - cz) * CELL_SIZE) as f32 * SCENE_SCALE,
        )
    };
    let outline = if state.valid { Color::srgb(0.2, 1.0, 0.3) } else { Color::srgb(1.0, 0.15, 0.1) };
    gizmos.linestrip(
        [
            corner(x, z),
            corner(x + w, z),
            corner(x + w, z + d),
            corner(x, z + d),
            corner(x, z),
        ],
        outline,
    );

    let wanted = if state.valid { &ghost_materials.ok } else { &ghost_materials.bad };
    if material.0 != *wanted {
        material.0 = wanted.clone();
    }
    *visibility = Visibility::Visible;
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

/// Keyboard edit actions: undo/redo, brush control, and edits on the
/// selected piece.
#[allow(clippy::too_many_arguments)]
fn handle_edit_input(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<UiFocus>,
    mut editor: Option<ResMut<Editor>>,
    mut selection: ResMut<Selection>,
    mut brush: ResMut<Brush>,
    mut reload: ResMut<ReloadRequest>,
    q_info: Query<&PieceInfo>,
    q_camera: Query<&OrbitCamera>,
    mut gap_view: ResMut<GapView>,
) {
    if focus.keyboard {
        return;
    }
    let Some(ref mut editor) = editor else { return };
    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);

    if ctrl && keys.just_pressed(KeyCode::KeyZ) {
        let done = if shift { editor.redo() } else { editor.undo() };
        if done {
            *reload = ReloadRequest::FromEditor;
        }
        return;
    }
    if ctrl && keys.just_pressed(KeyCode::KeyY) {
        if editor.redo() {
            *reload = ReloadRequest::FromEditor;
        }
        return;
    }
    if ctrl {
        return;
    }

    if keys.just_pressed(KeyCode::Escape) {
        if gap_view.creating.is_some() {
            gap_view.creating = None;
        } else if brush.piece.is_some() {
            brush.piece = None;
        } else {
            selection.current = None;
            selection.sticky_key = None;
            selection.dirty = true;
        }
        return;
    }

    // With a brush armed, R turns the brush rather than the selection.
    if brush.piece.is_some() {
        if keys.just_pressed(KeyCode::KeyR) {
            brush.rotation = (brush.rotation + if shift { 3 } else { 1 }) & 3;
        }
        return;
    }

    let Some(entity) = selection.current else { return };
    let Ok(info) = q_info.get(entity) else { return };
    let Some(index) = info.editor_index else { return };
    if index >= editor.pieces.len() {
        return;
    }

    if keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::KeyX) {
        editor.checkpoint();
        editor.pieces.remove(index);
        selection.sticky_key = None;
        selection.current = None;
        *reload = ReloadRequest::FromEditor;
        return;
    }

    let turn = if keys.just_pressed(KeyCode::KeyR) {
        if shift { 3 } else { 1 }
    } else {
        0
    };

    // Arrows move relative to the view: Up is away from the camera, Right is
    // screen-right, each snapped to the nearest grid axis.
    let mut screen = Vec2::ZERO;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        screen.x -= 1.0;
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        screen.x += 1.0;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        screen.y += 1.0;
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        screen.y -= 1.0;
    }
    let yaw = q_camera.single().map(|c| c.yaw).unwrap_or(0.0);
    let (dx, dz) = view_to_cell_step(screen, yaw);
    let mut dy = 0i32;
    if keys.just_pressed(KeyCode::KeyE) || keys.just_pressed(KeyCode::PageUp) {
        dy += 1;
    }
    if keys.just_pressed(KeyCode::KeyQ) || keys.just_pressed(KeyCode::PageDown) {
        dy -= 1;
    }
    if turn == 0 && dx == 0 && dz == 0 && dy == 0 {
        return;
    }

    editor.checkpoint();
    let piece = &mut editor.pieces[index];
    piece.rotation = (piece.rotation + turn) & 3;
    piece.x += dx;
    piece.z += dz;
    piece.layer += dy;
    selection.sticky_key = Some(PieceKey { x: piece.x, z: piece.z, layer: piece.layer });
    *reload = ReloadRequest::FromEditor;
}

/// Turn a screen-space step (x right, y away from the camera) into a cell
/// step along the grid axis closest to it, for a camera at `yaw`.
fn view_to_cell_step(screen: Vec2, yaw: f32) -> (i32, i32) {
    if screen == Vec2::ZERO {
        return (0, 0);
    }
    // Camera forward and right on the ground plane, as world (X, Z).
    let forward = Vec2::new(-yaw.sin(), -yaw.cos());
    let right = Vec2::new(yaw.cos(), -yaw.sin());
    let world = right * screen.x + forward * screen.y;
    // Cell x runs along world +X; cell z runs along world -Z.
    if world.x.abs() >= world.y.abs() {
        (world.x.signum() as i32, 0)
    } else {
        (0, -(world.y.signum() as i32))
    }
}

// --- UI ----------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn menu_bar(
    mut contexts: EguiContexts,
    mut paths: ResMut<Paths>,
    mut reload: ResMut<ReloadRequest>,
    mut editor: Option<ResMut<Editor>>,
    mut status: ResMut<StatusMessage>,
    mut view: ResMut<ViewMode>,
    mut new_park: ResMut<NewParkDialog>,
    mut gap_view: ResMut<GapView>,
    mut prompt: ResMut<UnsavedPrompt>,
    mut exit: MessageWriter<AppExit>,
    mut pieces: ResMut<pieces_window::PiecesWindow>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    if let Some((theme, version)) = new_park_window(ctx, &mut new_park, &paths) {
        let action = Discard::New { theme, version };
        ask_or_discard(action, editor.as_deref(), &mut prompt, &mut paths, &mut reload, &mut exit);
    }
    unsaved_prompt(ctx, &mut prompt, editor.as_deref_mut(), &mut paths, &mut reload, &mut status, &mut exit);
    egui::TopBottomPanel::top("menu").show(ctx, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New Park...").clicked() {
                    new_park.open = true;
                    ui.close();
                }
                if ui.button("Open Park (.prk)...").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("THPS2 Custom Park", &["prk", "PRK"])
                        .pick_file()
                    {
                        let action = Discard::Open(p);
                        ask_or_discard(action, editor.as_deref(), &mut prompt, &mut paths, &mut reload, &mut exit);
                    }
                    ui.close();
                }
                if ui.button("Set THawk2.exe...").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Executable", &["exe", "EXE"])
                        .pick_file()
                    {
                        let action = Discard::SetExe(p);
                        ask_or_discard(action, editor.as_deref(), &mut prompt, &mut paths, &mut reload, &mut exit);
                    }
                    ui.close();
                }
                if ui.button("Set Data Folder...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        let action = Discard::SetDataDir(p);
                        ask_or_discard(action, editor.as_deref(), &mut prompt, &mut paths, &mut reload, &mut exit);
                    }
                    ui.close();
                }
                ui.separator();
                // Throw away unsaved edits and read the park's file again.
                let saved = editor.as_deref().and_then(|e| e.source.clone());
                if ui
                    .add_enabled(saved.is_some(), egui::Button::new("Revert to Saved"))
                    .clicked()
                {
                    if let Some(saved) = saved {
                        let action = Discard::Revert(saved);
                        ask_or_discard(action, editor.as_deref(), &mut prompt, &mut paths, &mut reload, &mut exit);
                    }
                    ui.close();
                }
                let can_save = editor.is_some();
                let save = ui.add_enabled(can_save, egui::Button::new("Save")).clicked();
                let save_as = ui.add_enabled(can_save, egui::Button::new("Save As...")).clicked();
                if save || save_as {
                    if let Some(ref mut editor) = editor {
                        save_park(editor, &mut paths, &mut status, save_as);
                    }
                    ui.close();
                }
            });
            ui.menu_button("Pieces", |ui| {
                if ui.button("Custom Pieces...").clicked() {
                    pieces.open = true;
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                if ui.checkbox(&mut view.textured, "Textures").changed() {
                    *reload = ReloadRequest::FromEditor;
                }
                ui.checkbox(&mut gap_view.show, "Gaps");
            });
            ui.menu_button("Edit", |ui| {
                let (can_undo, can_redo) = editor
                    .as_deref()
                    .map(|e| (!e.undo.is_empty(), !e.redo.is_empty()))
                    .unwrap_or((false, false));
                if ui
                    .add_enabled(can_undo, egui::Button::new("Undo").shortcut_text("Ctrl+Z"))
                    .clicked()
                {
                    if let Some(ref mut editor) = editor {
                        if editor.undo() {
                            *reload = ReloadRequest::FromEditor;
                        }
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(can_redo, egui::Button::new("Redo").shortcut_text("Ctrl+Y"))
                    .clicked()
                {
                    if let Some(ref mut editor) = editor {
                        if editor.redo() {
                            *reload = ReloadRequest::FromEditor;
                        }
                    }
                    ui.close();
                }
            });
        });
    });
}

/// The game lists parks by their `.PRK` extension; add it when the name
/// typed in the save dialog has none.
fn with_prk_extension(path: PathBuf) -> PathBuf {
    let has = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("prk"));
    if has {
        path
    } else {
        let mut name = path.into_os_string();
        name.push(".PRK");
        PathBuf::from(name)
    }
}

/// File > Save (or Save As): writes the park, asking for a file when it has
/// none yet or `save_as` is set. True when it was saved.
fn save_park(editor: &mut Editor, paths: &mut Paths, status: &mut StatusMessage, save_as: bool) -> bool {
    // A new park has no file yet: Save asks for one too.
    let target = if save_as || editor.source.is_none() {
        rfd::FileDialog::new()
            .add_filter("THPS2 Custom Park", &["prk", "PRK"])
            .set_file_name(with_prk_extension(editor.display_name().into()).to_string_lossy())
            .save_file()
            .map(with_prk_extension)
    } else {
        editor.source.clone()
    };
    let Some(path) = target else { return false };
    match save_editor(editor, &path) {
        Ok(()) => {
            status.0 = format!("Saved {}", path.display());
            editor.source = Some(path.clone());
            // Remember it for next time.
            paths.prk = Some(path);
            true
        }
        Err(e) => {
            status.0 = format!("save error: {e:#}");
            false
        }
    }
}

/// Does `action` at once when nothing would be lost, else holds it for the
/// unsaved-changes prompt.
fn ask_or_discard(
    action: Discard,
    editor: Option<&Editor>,
    prompt: &mut UnsavedPrompt,
    paths: &mut Paths,
    reload: &mut ReloadRequest,
    exit: &mut MessageWriter<AppExit>,
) {
    if editor.is_some_and(|e| e.dirty) {
        prompt.pending = Some(action);
    } else {
        discard(action, paths, reload, exit);
    }
}

/// Does `action`, unsaved edits or not.
fn discard(action: Discard, paths: &mut Paths, reload: &mut ReloadRequest, exit: &mut MessageWriter<AppExit>) {
    match action {
        Discard::Open(path) | Discard::Revert(path) => {
            paths.prk = Some(path);
            *reload = ReloadRequest::FromDisk;
        }
        Discard::SetExe(path) => {
            paths.exe = Some(path);
            *reload = ReloadRequest::FromDisk;
        }
        Discard::SetDataDir(path) => {
            paths.data_dir = Some(path);
            *reload = ReloadRequest::FromDisk;
        }
        Discard::New { theme, version } => *reload = ReloadRequest::New { theme, version },
        Discard::Quit => {
            exit.write(AppExit::Success);
        }
    }
}

/// The unsaved-changes prompt: Save, Don't Save or Cancel (Revert or Cancel
/// for File > Revert to Saved, where losing the edits is the point).
fn unsaved_prompt(
    ctx: &egui::Context,
    prompt: &mut UnsavedPrompt,
    editor: Option<&mut Editor>,
    // Borrowed as the resource, not as `&mut Paths`: this runs every frame,
    // and turning it into `&mut Paths` marks the paths changed, which
    // rewrites the saved paths file each frame.
    paths: &mut ResMut<Paths>,
    reload: &mut ReloadRequest,
    status: &mut StatusMessage,
    exit: &mut MessageWriter<AppExit>,
) {
    let Some(action) = prompt.pending.clone() else { return };
    let Some(editor) = editor else {
        // No park, nothing to lose.
        prompt.pending = None;
        discard(action, paths, reload, exit);
        return;
    };
    let name = editor.display_name();
    let revert = matches!(action, Discard::Revert(_));
    let (mut save, mut drop, mut cancel) = (false, false, false);
    let modal = egui::Modal::new(egui::Id::new("unsaved_changes")).show(ctx, |ui| {
        ui.set_width(340.0);
        ui.heading("Unsaved Changes");
        ui.add_space(4.0);
        if revert {
            ui.label(format!("Throw away your changes to {name} and go back to the saved file?"));
        } else {
            ui.label(format!("Save your changes to {name} before {}?", action.doing()));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if revert {
                drop = ui.button("Revert").clicked();
            } else {
                save = ui.button("Save").clicked();
                drop = ui.button("Don't Save").clicked();
            }
            cancel = ui.button("Cancel").clicked();
        });
    });
    // Escape or a click outside cancels.
    cancel |= modal.should_close();
    if save {
        // Saving can fail, or the file dialog be cancelled: then the prompt stays.
        if save_park(editor, paths, status, false) {
            prompt.pending = None;
            discard(action, paths, reload, exit);
        }
    } else if drop {
        prompt.pending = None;
        discard(action, paths, reload, exit);
    } else if cancel {
        prompt.pending = None;
    }
}

/// The window's close button: quits, or asks first when there are unsaved
/// changes.
fn on_close_requested(
    mut requests: MessageReader<bevy::window::WindowCloseRequested>,
    editor: Option<Res<Editor>>,
    mut prompt: ResMut<UnsavedPrompt>,
    mut paths: ResMut<Paths>,
    mut reload: ResMut<ReloadRequest>,
    mut exit: MessageWriter<AppExit>,
) {
    if requests.read().count() == 0 {
        return;
    }
    ask_or_discard(Discard::Quit, editor.as_deref(), &mut prompt, &mut paths, &mut reload, &mut exit);
}

/// Keeps the window's input method (IME) off, so Backspace and the arrow keys
/// work in text fields.
///
/// egui asks for the IME whenever a text field has focus. On Wayland (KDE at
/// least) the input method then takes over typing, and bevy_egui 0.37 tells
/// egui it started but never that it ended (its "disabled" check is
/// inverted). egui's text fields drop Backspace and the arrows while an IME
/// is active, so they stopped working once you typed. ParkEd's fields only
/// need plain typing, so the request is cleared before bevy_egui acts on it,
/// and the window never turns the IME on.
fn no_ime(mut outputs: Query<&mut bevy_egui::EguiOutput>) {
    for mut output in &mut outputs {
        output.platform_output.ime = None;
    }
}

fn save_editor(editor: &mut Editor, path: &std::path::Path) -> anyhow::Result<()> {
    let report = build_park(&editor.base, &editor.pieces, &editor.tables, &editor.shapes)
        .context("rebuilding park")?;
    if !report.errors.is_empty() {
        anyhow::bail!("cannot save: {} error(s): {}", report.errors.len(), report.errors.join("; "));
    }
    let bytes = report.park.to_bytes().context("serialising park")?;
    std::fs::write(path, &bytes).with_context(|| format!("writing {}", path.display()))?;
    editor.base = report.park.clone();
    editor.last_report = Some(report);
    editor.dirty = false;
    Ok(())
}

fn info_panel(
    mut contexts: EguiContexts,
    paths: Res<Paths>,
    status: Res<StatusMessage>,
    mut editor: Option<ResMut<Editor>>,
    selection: Res<Selection>,
    mut gap_view: ResMut<GapView>,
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
                    editor.display_name(),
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
                if let Some(note) = &editor.texture_note {
                    ui.colored_label(egui::Color32::YELLOW, note);
                }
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
            if let Some(editor) = editor.as_deref_mut() {
                ui.separator();
                gaps_list(ui, editor, &mut gap_view);
            }
            ui.separator();
            ui.label(
                "Left-click: select\nRight-drag: orbit\nMiddle-drag or Shift+right-drag: pan\nScroll: zoom\n\
                 R / Shift+R: rotate\nArrows: move (relative to view)\nQ/E (or PgUp/PgDn): layer\nDelete or X: remove\n\
                 Ctrl+Z / Ctrl+Y: undo / redo\nEsc: stop placing / cancel gap / deselect",
            );
            ui.separator();
            ui.heading("Selection");
            match selection.current.and_then(|e| q.get(e).ok()) {
                Some(info) => {
                    let kind = if info.is_floor { "floor (generated)" } else { "piece" };
                    ui.label(format!("Kind: {kind}"));
                    if let Some(editor) = editor.as_deref() {
                        let name = editor.tables.name(info.piece_id as u8, editor.base.theme);
                        ui.label(format!("Name: {name}"));
                    }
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

/// Right-hand list of placeable pieces. Picking one arms the brush.
#[allow(clippy::too_many_arguments)]
fn palette_panel(
    mut contexts: EguiContexts,
    editor: Option<Res<Editor>>,
    mut brush: ResMut<Brush>,
    mut focus: ResMut<UiFocus>,
    preview: Res<PreviewState>,
    mut gap_view: ResMut<GapView>,
    prompt: Res<UnsavedPrompt>,
    thumbs: Res<Thumbnails>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::SidePanel::right("palette")
        .default_width(280.0)
        .show(ctx, |ui| {
            ui.heading("Pieces");
            let Some(editor) = editor.as_deref() else {
                ui.label("Open a park to place pieces.");
                return;
            };
            match brush.piece {
                Some(id) => {
                    let name = editor.tables.name(id, editor.base.theme);
                    ui.label(format!("Placing: {name}"));
                    ui.label(format!("Rotation: {} quarter turn(s) (R)", brush.rotation));
                    if let Some(problem) = &preview.problem {
                        ui.colored_label(egui::Color32::LIGHT_RED, format!("Can't place here: {problem}"));
                    }
                    if ui.button("Stop placing (Esc)").clicked() {
                        brush.piece = None;
                    }
                }
                None => {
                    ui.label("Pick a piece, then click the park to place it.");
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.text_edit_singleline(&mut brush.filter);
            });
            let needle = brush.filter.to_lowercase();
            egui::ScrollArea::vertical().show(ui, |ui| {
                // The mod's custom pieces first, then the game's.
                let custom = |id: &u8| editor.custom_ids.contains(id);
                let mut heading = None;
                for (id, name) in editor.palette.iter().filter(|(id, _)| custom(id)).chain(editor.palette.iter().filter(|(id, _)| !custom(id))) {
                    if !needle.is_empty() && !name.to_lowercase().contains(&needle) {
                        continue;
                    }
                    if !editor.custom_ids.is_empty() && heading != Some(custom(id)) {
                        heading = Some(custom(id));
                        ui.strong(if custom(id) { "Custom pieces" } else { "Game pieces" });
                    }
                    let armed = brush.piece == Some(*id);
                    let text = format!("{name}  (0x{id:02x})");
                    let button = match thumbs.by_id.get(id) {
                        Some(&texture) => egui::Button::image_and_text(
                            egui::Image::new((texture, egui::vec2(THUMB_SHOWN, THUMB_SHOWN))),
                            text,
                        ),
                        None => egui::Button::new(text),
                    };
                    let button = button
                        .selected(armed)
                        .frame_when_inactive(false)
                        .min_size(egui::vec2(ui.available_width(), 0.0));
                    if ui.add(button).clicked() {
                        brush.piece = if armed { None } else { Some(*id) };
                        gap_view.creating = None;
                    }
                }
            });
        });
    // While the unsaved-changes prompt is up, the park takes no keys or clicks.
    let asking = prompt.pending.is_some();
    focus.keyboard = ctx.wants_keyboard_input() || asking;
    focus.pointer = ctx.is_pointer_over_area() || ctx.wants_pointer_input() || asking;
}

/// Render each palette piece into a small image when a park's meshes are
/// built, a batch at a time, removing each batch's cameras once it is done.
#[allow(clippy::too_many_arguments)]
fn build_thumbnails(
    mut commands: Commands,
    mut contexts: EguiContexts,
    mut thumbs: ResMut<Thumbnails>,
    render: Option<Res<PieceMeshes>>,
    editor: Option<Res<Editor>>,
    meshes: Res<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let rebuild = render.as_ref().is_some_and(|r| r.is_added());
    if rebuild || render.is_none() {
        // A new park, or none: the old thumbnails go.
        for image in std::mem::take(&mut thumbs.images) {
            contexts.remove_image(&image);
        }
        thumbs.by_id.clear();
        thumbs.queue.clear();
        thumbs.frames_left = 0;
        thumbs.warm = false;
        thumbs.material = None;
    }
    if let (Some(render), Some(editor), true) = (&render, &editor, rebuild) {
        queue_thumbnails(&mut thumbs, &mut contexts, render, editor, &meshes, &mut materials, &mut images);
    }

    thumbs.frames_left = thumbs.frames_left.saturating_sub(1);
    if thumbs.frames_left > 0 {
        return;
    }
    // The batch is done: the next one, if any.
    if !thumbs.entities.is_empty() {
        thumbs.warm = true;
    }
    for e in std::mem::take(&mut thumbs.entities) {
        commands.entity(e).despawn();
    }
    let Some(material) = thumbs.material.clone() else { return };
    let count = thumbs.queue.len().min(THUMB_BATCH);
    let batch: Vec<ThumbnailJob> = thumbs.queue.drain(..count).collect();
    for (i, job) in batch.into_iter().enumerate() {
        // Each piece and its camera have a layer of their own.
        let layer = RenderLayers::layer(i + 1);
        let piece = commands
            .spawn((
                Mesh3d(job.mesh),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                layer.clone(),
                NotShadowCaster,
                Pickable::IGNORE,
            ))
            .id();
        let camera = commands
            .spawn((
                Camera3d::default(),
                Camera {
                    target: RenderTarget::Image(job.image.into()),
                    // A little lighter than the panel, so dark rails still show.
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.24, 0.26, 0.30)),
                    order: -1 - i as isize,
                    ..default()
                },
                Projection::Perspective(PerspectiveProjection { fov: THUMB_FOV, ..default() }),
                Tonemapping::None,
                job.camera,
                layer,
            ))
            .id();
        thumbs.entities.extend([piece, camera]);
    }
    if count > 0 {
        thumbs.frames_left = if thumbs.warm { THUMB_FRAMES } else { THUMB_WARMUP_FRAMES };
    }
}

const THUMB_FOV: f32 = std::f32::consts::FRAC_PI_4;

/// An image and a framed view for every palette piece with a mesh.
fn queue_thumbnails(
    thumbs: &mut Thumbnails,
    contexts: &mut EguiContexts,
    render: &PieceMeshes,
    editor: &Editor,
    meshes: &Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) {
    // Unlit: the meshes carry the game's own shading in their colours.
    let base = render.textured.as_ref().and_then(|m| materials.get(m)).cloned();
    thumbs.material = Some(materials.add(StandardMaterial { unlit: true, ..base.unwrap_or_default() }));
    let (yaw, pitch) = (0.6_f32, 0.55_f32);
    let toward_eye = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos());
    for (id, _) in &editor.palette {
        let Some(mesh) = render.by_id.get(&(*id as u16)) else { continue };
        let Some(aabb) = meshes.get(mesh).and_then(|m| m.compute_aabb()) else { continue };
        let image = images.add(Image::new_target_texture(
            THUMB_SIZE,
            THUMB_SIZE,
            TextureFormat::Rgba8UnormSrgb,
        ));
        // Back off until the piece's bounding sphere fits the view.
        let centre = Vec3::from(aabb.center);
        let radius = Vec3::from(aabb.half_extents).length().max(0.01);
        let eye = centre + toward_eye * radius / (THUMB_FOV * 0.5).sin();
        thumbs.by_id.insert(*id, contexts.add_image(EguiTextureHandle::Strong(image.clone())));
        thumbs.images.push(image.clone());
        thumbs.queue.push(ThumbnailJob {
            mesh: mesh.clone(),
            image,
            camera: Transform::from_translation(eye).looking_at(centre, Vec3::Y),
        });
    }
}

/// Remember the chosen paths for the next run.
fn save_paths_on_change(paths: Res<Paths>, mut status: ResMut<StatusMessage>) {
    if !paths.is_changed() || paths.is_added() {
        return;
    }
    if let Err(e) = paths.save() {
        status.0 = format!("could not save paths: {e}");
    }
}

// --- Gaps ----------------------------------------------------------------------

/// The used gaps of the park as last built, with their record index.
fn used_gaps(editor: &Editor) -> Vec<(usize, parked_prk::ItemRecord)> {
    let park = editor.last_report.as_ref().map(|r| &r.park).unwrap_or(&editor.base);
    park.items
        .iter()
        .enumerate()
        .filter(|(_, item)| parked_prk::item_is_used(item))
        .map(|(i, item)| (i, *item))
        .collect()
}

/// Colour of a gap type, by its place in the game's list (Air, Rail, Manual,
/// Wallride).
fn gap_colour(editor: &Editor, number: u8) -> Color {
    let place = editor
        .gap_tables
        .as_ref()
        .and_then(|t| t.types.iter().position(|ty| ty.0 == number));
    match place {
        Some(0) => Color::srgb(0.3, 0.8, 1.0),
        Some(1) => Color::srgb(1.0, 0.6, 0.1),
        Some(2) => Color::srgb(0.3, 1.0, 0.4),
        Some(3) => Color::srgb(1.0, 0.3, 0.9),
        _ => Color::WHITE,
    }
}

fn gap_type_name(editor: &Editor, number: u8) -> String {
    editor
        .gap_tables
        .as_ref()
        .and_then(|t| t.type_name(number))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("type {number}"))
}

fn gap_points(editor: &Editor, index: u8) -> String {
    editor
        .gap_tables
        .as_ref()
        .and_then(|t| t.points.get(index as usize))
        .map(|p| p.to_string())
        .unwrap_or_else(|| format!("#{index}"))
}

/// Which side of its piece a gap end faces.
fn turn_name(turn: u8) -> &'static str {
    match turn & 3 {
        0 => "+X side",
        1 => "-Z side",
        2 => "-X side",
        _ => "+Z side",
    }
}

/// The bottom edge of a gap end's trigger wall, as two (x, z) points in game
/// units. Follows the game's `gap_compute_edges` (0x004410e0): the wall
/// stands on one side of the piece's footprint, turned by `turn`, and reaches
/// `before` and `after` cells past it.
fn gap_end_edge(end: &parked_prk::GapEnd, footprint: (i32, i32), size: (u32, u32)) -> [(i32, i32); 2] {
    let (w, d) = (footprint.0 * CELL_SIZE, footprint.1 * CELL_SIZE);
    let x = (end.x as i32 - size.0 as i32 / 2) * CELL_SIZE;
    let z = (size.1 as i32 / 2 - end.z as i32) * CELL_SIZE;
    let before = end.before as i32 * CELL_SIZE;
    let after = end.after as i32 * CELL_SIZE;
    match end.turn & 3 {
        0 => [(x + w, z - d - before), (x + w, z + after)],
        1 => [(x - after, z), (x + w + before, z)],
        2 => [(x, z - d - after), (x, z + before)],
        _ => [(x - before, z - d), (x + w + after, z - d)],
    }
}

/// Footprint of the piece a gap end sits on, turned; 1 x 1 if there is none.
fn end_footprint(editor: &Editor, end: &parked_prk::GapEnd) -> (i32, i32) {
    editor
        .pieces
        .iter()
        .find(|p| (p.x, p.z, p.layer) == (end.x as i32, end.z as i32, end.layer as i32))
        .and_then(|p| editor.shapes.get(&p.piece_id).map(|s| s.footprint(p.rotation)))
        .unwrap_or((1, 1))
}

/// Draw every used gap: each end as a wall on its piece's side (shorter than
/// the game's, which stands about 24 layers tall), and an arrow from the
/// first end to the second.
fn draw_gaps(
    editor: Option<Res<Editor>>,
    view: Res<GapView>,
    mut gizmos: Gizmos<GapGizmos>,
    mut selected_gizmos: Gizmos<SelectedGapGizmos>,
) {
    let Some(editor) = editor.as_deref() else { return };
    let Ok(size) = editor.base.size() else { return };
    // While making a gap, ring the piece already picked for the first end.
    if let Some(Some(key)) = view.creating {
        let end = parked_prk::GapEnd {
            x: key.x as u8,
            layer: key.layer as u8,
            z: key.z as u8,
            turn: 0,
            before: 0,
            after: 0,
        };
        let (w, d) = end_footprint(editor, &end);
        let x0 = (key.x - size.0 as i32 / 2) * CELL_SIZE;
        let z0 = (size.1 as i32 / 2 - key.z) * CELL_SIZE;
        let y = (key.layer * LAYER_HEIGHT) as f32 * SCENE_SCALE + 0.05;
        let p = |x: i32, z: i32| Vec3::new(x as f32 * SCENE_SCALE, y, z as f32 * SCENE_SCALE);
        let (x1, z1) = (x0 + w * CELL_SIZE, z0 - d * CELL_SIZE);
        selected_gizmos.linestrip([p(x0, z0), p(x1, z0), p(x1, z1), p(x0, z1), p(x0, z0)], Color::WHITE);
    }
    if !view.show {
        return;
    }
    const WALL: f32 = CELL_SIZE as f32 * SCENE_SCALE;
    for (index, item) in used_gaps(editor) {
        let colour = gap_colour(editor, parked_prk::item_gap_type(&item));
        let chosen = view.selected == Some(index);
        let mut centres = Vec::with_capacity(2);
        for e in 0..2 {
            let end = parked_prk::item_gap_end(&item, e);
            let [a, b] = gap_end_edge(&end, end_footprint(editor, &end), size);
            let y = (end.layer as i32 * LAYER_HEIGHT) as f32 * SCENE_SCALE + 0.03;
            let p = |(x, z): (i32, i32), up: f32| {
                Vec3::new(x as f32 * SCENE_SCALE, y + up, z as f32 * SCENE_SCALE)
            };
            let corners = [p(a, 0.0), p(b, 0.0), p(b, WALL), p(a, WALL), p(a, 0.0)];
            if chosen {
                selected_gizmos.linestrip(corners, colour);
                selected_gizmos.line(corners[0], corners[2], Color::WHITE);
                selected_gizmos.line(corners[1], corners[3], Color::WHITE);
            } else {
                gizmos.linestrip(corners, colour);
                gizmos.line(corners[0], corners[2], colour);
                gizmos.line(corners[1], corners[3], colour);
            }
            centres.push((corners[0] + corners[2]) * 0.5);
        }
        if chosen {
            selected_gizmos.arrow(centres[0], centres[1], Color::WHITE);
        } else {
            gizmos.arrow(centres[0], centres[1], colour.with_alpha(0.7));
        }
    }
}

/// Would a gap end with this turn and reach stay inside the park? The
/// in-game editor refuses a reach that runs off the grid (`adjust_gap`).
fn reach_fits(
    end: &parked_prk::GapEnd,
    footprint: (i32, i32),
    size: (u32, u32),
    turn: u8,
    before: u8,
    after: u8,
) -> bool {
    let (x, z) = (end.x as i32, end.z as i32);
    let (w, d) = footprint;
    let (gw, gd) = (size.0 as i32, size.1 as i32);
    let (b, a) = (before as i32, after as i32);
    match turn & 3 {
        0 => z + d + b <= gd && z - a >= 0,
        1 => x + w + b <= gw && x - a >= 0,
        2 => z - b >= 0 && z + d + a <= gd,
        _ => x - b >= 0 && x + w + a <= gw,
    }
}

/// The Gaps section of the left panel: every used gap; picking one
/// highlights it in the park and opens its settings.
fn gaps_list(ui: &mut egui::Ui, editor: &mut Editor, view: &mut GapView) {
    let gaps = used_gaps(editor);
    ui.heading(format!("Gaps ({}/{})", gaps.len(), parked_prk::NUM_ITEMS));
    match view.creating {
        Some(first) => {
            ui.colored_label(
                egui::Color32::LIGHT_BLUE,
                if first.is_none() {
                    "Click the piece for the first end."
                } else {
                    "Click the piece for the second end."
                },
            );
            if ui.button("Cancel (Esc)").clicked() {
                view.creating = None;
            }
        }
        None => {
            let free = editor.free_gap().is_some();
            let button = ui
                .add_enabled(free, egui::Button::new("New gap"))
                .on_disabled_hover_text("A park holds at most 10 gaps.");
            if button.clicked() {
                view.creating = Some(None);
                view.selected = None;
            }
        }
    }
    if gaps.is_empty() {
        ui.label("No gaps in this park.");
        return;
    }
    for (index, item) in &gaps {
        let label = format!(
            "{}  ({}, {})",
            parked_prk::item_name(item),
            gap_type_name(editor, parked_prk::item_gap_type(item)),
            gap_points(editor, parked_prk::item_points_index(item)),
        );
        let chosen = view.selected == Some(*index);
        let swatch = gap_colour(editor, parked_prk::item_gap_type(item)).to_srgba();
        ui.horizontal(|ui| {
            ui.colored_label(
                egui::Color32::from_rgb(
                    (swatch.red * 255.0) as u8,
                    (swatch.green * 255.0) as u8,
                    (swatch.blue * 255.0) as u8,
                ),
                "\u{25a0}",
            );
            if ui.selectable_label(chosen, label).clicked() {
                view.selected = if chosen { None } else { Some(*index) };
                view.name_edit = None;
            }
        });
        if chosen {
            egui::Frame::group(ui.style()).show(ui, |ui| gap_settings(ui, editor, view, *index, item));
        }
    }
}

/// The settings of one gap: name, type, points, each end's side and reach,
/// and Delete. Every change is an undo step.
fn gap_settings(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    view: &mut GapView,
    index: usize,
    item: &parked_prk::ItemRecord,
) {
    // Name: typed into a buffer, kept when the field is left or Enter pressed.
    ui.horizontal(|ui| {
        ui.label("Name:");
        if view.name_edit.as_ref().is_none_or(|(i, _)| *i != index) {
            view.name_edit = Some((index, parked_prk::item_name(item)));
        }
        let (_, text) = view.name_edit.as_mut().unwrap();
        let response = ui.add(
            egui::TextEdit::singleline(text)
                .char_limit(parked_prk::GAP_NAME_MAX)
                .desired_width(170.0),
        );
        if response.lost_focus() && *text != parked_prk::item_name(item) {
            let name = text.clone();
            editor.edit_gap(index, |it| parked_prk::set_item_name(it, &name));
            view.name_edit = None;
        }
    });

    let tables = editor.gap_tables.clone();
    if let Some(tables) = &tables {
        let current = parked_prk::item_gap_type(item);
        ui.horizontal_wrapped(|ui| {
            ui.label("Type:");
            for (number, name) in &tables.types {
                if ui.selectable_label(current == *number, name).clicked() && current != *number {
                    let n = *number;
                    editor.edit_gap(index, |it| parked_prk::set_gap_type(it, n));
                }
            }
        });
        let points = parked_prk::item_points_index(item);
        ui.horizontal(|ui| {
            ui.label("Points:");
            let shown = tables.points.get(points as usize).map(|p| p.to_string()).unwrap_or_default();
            egui::ComboBox::from_id_salt(("gap_points", index))
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for (k, value) in tables.points.iter().enumerate() {
                        if ui.selectable_label(points as usize == k, value.to_string()).clicked()
                            && points as usize != k
                        {
                            editor.edit_gap(index, |it| parked_prk::set_points_index(it, k as u8));
                        }
                    }
                });
        });
    } else {
        ui.label("(Gap types and points could not be read from THawk2.exe.)");
    }

    let Ok(size) = editor.base.size() else { return };
    for e in 0..2 {
        let end = parked_prk::item_gap_end(item, e);
        let footprint = end_footprint(editor, &end);
        ui.separator();
        ui.label(format!("End {}: cell ({}, {}), layer {}", e + 1, end.x, end.z, end.layer));
        ui.horizontal(|ui| {
            ui.label("Side:");
            for turn in 0..4u8 {
                let label = turn_name(turn).trim_end_matches(" side");
                if ui.selectable_label(end.turn == turn, label).clicked() && end.turn != turn {
                    // Like the game, a new side starts with no reach.
                    editor.edit_gap(index, |it| parked_prk::set_gap_end_shape(it, e, turn, 0, 0));
                }
            }
        });
        for (label, is_before) in [("Reach one way:", true), ("Reach other way:", false)] {
            ui.horizontal(|ui| {
                ui.label(label);
                for r in 0..=3u8 {
                    let (b, a) = if is_before { (r, end.after) } else { (end.before, r) };
                    let current = if is_before { end.before } else { end.after };
                    let fits = reach_fits(&end, footprint, size, end.turn, b, a);
                    let button = ui.add_enabled(
                        fits || current == r,
                        egui::Button::selectable(current == r, r.to_string()),
                    );
                    if button.clicked() && current != r {
                        editor.edit_gap(index, |it| parked_prk::set_gap_end_shape(it, e, end.turn, b, a));
                    }
                }
            });
        }
    }
    ui.separator();
    if ui.button("Delete gap").clicked() {
        editor.delete_gap(index);
        view.selected = None;
        view.name_edit = None;
    }
}

/// Dev aid: with `PARKED_SCREENSHOT=<file.png>` set, save a screenshot once a
/// park has been on screen for a moment, then quit.
fn dev_screenshot(
    mut commands: Commands,
    editor: Option<Res<Editor>>,
    mut frames: Local<u32>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(path) = std::env::var_os("PARKED_SCREENSHOT") else { return };
    if editor.is_none() {
        return;
    }
    *frames += 1;
    if *frames == 60 {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(PathBuf::from(path)));
    } else if *frames == 120 {
        exit.write(AppExit::Success);
    }
}

/// The File > New Park window: pick a theme and a size. The theme and size
/// (version) when Create is clicked.
fn new_park_window(ctx: &egui::Context, dialog: &mut NewParkDialog, paths: &Paths) -> Option<(u32, u32)> {
    if !dialog.open {
        return None;
    }
    let mut open = true;
    let mut create = false;
    let mut cancel = false;
    egui::Window::new("New Park")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            egui::Grid::new("new_park").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Theme:");
                egui::ComboBox::from_id_salt("theme")
                    .selected_text(parked_prk::THEME_NAMES[dialog.theme as usize])
                    .show_ui(ui, |ui| {
                        for (i, name) in parked_prk::THEME_NAMES.iter().enumerate() {
                            ui.selectable_value(&mut dialog.theme, i as u32, *name);
                        }
                    });
                ui.end_row();

                ui.label("Size:");
                let label = |v: u32| {
                    parked_prk::park_size(v)
                        .map(|(w, d)| format!("{w} x {d}"))
                        .unwrap_or_default()
                };
                egui::ComboBox::from_id_salt("size")
                    .selected_text(label(dialog.version))
                    .show_ui(ui, |ui| {
                        let mut v = 0;
                        while parked_prk::park_size(v).is_some() {
                            ui.selectable_value(&mut dialog.version, v, label(v));
                            v += 1;
                        }
                    });
                ui.end_row();
            });

            if paths.exe.is_none() {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Set THawk2.exe first (File \u{2192} Set THawk2.exe).",
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                create = ui
                    .add_enabled(paths.exe.is_some(), egui::Button::new("Create"))
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
    dialog.open = open && !create && !cancel;
    create.then_some((dialog.theme, dialog.version))
}

#[cfg(test)]
mod tests {
    use super::view_to_cell_step;
    use bevy::math::Vec2;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn save_names_get_the_prk_extension() {
        use super::with_prk_extension;
        use std::path::PathBuf;
        assert_eq!(with_prk_extension("a/mine3".into()), PathBuf::from("a/mine3.PRK"));
        assert_eq!(with_prk_extension("a/mine.prk".into()), PathBuf::from("a/mine.prk"));
        assert_eq!(with_prk_extension("a/my.park".into()), PathBuf::from("a/my.park.PRK"));
    }

    #[test]
    fn panning_moves_the_park_with_the_pointer() {
        use super::pan_offset;
        // yaw 0: screen right is world +X, so dragging right moves the focus to -X.
        let o = pan_offset(Vec2::new(10.0, 0.0), 0.0, 100.0);
        assert!(o.x < 0.0 && o.y == 0.0 && o.z.abs() < 1e-6);
        // Dragging down pulls the park closer: the focus moves away from the camera (-Z).
        let o = pan_offset(Vec2::new(0.0, 10.0), 0.0, 100.0);
        assert!(o.z < 0.0 && o.x.abs() < 1e-6);
        // Further away, the same drag covers more ground.
        assert!(pan_offset(Vec2::new(10.0, 0.0), 0.0, 200.0).length() > pan_offset(Vec2::new(10.0, 0.0), 0.0, 100.0).length());
    }

    #[test]
    fn arrows_follow_the_view() {
        let up = Vec2::new(0.0, 1.0);
        let right = Vec2::new(1.0, 0.0);
        // yaw 0: camera on +Z looking -Z; away is world -Z, i.e. cell +z.
        assert_eq!(view_to_cell_step(up, 0.0), (0, 1));
        assert_eq!(view_to_cell_step(right, 0.0), (1, 0));
        // Turned a quarter: camera on +X looking -X; away is cell -x.
        assert_eq!(view_to_cell_step(up, FRAC_PI_2), (-1, 0));
        assert_eq!(view_to_cell_step(right, FRAC_PI_2), (0, 1));
        // Close to an axis snaps to it.
        assert_eq!(view_to_cell_step(up, 0.3), (0, 1));
        assert_eq!(view_to_cell_step(Vec2::ZERO, 1.0), (0, 0));
    }
}
