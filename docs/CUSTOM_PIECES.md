# Custom pieces

ParkEd can add new pieces to the park editor: model them in Blender, export a `.glb`, and ParkEd builds them into a mod for THPSource2. Parks built with them play in THPSource2 with the mod turned on.

Custom pieces need **THPSource2**. The original PC game and other ports don't load them.

## Quick start

1. In Blender, model each piece as its own object, with its origin at the bottom centre of the piece (see [Modelling a piece](#modelling-a-piece)).
2. Export with **File → Export → glTF 2.0**. Set **Format** to **glTF Binary (.glb)** and leave the rest at its defaults.
3. In ParkEd, open **Pieces → Custom Pieces...**.
4. Click **Choose...** and pick a folder for the mod. Make a new, empty one in THPSource2's `Mods` folder (for example `Mods\My Pieces`).
5. Click **Add a .glb...** and pick your export. Each object becomes a piece, and the pieces appear at the top of the palette under **Custom pieces**.
6. Place them, and save the park.
7. In THPSource2, make sure the mod is on. Its `mod.ini` has `Enabled = 0` when it's off. The pieces are in the park editor, under the category you named.

When you change a model, export it again over the same file, then click **Update** beside it in the Custom Pieces window.

## Modelling a piece

### Size and units

One Blender metre is 100 game units.

| | Game units | Blender |
|---|---|---|
| A grid cell (width and depth) | 340 | 3.4 m |
| A layer (height) | 170 | 1.7 m |

A piece takes as many cells as its size covers, rounded down. A width of 3.4 m is one cell, and 6.8 m is two. Make a piece's footprint a whole number of cells, or very nearly (within 3 cm). A piece narrower than a cell gets no footprint and can't be placed properly.

The height is counted in layers only for **Solid** pieces (see [Kinds](#kinds)). Any other piece takes one layer, however tall it is.

### Origin, position and rotation

- **Origin.** The object's origin is the piece's origin: put it at the **bottom centre** of the footprint, as the game's own pieces have it. In Blender, set the origin first, then shape the mesh around it.
- **Position.** Where the object stands in the scene doesn't matter. Lay several pieces out side by side so they're easy to work on.
- **Rotation and scale.** The object's rotation and scale do apply. You don't need to apply them first.
- **Children.** An object's children are part of its piece. Only objects at the top of the scene become pieces.
- **Names.** A piece takes its object's name. You can rename it in ParkEd; names are at most 31 plain (ASCII) characters.

Blender's up (+Z) is the game's up. The glTF exporter's default **+Y Up** setting handles the conversion, so leave it on.

### Faces

- Faces are drawn and collide on their **front** side, so keep normals pointing out. In Blender, use **Mesh → Normals → Recalculate Outside**, and turn on **Face Orientation** in the viewport overlays to check: blue is the front, red the back.
- Quads and triangles are fine; larger polygons are split into triangles.
- Keep each piece under **255 vertices**. The game's pieces are simple, and a skater can't tell a bevel from a corner.
- No point may be more than 160 m from the origin.

### Colours and textures

- **Textures.** A material's **Base Color** image becomes a game texture. It can be at most **256 pixels** on a side. Small powers of two (32, 64, 128) look the most like the game's own.
- **Colour reduction.** The game uses 16 or 256 colours a texture, so ParkEd reduces each image to that. Flat, bold textures survive this best.
- **Untextured materials** get a plain white texture, tinted by the material's base colour.
- **Shading.** The base colour and any vertex colours shade the faces. The game takes one colour per face, the average of its corners.

## Surfaces

ParkEd gives every face a surface from its angle, the way the game's own pieces have them:

| Face | Surface |
|---|---|
| Steeper than 60° | A **wall**: the skater meets it side on, and can wall ride it |
| Facing down | Not ground: the skater can't land on it |
| Anything else | **Ground**, ridden at any angle, flat or sloped |

To change that for a set of faces, give them a material whose name contains one or more **tags** (for example `Coping [vert]`):

| Tag | Effect |
|---|---|
| `[floor]` | Ground, whatever the angle |
| `[wall]` | A wall, whatever the angle |
| `[vert]` | Ground the skater takes off from straight up, like the top of a quarter pipe |
| `[wallride]` | Can be wall ridden |
| `[nowallride]` | A wall without the wall ride |
| `[noskate]` | Not skateable |
| `[nocollide]` | The skater passes through it |
| `[invisible]` | Not drawn, but still solid (unless also `[nocollide]`) |

## Kinds

Each piece has a kind, which tells the park editor how to treat it. In the Custom Pieces window, click the hex number beside a piece to change it:

| Kind | Effect |
|---|---|
| **Solid** | Takes every layer it spans, like the risers and blocks. Turn it on for anything taller than a layer that should stack. |
| **No floor under it** | The park's floor isn't drawn under it on its layer. |
| **Sunken** | Above ground level, it has no floor under it (like the quarter pipes and kickers). |
| **Never hidden** | Its sides are never hidden by a neighbour's. |
| **No gap ends** | A gap can't start or end on it. |

New pieces start with none of these. Try **Solid** for blocks and risers, and **Sunken** for ramps.

## The Custom Pieces window

- **Mod folder** is the mod ParkEd saves the pieces to, and takes custom pieces from. **Don't use a mod** goes back to the game's pieces alone.
- **Category** is the heading the pieces go under in the game's park editor.
- **Models** are the `.glb` files you added:
  - **Update** copies a file again from where you added it from. New objects become pieces, and pieces whose objects are gone are removed.
  - **Remove** takes a file and its pieces out of the mod.
- **Pieces** shows each piece's name, kind, place and source:
  - **Place** is the piece's spot in the game's piece list. It's what a park file stores, and it never changes, so parks keep their pieces when the mod is rebuilt.

Every change saves to the mod straight away.

If you remove a piece that the open park uses, it is removed from the park too, and the status bar says how many. **File → Revert to Saved** brings them back.

## What's in the mod

```text
Mods\My Pieces\mod.ini                 the mod's name, and whether it's on
Mods\My Pieces\Data\CustomPieces.ini   the pieces, for the game
Mods\My Pieces\Data\SKED1.PSX ...      the four themes' piece libraries, with your pieces
Mods\My Pieces\Data\SKED1_L.PSX ...    the four themes' textures, with yours
Mods\My Pieces\ParkEd\pieces.ini       the pieces, for ParkEd
Mods\My Pieces\ParkEd\*.glb            copies of your models
```

ParkEd rebuilds everything under `Data` from the game's own files and the models under `ParkEd`. Don't edit those files by hand: the next change in ParkEd replaces them.

ParkEd won't edit a mod that has piece libraries it didn't make, so it can't overwrite them. It still uses that mod's pieces.

**Sharing.** The `Data` folder holds rebuilt copies of the game's own piece files, so don't share the mod as it is. Share your `.glb` files instead, and let others add them in their own ParkEd.

## Limits

- **Number of pieces.** A theme can have 250 models, and the game uses about 150 of them, so a mod can add **about 99 pieces**. Only one custom pieces mod can be on at a time.
- **One model for every theme.** A piece looks the same in all four themes.
- **Rotation.** Like every piece, custom pieces turn in quarter turns. A park file can't store any other angle, so build a 45° piece as its own model.
- **No rails yet.** The skater can't grind custom pieces yet.
