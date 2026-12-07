//! Dev tool: build a THPSource2 mod that adds a .glb's pieces to the park
//! editor, for trying new pieces in the game.
//!
//! Usage: build_test_mod <game data folder> <pieces.glb> <THawk2.exe> <mod folder>
//!
//! The game data folder holds SKED1.PSX .. SKED4.PSX and SKED1_L.PSX ..
//! SKED4_L.PSX. The mod folder gets mod.ini and Data\ with the four theme
//! libraries, their texture libraries and CustomPieces.ini.

use std::path::{Path, PathBuf};

use parked_data::custom_pieces::{free_ids, free_positions, CustomPiece, CustomPieceTable, FILE_NAME};
use parked_data::piece_build::{add_pieces, add_textures};
use parked_data::{PieceTables, PsxFile};

fn find(dir: &Path, name: &str) -> PathBuf {
    std::fs::read_dir(dir)
        .expect("the game data folder")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .unwrap_or_else(|| panic!("{name} is not in {}", dir.display()))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, data, glb, exe, out] = args.as_slice() else {
        eprintln!("usage: build_test_mod <game data folder> <pieces.glb> <THawk2.exe> <mod folder>");
        std::process::exit(2);
    };
    let (data, out) = (Path::new(data), Path::new(out));
    let import = parked_import::import_path(Path::new(glb)).expect("the .glb");
    for w in &import.warnings {
        eprintln!("warning: {w}");
    }
    let retail = PieceTables::from_exe(exe).expect("THawk2.exe");
    std::fs::create_dir_all(out.join("Data")).unwrap();

    let mut ids = None;
    for theme in 1..=4 {
        let mut library = PsxFile::from_path(find(data, &format!("SKED{theme}.PSX"))).unwrap();
        let mut textures = PsxFile::from_path(find(data, &format!("SKED{theme}_L.PSX"))).unwrap();
        add_textures(&mut textures, &import.textures).expect("the textures");
        let added = add_pieces(&mut library, &import.pieces).expect("the pieces");
        assert!(ids.as_ref().is_none_or(|i| i == &added), "the themes gave different ids");
        library.save(out.join(format!("Data/SKED{theme}.PSX"))).unwrap();
        textures.save(out.join(format!("Data/SKED{theme}_L.PSX"))).unwrap();
        ids = Some(added);
    }
    let ids = ids.unwrap();

    let mut table = CustomPieceTable { category: "Test".into(), pieces: Vec::new() };
    for (piece, id) in import.pieces.iter().zip(&ids) {
        let id = u8::try_from(*id).expect("an id below 256");
        assert!(free_ids(&retail, &table.pieces).contains(&id), "id {id:#x} is taken");
        let position = free_positions(&retail, &table.pieces)[0];
        let name: String = piece.name.chars().filter(|c| (' '..='~').contains(c)).take(31).collect();
        table.pieces.push(CustomPiece { id, position, kind: 0, name });
    }
    let errors = table.validate(&retail);
    assert!(errors.is_empty(), "{errors:?}");
    std::fs::write(out.join("Data").join(FILE_NAME), table.to_ini()).unwrap();
    std::fs::write(out.join("mod.ini"), "[Mod]\nName = ParkEd test pieces\n").unwrap();
    for p in &table.pieces {
        println!("{:<24} id 0x{:02x}  position 0x{:02x}", p.name, p.id, p.position);
    }
}
