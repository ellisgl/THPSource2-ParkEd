//! A mod's custom pieces as ParkEd keeps them, and the mod built from them.
//!
//! A mod folder for THPSource2 that adds pieces to the park editor holds:
//!
//! ```text
//! <mod>/mod.ini
//! <mod>/Data/CustomPieces.ini            the pieces, for the game
//! <mod>/Data/SKED1.PSX .. SKED4.PSX      the theme libraries, with the pieces' models
//! <mod>/Data/SKED1_L.PSX .. SKED4_L.PSX  the theme textures, with the pieces' textures
//! <mod>/ParkEd/pieces.ini                the pieces, for ParkEd (this module)
//! <mod>/ParkEd/*.glb                     copies of the models they came from
//! ```
//!
//! The files under `Data` are built: [`build_mod`] makes them from the game's
//! own libraries and the models under `ParkEd`, every time. A piece's model id
//! can change from one build to the next; its position, the byte a `.prk`
//! keeps, does not, so parks keep their pieces.
//!
//! `pieces.ini`:
//!
//! ```ini
//! [category]
//! name = My Pieces
//! [source]
//! file = ramps.glb
//! from = /home/me/blender/ramps.glb
//! [piece]
//! source = ramps.glb
//! object = Kicker
//! position = 0xce
//! kind = 0x00
//! name = Kicker
//! ```
//!
//! A `[source]` is a model file copied into the folder (`file`), and where it
//! was copied from (`from`), to copy it again when it changes. A `[piece]` is
//! one object at the top of a source's scene.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use parked_data::custom_pieces::{free_positions, CustomPiece, CustomPieceTable, DEFAULT_CATEGORY, FILE_NAME, MAX_NAME};
use parked_data::piece_build::{add_pieces, add_textures, Piece};
use parked_data::{PieceTables, PsxFile};

use crate::{import_path, Import, ImportError};

/// The folder in a mod that ParkEd keeps its pieces in.
pub const PROJECT_DIR: &str = "ParkEd";
/// The project's file in [`PROJECT_DIR`].
pub const PROJECT_FILE: &str = "pieces.ini";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The copy's file name in [`PROJECT_DIR`].
    pub file: String,
    /// Where it was copied from, if known.
    pub from: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPiece {
    /// A [`Source::file`].
    pub source: String,
    /// The object's name in the source.
    pub object: String,
    pub position: u8,
    pub kind: u8,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub category: String,
    pub sources: Vec<Source>,
    pub pieces: Vec<ProjectPiece>,
}

impl Default for Project {
    fn default() -> Self {
        Self { category: DEFAULT_CATEGORY.into(), sources: Vec::new(), pieces: Vec::new() }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("{0}: {1}")]
    Io(String, std::io::Error),
    #[error("{0}: {1}")]
    Import(String, ImportError),
    #[error("{} has mistakes: {}", PROJECT_FILE, .0.join("; "))]
    Parse(Vec<String>),
    #[error("{0}")]
    Build(String),
    #[error("{0} is not in the game's data folder")]
    MissingGameFile(String),
    #[error("the game would refuse the pieces: {}", .0.join("; "))]
    Invalid(Vec<String>),
    #[error("{0}: ParkEd takes .glb files (in Blender: File, Export, glTF 2.0, format glTF Binary)")]
    NotGlb(String),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> ProjectError + '_ {
    move |e| ProjectError::Io(path.display().to_string(), e)
}

/// A name the game takes: printable ASCII, at most [`MAX_NAME`] characters.
pub fn game_name(name: &str) -> String {
    let out: String = name.chars().filter(|c| (' '..='~').contains(c)).take(MAX_NAME).collect();
    let out = out.trim().to_string();
    if out.is_empty() { "Piece".into() } else { out }
}

fn number(text: &str) -> Option<u8> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

impl Project {
    /// The project's folder in a mod.
    pub fn dir(mod_dir: &Path) -> PathBuf {
        mod_dir.join(PROJECT_DIR)
    }

    /// Reads `<mod>/ParkEd/pieces.ini`; a mod without one has no pieces yet.
    pub fn load(mod_dir: &Path) -> Result<Self, ProjectError> {
        let path = Self::dir(mod_dir).join(PROJECT_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(ProjectError::Parse),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(io(&path)(e)),
        }
    }

    pub fn save(&self, mod_dir: &Path) -> Result<(), ProjectError> {
        let dir = Self::dir(mod_dir);
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let path = dir.join(PROJECT_FILE);
        std::fs::write(&path, self.to_ini()).map_err(io(&path))
    }

    /// Reads the file. Every mistake is returned, each with its line number.
    pub fn parse(text: &str) -> Result<Self, Vec<String>> {
        enum Section {
            None,
            Category,
            Source,
            Piece,
        }
        let mut out = Self::default();
        let mut errors = Vec::new();
        let mut section = Section::None;
        // Each piece's line, and which keys it had.
        let mut seen: Vec<(usize, [bool; 3])> = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let n = n + 1;
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = match name.trim().to_ascii_lowercase().as_str() {
                    "category" => Section::Category,
                    "source" => {
                        out.sources.push(Source { file: String::new(), from: None });
                        Section::Source
                    }
                    "piece" => {
                        out.pieces.push(ProjectPiece {
                            source: String::new(),
                            object: String::new(),
                            position: 0,
                            kind: 0,
                            name: String::new(),
                        });
                        seen.push((n, [false; 3]));
                        Section::Piece
                    }
                    other => {
                        errors.push(format!("line {n}: unknown section [{other}]"));
                        Section::None
                    }
                };
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                errors.push(format!("line {n}: expected key = value"));
                continue;
            };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            match (&section, key.as_str()) {
                (Section::Category, "name") => out.category = game_name(value),
                (Section::Source, "file") => out.sources.last_mut().expect("a source").file = value.into(),
                (Section::Source, "from") => out.sources.last_mut().expect("a source").from = Some(value.into()),
                (Section::Piece, _) => {
                    let piece = out.pieces.last_mut().expect("a piece");
                    let had = &mut seen.last_mut().expect("a piece").1;
                    match key.as_str() {
                        "source" => {
                            piece.source = value.into();
                            had[0] = true;
                        }
                        "object" => {
                            piece.object = value.into();
                            had[1] = true;
                        }
                        "name" => piece.name = game_name(value),
                        "position" | "kind" => match number(value) {
                            Some(v) if key == "position" => {
                                piece.position = v;
                                had[2] = true;
                            }
                            Some(v) => piece.kind = v,
                            None => errors.push(format!("line {n}: {key} must be a number from 0 to 0xff")),
                        },
                        _ => errors.push(format!("line {n}: unknown key '{key}' in [piece]")),
                    }
                }
                _ => errors.push(format!("line {n}: unknown key '{key}' here")),
            }
        }
        for (piece, (n, had)) in out.pieces.iter_mut().zip(&seen) {
            for (have, key) in had.iter().zip(["source", "object", "position"]) {
                if !have {
                    errors.push(format!("line {n}: the [piece] has no {key}"));
                }
            }
            if piece.name.is_empty() {
                piece.name = game_name(&piece.object);
            }
        }
        for (k, source) in out.sources.iter().enumerate() {
            if source.file.is_empty() {
                errors.push(format!("source {}: no file", k + 1));
            }
        }
        if errors.is_empty() { Ok(out) } else { Err(errors) }
    }

    pub fn to_ini(&self) -> String {
        let mut out = String::from("; ParkEd's custom pieces for this mod. ParkEd builds the mod's Data files from it.\n");
        let _ = writeln!(out, "[category]\nname = {}", self.category);
        for s in &self.sources {
            let _ = writeln!(out, "\n[source]\nfile = {}", s.file);
            if let Some(from) = &s.from {
                let _ = writeln!(out, "from = {}", from.display());
            }
        }
        for p in &self.pieces {
            let _ = writeln!(
                out,
                "\n[piece]\nsource = {}\nobject = {}\nposition = 0x{:02x}\nkind = 0x{:02x}\nname = {}",
                p.source, p.object, p.position, p.kind, p.name
            );
        }
        out
    }

    /// The pieces as the game's file names them, with `ids` for their models.
    fn table(&self, ids: &[u16]) -> CustomPieceTable {
        CustomPieceTable {
            category: self.category.clone(),
            pieces: self
                .pieces
                .iter()
                .zip(ids)
                .map(|(p, &id)| CustomPiece {
                    id: u8::try_from(id).unwrap_or(u8::MAX),
                    position: p.position,
                    kind: p.kind,
                    name: p.name.clone(),
                })
                .collect(),
        }
    }

    /// The positions free for a new piece, as [`free_positions`].
    fn free_positions(&self, retail: &PieceTables) -> Vec<u8> {
        let taken: Vec<CustomPiece> = self
            .pieces
            .iter()
            .map(|p| CustomPiece { id: 0, position: p.position, kind: 0, name: String::new() })
            .collect();
        free_positions(retail, &taken)
    }

    /// Copy a `.glb` into the project and add a piece for each of its objects
    /// the project lacks. A file that was added before (from the same place,
    /// or with the same name) is copied again: its pieces keep their
    /// positions, kinds and names, and pieces whose objects are gone from it
    /// are dropped. Returns what to tell the person.
    pub fn add_file(&mut self, mod_dir: &Path, path: &Path, retail: &PieceTables) -> Result<Vec<String>, ProjectError> {
        let is_glb = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb"));
        if !is_glb {
            return Err(ProjectError::NotGlb(path.display().to_string()));
        }
        let import = import_path(path).map_err(|e| ProjectError::Import(path.display().to_string(), e))?;
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let from = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let existing = self
            .sources
            .iter()
            .position(|s| s.from.as_deref() == Some(from.as_path()))
            .or_else(|| self.sources.iter().position(|s| s.file.eq_ignore_ascii_case(&file_name)));
        let file = match existing {
            Some(k) => {
                self.sources[k].from = Some(from);
                self.sources[k].file.clone()
            }
            None => {
                self.sources.push(Source { file: file_name.clone(), from: Some(from) });
                file_name
            }
        };
        let dir = Self::dir(mod_dir);
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let copy = dir.join(&file);
        if std::fs::canonicalize(&copy).ok() != std::fs::canonicalize(path).ok() {
            std::fs::copy(path, &copy).map_err(io(&copy))?;
        }

        let mut notes: Vec<String> = import.warnings.iter().map(|w| format!("{file}: {w}")).collect();
        let objects: Vec<&str> = import.pieces.iter().map(|p| p.name.as_str()).collect();
        let before = self.pieces.len();
        self.pieces.retain(|p| p.source != file || objects.contains(&p.object.as_str()));
        if self.pieces.len() < before {
            notes.push(format!("{file}: {} piece(s) whose objects are gone from it were removed", before - self.pieces.len()));
        }
        let mut added = 0;
        for object in objects {
            if self.pieces.iter().any(|p| p.source == file && p.object == object) {
                continue;
            }
            let Some(&position) = self.free_positions(retail).first() else {
                notes.push(format!("{file}: no free place in the piece list for {object}"));
                break;
            };
            self.pieces.push(ProjectPiece {
                source: file.clone(),
                object: object.into(),
                position,
                kind: 0,
                name: game_name(object),
            });
            added += 1;
        }
        notes.push(format!("{file}: {added} new piece(s), {} in all", self.pieces.iter().filter(|p| p.source == file).count()));
        Ok(notes)
    }

    /// Drop a source and its pieces. Its copy stays in the folder.
    pub fn remove_source(&mut self, file: &str) {
        self.sources.retain(|s| s.file != file);
        self.pieces.retain(|p| p.source != file);
    }
}

/// What a build made.
#[derive(Debug, Clone)]
pub struct Built {
    /// The game's file, as written (empty when there are no pieces).
    pub table: CustomPieceTable,
    /// What the models' import left out or changed.
    pub warnings: Vec<String>,
}

/// The file in `dir` named `name`, in any case (the game's files are upper case on disc).
pub fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.is_file() {
        return Some(exact);
    }
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// The files of a mod that [`build_mod`] writes, in `<mod>/Data`.
pub fn built_files() -> Vec<String> {
    let mut out = vec![FILE_NAME.to_string()];
    for theme in 1..=4 {
        out.push(format!("SKED{theme}.PSX"));
        out.push(format!("SKED{theme}_L.PSX"));
    }
    out
}

/// Build the mod's `Data` files from the game's own libraries in `data_dir`
/// and the project's models, and write them, with a `mod.ini` if the mod has
/// none. Nothing is written if anything fails. With no pieces, the built
/// files are removed, so the mod adds nothing.
pub fn build_mod(project: &Project, mod_dir: &Path, data_dir: &Path, retail: &PieceTables) -> Result<Built, ProjectError> {
    let out_dir = mod_dir.join("Data");
    if project.pieces.is_empty() {
        for name in built_files() {
            if let Some(path) = find_file(&out_dir, &name) {
                std::fs::remove_file(&path).map_err(io(&path))?;
            }
        }
        return Ok(Built { table: CustomPieceTable { category: project.category.clone(), pieces: Vec::new() }, warnings: Vec::new() });
    }

    // The models, each source read once.
    let dir = Project::dir(mod_dir);
    let mut imports: Vec<(String, Import)> = Vec::new();
    let mut warnings = Vec::new();
    for source in &project.sources {
        if !project.pieces.iter().any(|p| p.source == source.file) {
            continue;
        }
        let path = dir.join(&source.file);
        let import = import_path(&path).map_err(|e| ProjectError::Import(path.display().to_string(), e))?;
        warnings.extend(import.warnings.iter().map(|w| format!("{}: {w}", source.file)));
        imports.push((source.file.clone(), import));
    }
    let mut pieces: Vec<Piece> = Vec::new();
    let mut textures = Vec::new();
    for p in &project.pieces {
        let Some((_, import)) = imports.iter().find(|(f, _)| *f == p.source) else {
            return Err(ProjectError::Build(format!("{}: its source {} is not in {PROJECT_FILE}", p.name, p.source)));
        };
        let Some(piece) = import.pieces.iter().find(|m| m.name == p.object) else {
            return Err(ProjectError::Build(format!("{}: {} has no object named {:?}", p.name, p.source, p.object)));
        };
        // Model names are the source's and the object's, so two files may share object names.
        pieces.push(Piece { name: format!("{}/{}", p.source, p.object), faces: piece.faces.clone() });
    }
    for (_, import) in &imports {
        textures.extend(import.textures.iter().cloned());
    }

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut ids: Option<Vec<u16>> = None;
    for theme in 1..=4 {
        let name = format!("SKED{theme}.PSX");
        let textures_name = format!("SKED{theme}_L.PSX");
        let read = |name: &str| -> Result<PsxFile, ProjectError> {
            let path = find_file(data_dir, name).ok_or_else(|| ProjectError::MissingGameFile(name.into()))?;
            PsxFile::from_path(&path).map_err(|e| ProjectError::Build(format!("{}: {e}", path.display())))
        };
        let mut library = read(&name)?;
        let mut texture_library = read(&textures_name)?;
        add_textures(&mut texture_library, &textures).map_err(|e| ProjectError::Build(format!("{textures_name}: {e}")))?;
        let added = add_pieces(&mut library, &pieces).map_err(|e| ProjectError::Build(format!("{name}: {e}")))?;
        if ids.as_ref().is_some_and(|i| *i != added) {
            return Err(ProjectError::Build("the four themes' libraries gave the pieces different ids".into()));
        }
        ids = Some(added);
        let bytes = |psx: &PsxFile, name: &str| psx.to_bytes().map_err(|e| ProjectError::Build(format!("{name}: {e}")));
        files.push((name.clone(), bytes(&library, &name)?));
        files.push((textures_name.clone(), bytes(&texture_library, &textures_name)?));
    }
    let ids = ids.unwrap_or_default();
    if let Some(&id) = ids.iter().find(|&&id| id > u8::MAX as u16) {
        return Err(ProjectError::Build(format!("model id {id} is past what the game's tables hold")));
    }
    let table = project.table(&ids);
    let errors = table.validate(retail);
    if !errors.is_empty() {
        return Err(ProjectError::Invalid(errors));
    }
    files.push((FILE_NAME.into(), table.to_ini().into_bytes()));

    std::fs::create_dir_all(&out_dir).map_err(io(&out_dir))?;
    for (name, bytes) in files {
        // Replace a file of the same name in another case, so there is one of each.
        let path = find_file(&out_dir, &name).unwrap_or_else(|| out_dir.join(&name));
        std::fs::write(&path, bytes).map_err(io(&path))?;
    }
    let mod_ini = mod_dir.join("mod.ini");
    if !mod_ini.exists() {
        std::fs::write(&mod_ini, format!("[Mod]\nName = {}\n", project.category)).map_err(io(&mod_ini))?;
    }
    Ok(Built { table, warnings })
}

/// The mod's pieces as the game reads them, from `<mod>/Data/CustomPieces.ini`
/// (`None` when it has none).
pub fn read_built(mod_dir: &Path) -> Result<Option<CustomPieceTable>, ProjectError> {
    let Some(path) = find_file(&mod_dir.join("Data"), FILE_NAME) else { return Ok(None) };
    let text = std::fs::read_to_string(&path).map_err(io(&path))?;
    CustomPieceTable::parse(&text).map(Some).map_err(ProjectError::Parse)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parked_data::PieceRecord;

    fn retail() -> PieceTables {
        let records = (0..5u8)
            .map(|i| PieceRecord { index: i as usize, ids: [i, i + 0x10, i + 0x20, i + 0x30], name: format!("Piece {i}"), kind: 0 })
            .collect();
        PieceTables::new(records, vec![0, 1, 0xff, 2, 3, 4])
    }

    fn sample() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/sample_pieces.glb")
    }

    /// A fresh, empty folder of the test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("parked-project-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_file_reads_back_as_written() {
        let project = Project {
            category: "My Pieces".into(),
            sources: vec![Source { file: "ramps.glb".into(), from: Some("/somewhere/ramps.glb".into()) }],
            pieces: vec![ProjectPiece {
                source: "ramps.glb".into(),
                object: "Kicker".into(),
                position: 0xce,
                kind: 0x10,
                name: "Big Kicker".into(),
            }],
        };
        assert_eq!(Project::parse(&project.to_ini()), Ok(project));
    }

    #[test]
    fn mistakes_have_their_lines() {
        let errors = Project::parse("[piece]\nsource = a.glb\nposition = zz\n[other]\n").unwrap_err();
        assert!(errors.iter().any(|e| e.starts_with("line 3:")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("[other]")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("no object")), "{errors:?}");
    }

    #[test]
    fn names_are_ones_the_game_takes() {
        assert_eq!(game_name("  Kicker  "), "Kicker");
        assert_eq!(game_name("Rampe \u{e9}lev\u{e9}e"), "Rampe leve");
        assert_eq!(game_name(&"x".repeat(40)).len(), MAX_NAME);
        assert_eq!(game_name("\u{e9}"), "Piece");
    }

    #[test]
    fn adding_a_file_adds_its_objects_once() {
        let dir = scratch("add");
        let mut project = Project::default();
        let notes = project.add_file(&dir, &sample(), &retail()).unwrap();
        assert!(dir.join(PROJECT_DIR).join("sample_pieces.glb").is_file());
        let count = project.pieces.len();
        assert!(count >= 2, "{notes:?}");
        // After the retail list (6 long) first, then its hole.
        let positions: Vec<u8> = project.pieces.iter().map(|p| p.position).collect();
        assert_eq!(positions[..2], [6, 7]);

        // Again: nothing new, and the pieces keep what was changed.
        project.pieces[0].kind = 0x10;
        project.pieces[0].name = "Renamed".into();
        project.add_file(&dir, &sample(), &retail()).unwrap();
        assert_eq!(project.pieces.len(), count);
        assert_eq!(project.sources.len(), 1);
        assert_eq!((project.pieces[0].kind, project.pieces[0].name.as_str()), (0x10, "Renamed"));

        project.save(&dir).unwrap();
        assert_eq!(Project::load(&dir).unwrap(), project);
        project.remove_source("sample_pieces.glb");
        assert!(project.pieces.is_empty() && project.sources.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_glb_files() {
        let dir = scratch("glb");
        let err = Project::default().add_file(&dir, Path::new("pieces.gltf"), &retail()).unwrap_err();
        assert!(matches!(err, ProjectError::NotGlb(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mod_without_a_project_has_no_pieces() {
        let dir = scratch("none");
        assert_eq!(Project::load(&dir).unwrap(), Project::default());
        assert!(read_built(&dir).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole mod, from the game's own libraries. Runs when
    /// `PARKED_DATA_DIR` names the game's unpacked data folder and
    /// `PARKED_EXE` the retail `THawk2.exe`.
    #[test]
    fn builds_a_mod_the_game_takes() {
        let (Some(data), Some(exe)) = (std::env::var_os("PARKED_DATA_DIR"), std::env::var_os("PARKED_EXE")) else {
            return;
        };
        let retail = PieceTables::from_exe(&exe).unwrap();
        let dir = scratch("build");
        let mut project = Project { category: "Test".into(), ..Default::default() };
        project.add_file(&dir, &sample(), &retail).unwrap();
        let built = build_mod(&project, &dir, Path::new(&data), &retail).unwrap();
        assert_eq!(built.table.pieces.len(), project.pieces.len());
        for name in built_files() {
            assert!(dir.join("Data").join(&name).is_file(), "{name}");
        }
        assert!(dir.join("mod.ini").is_file());
        let back = read_built(&dir).unwrap().unwrap();
        assert_eq!(back, built.table);
        // The tables ParkEd reads parks with know the pieces at their positions.
        let tables = back.apply(&retail);
        for p in &back.pieces {
            assert_eq!(tables.translate(p.position, 0).unwrap(), p.id as u16);
        }
        // With no pieces, the mod adds nothing.
        project.pieces.clear();
        build_mod(&project, &dir, Path::new(&data), &retail).unwrap();
        assert!(read_built(&dir).unwrap().is_none());
        assert!(find_file(&dir.join("Data"), "SKED1.PSX").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
