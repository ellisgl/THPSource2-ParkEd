# Makes sample_pieces.glb, the importer's test file:
#   blender --background --factory-startup --python make_sample_pieces.py -- sample_pieces.glb
# Builds the sample pieces and exports them as a .glb (Blender's defaults).
import bpy, bmesh, sys

out = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)

def checker(name, size, a, b):
    img = bpy.data.images.new(name, size, size, alpha=True)
    px = []
    for y in range(size):
        for x in range(size):
            c = a if ((x // 4) + (y // 4)) % 2 == 0 else b
            px += c
    img.pixels = px
    img.pack()
    return img

def material(name, img=None, colour=(1, 1, 1, 1)):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    bsdf = m.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = colour
    if img:
        tex = m.node_tree.nodes.new("ShaderNodeTexImage")
        tex.image = img
        m.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    return m

def piece(name, verts, faces, mat, location):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    me.update()
    bm = bmesh.new(); bm.from_mesh(me)
    uv = bm.loops.layers.uv.new("UVMap")
    for f in bm.faces:
        for i, loop in enumerate(f.loops):
            loop[uv].uv = [(0, 0), (1, 0), (1, 1), (0, 1)][i % 4]
    bm.normal_update()
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(me); bm.free()
    me.materials.append(mat)
    ob = bpy.data.objects.new(name, me)
    ob.location = location
    bpy.context.scene.collection.objects.link(ob)
    return ob

w, h = 1.7, 1.7  # half a cell wide (3.4 m cell), one layer tall
box_v = [(-w, -w, 0), (w, -w, 0), (w, w, 0), (-w, w, 0), (-w, -w, h), (w, -w, h), (w, w, h), (-w, w, h)]
box_f = [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)]
img = checker("parked_checker", 32, (0.8, 0.2, 0.1, 1), (0.9, 0.9, 0.9, 1))
piece("Block", box_v, box_f, material("Block", img), (0, 0, 0))

# A wedge rising toward +Y (Blender's back): a kicker. Its slope is ground and its upright back a wall
# (by their angles, as the retail kicker); the bottom points down and is not ground.
kick_v = [(-w, -w, 0), (w, -w, 0), (w, w, 0), (-w, w, 0), (w, w, h), (-w, w, h)]
kick_f = [(0, 3, 2, 1), (0, 1, 4, 5), (1, 2, 4), (2, 3, 5, 4), (3, 0, 5)]
piece("Kicker", kick_v, kick_f, material("Kicker", None, (0.2, 0.4, 0.8, 1)), (6, 0, 0))

bpy.ops.export_scene.gltf(filepath=out, export_format="GLB")
