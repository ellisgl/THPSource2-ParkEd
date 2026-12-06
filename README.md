# THPSource2 ParkEd

A standalone, modernized reimplementation of the THPS2 in-game park editor.
Targets Linux and Windows.

## Status

Workspace skeleton only. No implementation yet.

## Layout

- `crates/parked-prk` — `.prk` file format and layout math (engine-agnostic).
- `crates/parked-data` — reads piece tables from `THawk2.exe` and piece meshes
  from `SKED<n>.PSX`.
- `crates/parked-core` — editor model: scene, placement rules, budget, gaps,
  undo/redo. Engine-agnostic.
- `crates/parked-cli` — headless validate/convert tool.
- `crates/parked-app` — Bevy + egui GUI.

The user must supply their own THPS2 installation (executable and `SKED*.PSX`
data files) for piece tables and meshes. None of that content ships with this
project.

## Build

```sh
cargo check --workspace
```
