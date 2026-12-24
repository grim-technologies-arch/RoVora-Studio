# Runs a model script in Blender, then turns what it left in the scene into one GLB that Roblox can read.
# blender -b --factory-startup --disable-autoexec --python blender.py -- <job.json>
import json, os, runpy, struct, sys, traceback
import bpy
import numpy as np
from mathutils import Matrix

LIMIT = 20000
LONGEST = 600
job = json.load(open(sys.argv[sys.argv.index('--') + 1], encoding='utf-8'))


def answer(**result):
    with open(job['answer'], 'w', encoding='utf-8') as f:
        json.dump(result, f)


def build():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.context.scene.render.fps = 30
    if job['runner']:
        sys.argv = ['blender', '--', job['script'], *job['args']]
        path = job['runner']
    else:
        sys.argv = ['blender', '--', *job['args']]
        path = job['script']
    sys.path.insert(0, os.path.dirname(path))
    try:
        runpy.run_path(path, run_name='__main__')
    except SystemExit as e:
        if e.code not in (None, 0):
            raise RuntimeError(f'The script stopped with {e.code}')


def clips():
    """Every animation: (name, first frame, last frame, a function that switches it on)."""
    objects = list(bpy.context.scene.objects)
    rigs = [o for o in objects if o.type == 'ARMATURE']
    holders = [h for o in objects for h in (o, o.data, getattr(o.data, 'shape_keys', None)) if h and getattr(h, 'animation_data', None)]
    active = [h for h in holders if h.animation_data.action or any(t.strips for t in h.animation_data.nla_tracks)]
    if len(rigs) == 1 and not [h for h in active if h != rigs[0]] and bpy.data.actions:
        # One rig: each action is a clip of its own.
        rig, found = rigs[0], []
        data = rig.animation_data or rig.animation_data_create()
        for action in bpy.data.actions:
            def on(action=action):
                data.use_nla = False
                data.action = action
                if data.action_slot is None and len(action.slots):
                    data.action_slot = action.slots[0]
            name = action.name
            for start in (job['name'], rig.name):
                if name.lower().startswith(start.lower() + '_'):
                    name = name[len(start) + 1:]
            a, b = action.frame_range
            found.append((name, int(a), int(round(b)), on))
        return found
    # Several moving parts: together they are one clip.
    spans = []
    for h in active:
        if h.animation_data.action:
            spans.append(tuple(h.animation_data.action.frame_range))
        spans += [(s.frame_start, s.frame_end) for t in h.animation_data.nla_tracks for s in t.strips]
    if not spans:
        return []
    return [('Animation', int(min(a for a, _ in spans)), int(round(max(b for _, b in spans))), lambda: None)]


def record(sources):
    """Where every vertex is in every frame of every clip."""
    scene, out = bpy.context.scene, []
    for rig in (o for o in bpy.data.objects if o.type == 'ARMATURE'):
        rig.data.pose_position = 'POSE'
    for name, first, last, on in clips():
        last = min(last, first + LONGEST - 1)
        if last <= first:
            continue
        on()
        scene.frame_set(first)
        frames = []
        for frame in range(first, last + 1):
            scene.frame_set(frame)
            graph = bpy.context.evaluated_depsgraph_get()
            parts = []
            for o, count in sources:
                e = o.evaluated_get(graph)
                mesh = e.to_mesh()
                at = np.empty(len(mesh.vertices) * 3, dtype=np.float32)
                mesh.vertices.foreach_get('co', at)
                e.to_mesh_clear()
                if len(at) != count * 3:
                    break
                m = np.array(e.matrix_world, dtype=np.float32)
                parts.append(at.reshape(-1, 3) @ m[:3, :3].T + m[:3, 3])
            if len(parts) != len(sources):
                break
            frames.append(np.concatenate(parts))
        # Meshes that change their vertices while they move cannot be played back.
        if len(frames) == last - first + 1 and any(np.abs(f - frames[0]).max() > 1e-4 for f in frames[1:]):
            out.append((name, np.stack(frames)))
    return out


def write_motion(ob, order, still, moving, shift):
    """A small file for RoVora's own viewer. Roblox gets the plain model."""
    me = ob.data
    me.calc_loop_triangles()
    corners = np.empty(len(me.loop_triangles) * 3, dtype=np.int32)
    me.loop_triangles.foreach_get('loops', corners)
    vertex = np.empty(len(me.loops), dtype=np.int32)
    me.loops.foreach_get('vertex_index', vertex)
    uv = np.empty(len(me.loops) * 2, dtype=np.float32)
    me.uv_layers['RoVora'].data.foreach_get('uv', uv)
    uv = uv.reshape(-1, 2)[corners]
    uv[:, 1] = 1 - uv[:, 1]
    k, move = shift

    def studs(at):
        # Blender is Z up; the viewer, like Roblox, is Y up.
        at = (at + np.array(move, dtype=np.float32)) * k
        return np.stack([at[..., 0], at[..., 2], -at[..., 1]], axis=-1).astype('<f4').tobytes()

    fps = bpy.context.scene.render.fps / bpy.context.scene.render.fps_base
    head = json.dumps({'points': len(still), 'triangles': len(corners) // 3, 'clips': [{'name': n, 'fps': fps, 'frames': len(f)} for n, f in moving]}).encode()
    head += b' ' * (-len(head) % 4)
    with open(job['motion'], 'wb') as f:
        f.write(struct.pack('<I', len(head)) + head)
        f.write(order[vertex[corners]].astype('<u4').tobytes())
        f.write(uv.astype('<f4').tobytes())
        f.write(studs(still))
        for _, frames in moving:
            f.write(studs(frames))
    return [{'name': n, 'seconds': len(f) / fps} for n, f in moving]


def pull(o, mesh, start):
    """Which bones move each vertex: (part name, vertex numbers, weights). A part without a rig is one group."""
    rigs = [m.object for m in o.modifiers if m.type == 'ARMATURE' and m.object]
    names = [g.name for g in o.vertex_groups]
    found = {}
    if rigs and names:
        for v in mesh.vertices:
            hold = sorted(((g.weight, names[g.group]) for g in v.groups if g.weight > 0.001 and g.group < len(names) and names[g.group] in rigs[0].data.bones), reverse=True)[:4]
            total = sum(w for w, _ in hold)
            for w, name in hold or [(1.0, o.name)]:
                found.setdefault(name, []).append((start + v.index, w / (total or 1.0)))
    else:
        found[o.name] = [(start + i, 1.0) for i in range(len(mesh.vertices))]
    return [(name, np.array([i for i, _ in rows]), np.array([w for _, w in rows])) for name, rows in found.items()]


def steps(still, frames, index, weight):
    """The best turn and move of some vertices in every frame, and how much they also stretch."""
    main = weight > 0.6
    if main.sum() >= 4:
        index = index[main]
    a, b = still[index].astype(np.float64), frames[:, index].astype(np.float64)
    ca, cb = a.mean(0), b.mean(1)
    u, _, vt = np.linalg.svd(np.einsum('ni,fnj->fij', a - ca, b - cb[:, None]))
    flip = np.ones((len(b), 3))
    flip[:, 2] = np.sign(np.linalg.det(u @ vt))
    turn = np.swapaxes(u @ (flip[:, :, None] * vt), 1, 2)
    move = cb - np.einsum('fij,j->fi', turn, ca)
    return turn, move, np.abs(np.einsum('fij,nj->fni', turn, a) + move[:, None] - b).max()


def rig(ob, order, still, moving, pulls):
    """Gives the mesh bones that repeat the recorded movement, since Roblox plays bones and not vertices."""
    frames = np.concatenate([f for _, f in moving])
    near = 0.002 * float(np.ptp(still, axis=0).max())
    bones, holds = [('Root', np.zeros(3), np.tile(np.eye(3), (len(frames), 1, 1)), np.zeros((len(frames), 3)))], [[] for _ in range(1)]
    taken = {'Root'}

    def bone(name, at, turn, move):
        name = ''.join(c for c in name if c.isalnum() or c in '_- ')[:40] or 'Part'
        free, n = name, 2
        while free in taken:
            free, n = f'{name}_{n}', n + 1
        taken.add(free)
        bones.append((free, at, turn, move))
        holds.append([])
        return len(bones) - 1

    for name, index, weight in pulls:
        turn, move, off = steps(still, frames, index, weight)
        points = still[index].astype(np.float64)
        if off > near * 4 and weight.min() > 0.999:
            # Bones cannot stretch. Four that only move, at the corners of a pyramid around the part, can do it together.
            lo, hi = points.min(0) - near, points.max(0) + near
            corners = np.stack([lo, *(lo + np.eye(3) * (hi - lo) * 3)])
            solve = np.linalg.inv(np.vstack([corners.T, np.ones(4)]))
            share = np.clip(np.hstack([points, np.ones((len(points), 1))]) @ solve.T, 0, 1)
            full = np.hstack([points, np.ones((len(points), 1))])
            affine = np.linalg.pinv(full) @ frames[:, index].astype(np.float64)
            goes = np.einsum('ni,fij->fnj', np.hstack([corners, np.ones((4, 1))]), affine)
            for c in range(4):
                b = bone(f'{name}_{c + 1}', corners[c], bones[0][2], goes[:, c] - corners[c])
                holds[b].append((index, share[:, c]))
            continue
        goes = np.einsum('fij,nj->fni', turn, points) + move[:, None]
        # Parts that move as one share a bone.
        for b, (_, _, t, m) in enumerate(bones):
            if np.abs(np.einsum('fij,nj->fni', t, points) + m[:, None] - goes).max() < near:
                break
        else:
            b = bone(name, points.mean(0), turn, move)
        holds[b].append((index, weight))

    # What the bones do, against what Blender did.
    seen, total = np.zeros((len(frames), len(still), 3)), np.zeros(len(still))
    for (_, _, t, m), rows in zip(bones, holds):
        for index, weight in rows:
            np.add.at(seen, (slice(None), index), (np.einsum('fij,nj->fni', t, still[index]) + m[:, None]) * weight[:, None])
            np.add.at(total, index, weight)
    off = float(np.abs(seen / np.maximum(total, 1e-6)[:, None] - frames).max() / np.ptp(still, axis=0).max())

    data = bpy.data.armatures.new('Rig')
    holder = bpy.data.objects.new('Rig', data)
    bpy.context.scene.collection.objects.link(holder)
    bpy.ops.object.select_all(action='DESELECT')
    bpy.context.view_layer.objects.active = holder
    bpy.ops.object.mode_set(mode='EDIT')
    length = float(np.ptp(still, axis=0).max()) * 0.1
    for name, at, _, _ in bones:
        made = data.edit_bones.new(name)
        made.head, made.tail = at, (at[0], at[1], at[2] + length)
        if name != 'Root':
            made.parent = data.edit_bones['Root']
    bpy.ops.object.mode_set(mode='OBJECT')
    place = np.empty(len(order), dtype=np.int32)
    place[order] = np.arange(len(order))
    ob.vertex_groups.clear()
    for (name, *_), rows in zip(bones, holds):
        group = ob.vertex_groups.new(name=name)
        for index, weight in rows:
            for i, w in zip(place[index].tolist(), weight.tolist()):
                if w > 0:
                    group.add((i,), w, 'ADD')
    ob.parent = holder
    ob.modifiers.new('Rig', 'ARMATURE').object = holder
    return holder, bones, off


def write_rig(bones, moving, shift):
    """Bone movement for the Roblox animations: Y up and in studs, each frame a move and a 3 by 3 turn about the bone."""
    k, shove = shift
    up = np.array([[1, 0, 0], [0, 0, 1], [0, -1, 0]], dtype=np.float64)
    clips, start = [], 0
    for name, f in moving:
        clips.append({'name': name, 'frames': len(f), 'start': start})
        start += len(f)
    out = []
    for name, at, turn, move in bones:
        # The movement of the bone's own position.
        goes = np.einsum('fij,j->fi', turn, at) + move - at
        t = np.einsum('ij,fjk,kl->fil', up, turn, up.T)
        rows = np.hstack([goes @ up.T * k, t.reshape(-1, 9)])
        out.append({'name': name, 'at': (up @ (at + np.array(shove)) * k).tolist(), 'steps': np.round(rows, 5).tolist()})
    with open(job['rig'], 'w', encoding='utf-8') as f:
        json.dump({'fps': bpy.context.scene.render.fps / bpy.context.scene.render.fps_base, 'clips': clips, 'bones': out}, f)


def one_mesh():
    """Everything visible, with modifiers applied, as a single object."""
    if bpy.context.object and bpy.context.object.mode != 'OBJECT':
        bpy.ops.object.mode_set(mode='OBJECT')
    for rig in (o for o in bpy.data.objects if o.type == 'ARMATURE'):
        rig.data.pose_position = 'REST'
    bpy.context.view_layer.update()
    graph = bpy.context.evaluated_depsgraph_get()
    found = [o for o in bpy.context.scene.objects if o.type in {'MESH', 'CURVE', 'SURFACE', 'META', 'FONT'} and not o.hide_render]
    made, sources, pulls, total = [], [], [], 0
    for o in found:
        mesh = bpy.data.meshes.new_from_object(o.evaluated_get(graph), preserve_all_data_layers=True, depsgraph=graph)
        if not mesh.polygons:
            continue
        pulls += pull(o, mesh, total)
        mesh.transform(o.matrix_world)
        if o.matrix_world.determinant() < 0:
            mesh.flip_normals()
        if not any(mesh.materials):
            mesh.materials.clear()
            mesh.materials.append(bpy.data.materials.new('Plain'))
        # Joining may reorder vertices, so each one keeps its number.
        number = mesh.attributes.new('rovora_number', 'INT', 'POINT')
        count = len(mesh.vertices)
        number.data.foreach_set('value', np.arange(total, total + count, dtype=np.int32))
        total += count
        sources.append((o, count))
        made.append(bpy.data.objects.new('Part', mesh))
    if not made:
        raise RuntimeError('The script left no mesh in the scene')
    moving = record(sources)
    for o in list(bpy.data.objects):
        if o not in made:
            bpy.data.objects.remove(o, do_unlink=True)
    for o in made:
        bpy.context.scene.collection.objects.link(o)
        o.select_set(True)
    bpy.context.view_layer.objects.active = made[0]
    if len(made) > 1:
        bpy.ops.object.join()
    ob = bpy.context.view_layer.objects.active
    ob.name = ob.data.name = job['name']
    number = ob.data.attributes['rovora_number']
    order = np.empty(len(ob.data.vertices), dtype=np.int32)
    number.data.foreach_get('value', order)
    ob.data.attributes.remove(number)
    at = np.empty(len(order) * 3, dtype=np.float32)
    ob.data.vertices.foreach_get('co', at)
    still = np.empty((len(order), 3), dtype=np.float32)
    still[order] = at.reshape(-1, 3)
    return ob, order, still, moving, pulls


def fit(ob):
    """Stands the model on the ground, centred, with the wanted height in studs. One unit is one stud."""
    at = [v.co for v in ob.data.vertices]
    lo, hi = [min(p[i] for p in at) for i in range(3)], [max(p[i] for p in at) for i in range(3)]
    k = job['height'] / max(hi[2] - lo[2], 1e-6)
    move = (-(lo[0] + hi[0]) / 2, -(lo[1] + hi[1]) / 2, -lo[2])
    ob.data.transform(Matrix.Scale(k, 4) @ Matrix.Translation(move))
    return [(hi[i] - lo[i]) * k for i in range(3)], (k, move)


def bake(ob):
    """Roblox reads one colour texture per mesh, not Blender's material nodes, so the colours are baked."""
    me = ob.data
    for m in {s.material for s in ob.material_slots if s.material}:
        for n in (m.node_tree.nodes if m.node_tree else ()):
            if n.type == 'BSDF_PRINCIPLED':
                # Metal has no diffuse colour and would bake black.
                for link in list(n.inputs['Metallic'].links):
                    m.node_tree.links.remove(link)
                n.inputs['Metallic'].default_value = 0
    # A node that names no UV map reads the one marked for rendering, so that mark must not move yet.
    atlas = me.uv_layers.new(name='RoVora')
    if atlas is None:
        raise RuntimeError('The mesh has 8 UV maps already; leave room for one more')
    me.uv_layers.active = atlas
    bpy.ops.object.mode_set(mode='EDIT')
    bpy.ops.mesh.select_all(action='SELECT')
    bpy.ops.uv.smart_project(angle_limit=1.15, island_margin=0.002, area_weight=0.0, scale_to_bounds=False)
    bpy.ops.object.mode_set(mode='OBJECT')
    image = bpy.data.images.new(job['name'] + ' colour', job['texture'], job['texture'])
    for slot in ob.material_slots:
        if slot.material is None:
            slot.material = bpy.data.materials.new('Plain')
        nodes = slot.material.node_tree.nodes
        node = nodes.new('ShaderNodeTexImage')
        node.image = image
        nodes.active = node
    scene = bpy.context.scene
    scene.render.engine = 'CYCLES'
    scene.cycles.device, scene.cycles.samples = 'CPU', 4
    settings = scene.render.bake
    settings.use_pass_direct = settings.use_pass_indirect = False
    settings.use_pass_color, settings.margin = True, 4
    bpy.ops.object.bake(type='DIFFUSE', pass_filter={'COLOR'}, margin=4, use_clear=True)
    image.pack()
    me.materials.clear()
    flat = bpy.data.materials.new(job['name'])
    if not flat.node_tree:
        flat.use_nodes = True
    shader = next(n for n in flat.node_tree.nodes if n.type == 'BSDF_PRINCIPLED')
    shader.inputs['Roughness'].default_value = 0.8
    node = flat.node_tree.nodes.new('ShaderNodeTexImage')
    node.image = image
    flat.node_tree.links.new(node.outputs['Color'], shader.inputs['Base Color'])
    me.materials.append(flat)
    for p in me.polygons:
        p.material_index = 0
    for name in [u.name for u in me.uv_layers if u.name != 'RoVora']:
        me.uv_layers.remove(me.uv_layers[name])
    for name in [c.name for c in me.color_attributes]:
        me.color_attributes.remove(me.color_attributes[name])
    ob.vertex_groups.clear()


try:
    build()
    ob, order, still, moving, pulls = one_mesh()
    ob.data.calc_loop_triangles()
    triangles = len(ob.data.loop_triangles)
    if triangles > LIMIT:
        raise RuntimeError(f'The model has {triangles} triangles. Roblox takes {LIMIT} in one mesh. Use fewer, bigger boxes')
    size, shift = fit(ob)
    bake(ob)
    clips, off, holder = [], 0, None
    if moving:
        clips = write_motion(ob, order, still, moving, shift)
        k, move = shift
        holder, bones, off = rig(ob, order, still, moving, pulls)
        write_rig(bones, moving, shift)
        # The mesh is in studs already; the bones are still where Blender had them.
        holder.data.transform(Matrix.Scale(k, 4) @ Matrix.Translation(move))
    bpy.ops.object.select_all(action='DESELECT')
    ob.select_set(True)
    if holder:
        holder.select_set(True)
    bpy.ops.export_scene.gltf(filepath=job['model'], export_format='GLB', use_selection=True, export_yup=True, export_animations=False, export_skins=holder is not None)
    answer(ok=True, triangles=triangles, size=size, clips=clips, off=off)
except Exception as e:
    lines = traceback.format_exc().strip().splitlines()
    answer(ok=False, error=str(e), trace='\n'.join(lines[-12:]))
