# THPSource2 ParkEd

A standalone park editor for Tony Hawk's Pro Skater 2 custom parks (`.prk`
files), written in Rust. It does what the game's built-in park editor does,
in a desktop window with a free camera, mouse placement and undo. Parks it
saves load and play in the game.

Targets Linux and Windows.

## You need your own copy of THPS2

ParkEd reads the piece tables and gap tables from the game's `THawk2.exe`,
and the piece models and textures from its `SKED<n>.PSX` files. None of the
game's files ship with this project. On first run, point ParkEd at them with
**File > Set THawk2.exe** and **File > Set Data Folder** (the folder holding
the `SKED` files). ParkEd remembers both, and the last park you opened, in
`parked/paths.txt` under your config folder (`~/.config` on Linux).

## What it does

- **Parks:** open, create (any theme and size), save, save as, and revert to
  the saved file. It asks before throwing away unsaved changes.
- **Pieces:** a searchable palette of the theme's pieces, each with a small
  picture of the piece. Click to place, with a preview that turns red where
  a piece can't go. Select, move, raise, lower, rotate and delete pieces.
  Undo and redo.
- **Gaps:** see a park's gaps drawn in the scene, edit a gap's name, type,
  points and reach, make new gaps by clicking the two pieces they join, and
  delete them.
- **Custom pieces:** make new pieces in Blender and add them to a
  THPSource2 mod (Pieces → Custom Pieces). See
  [docs/CUSTOM_PIECES.md](docs/CUSTOM_PIECES.md).
- **View:** the park drawn with the game's own textures, or flat-shaded.

## Controls

| Input | Action |
|---|---|
| Left click | Select a piece, or place the palette's piece |
| Right drag | Orbit the camera |
| Middle drag or Shift + right drag | Pan the camera |
| Mouse wheel | Zoom |
| Arrow keys | Move the selected piece, relative to the view |
| E / Page Up, Q / Page Down | Raise or lower the selected piece a layer |
| R, Shift+R | Rotate the selected piece (or the palette's piece) |
| Delete or X | Delete the selected piece |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Escape | Cancel gap making, drop the palette's piece, or clear the selection |

## Build and run

```sh
cargo run -p parked-app --release
```

The app also takes `--prk <file>`, `--exe <THawk2.exe>` and
`--data-dir <folder>`, which win over the saved paths.

## Releases

Linux and Windows downloads are on the
[Releases](https://github.com/ellisgl/THPSource2-ParkEd/releases) page. To
make one, set the workspace `version` in `Cargo.toml`, merge that to `main`,
then tag it:

```sh
git tag v0.1.0
git push origin v0.1.0
```

The Release workflow checks that the tag matches the version, builds both
platforms, and publishes them with a `SHA256SUMS` file.

## Layout

- `crates/parked-prk`: the `.prk` file format and layout math (engine-agnostic).
- `crates/parked-data`: reads piece and gap tables from `THawk2.exe`, and
  piece meshes and textures from `SKED<n>.PSX`. Writes new pieces into
  them, and a mod's `CustomPieces.ini`.
- `crates/parked-core`: the editor model: piece kinds, placement and how a
  park is built from its pieces. Engine-agnostic.
- `crates/parked-import`: turns glTF models (`.glb`) into new pieces, and
  builds a THPSource2 mod from them.
- `crates/parked-app`: the Bevy + egui editor.
- `crates/parked-cli`: a placeholder for a headless validate and convert tool
  (not written yet).

## License

BSD 3-Clause. See [LICENSE](LICENSE).
