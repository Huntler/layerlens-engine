# Makes the slicers' *inputs* for the fixtures (README.md); it never writes or changes G-code.
#   python3 inputs.py stl DIR               the STL models
#   python3 inputs.py 3mf DIR               after PrusaSlicer exported DIR/slab.3mf: add the colour change, make two.3mf
#   python3 inputs.py presets PROFILES DIR  complete OrcaSlicer presets (its command line resolves no "inherits")
import glob, json, math, sys, zipfile

def tri(f, a, b, c):
    u=[b[i]-a[i] for i in range(3)]; v=[c[i]-a[i] for i in range(3)]
    n=[u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]]
    l=math.sqrt(sum(x*x for x in n)) or 1
    f.write("facet normal %f %f %f\n outer loop\n" % tuple(x/l for x in n))
    for p in (a,b,c): f.write("  vertex %.6f %.6f %.6f\n" % tuple(p))
    f.write(" endloop\nendfacet\n")
def box(f, x0,y0,z0,x1,y1,z1):
    v=[(x,y,z) for z in (z0,z1) for y in (y0,y1) for x in (x0,x1)]
    for q in ((0,2,3,1),(4,5,7,6),(0,1,5,4),(2,6,7,3),(0,4,6,2),(1,3,7,5)):
        a,b,c,d=(v[i] for i in q); tri(f,a,b,c); tri(f,a,c,d)
def holed(f, s=20.0, r=6.0, h=3.0, n=128):
    c=s/2
    def outer(a):
        dx,dy=math.cos(a),math.sin(a); k=c/max(abs(dx),abs(dy)); return (c+dx*k, c+dy*k)
    def inner(a): return (c+r*math.cos(a), c+r*math.sin(a))
    for i in range(n):
        a,b=2*math.pi*i/n, 2*math.pi*(i+1)/n
        o0,o1,i0,i1=outer(a),outer(b),inner(a),inner(b)
        P=lambda p,z:(p[0],p[1],z)
        tri(f,P(i0,h),P(o0,h),P(o1,h)); tri(f,P(i0,h),P(o1,h),P(i1,h))
        tri(f,P(i0,0),P(o1,0),P(o0,0)); tri(f,P(i0,0),P(i1,0),P(o1,0))
        tri(f,P(o0,0),P(o1,0),P(o1,h)); tri(f,P(o0,0),P(o1,h),P(o0,h))
        tri(f,P(i0,0),P(i1,h),P(i1,0)); tri(f,P(i0,0),P(i0,h),P(i1,h))

def stl(out):
    def write(name, fn):
        with open(out + "/"+name+".stl","w") as f:
            f.write("solid m\n"); fn(f); f.write("endsolid m\n")
    write("cube", lambda f: box(f,0,0,0,20,20,20))
    write("holed", holed)
    write("left", lambda f: box(f,0,0,0,10,20,3))
    write("right", lambda f: box(f,10,0,0,20,20,3))
    write("slab", lambda f: box(f,0,0,0,20,20,3))


def three_mf(work):
    x = ('<?xml version="1.0" encoding="utf-8"?>\n<custom_gcodes_per_print_z>\n'
         '<code print_z="1.6" type="0" extruder="1" color="#FF0000" extra="" gcode="M600"/>\n'
         '<mode value="SingleExtruder"/>\n</custom_gcodes_per_print_z>\n')
    with zipfile.ZipFile(work + "/slab.3mf", "a") as z:
        z.writestr("Metadata/Prusa_Slicer_custom_gcode_per_print_z.xml", x)

    FACES = ((0,2,3),(0,3,1),(4,5,7),(4,7,6),(0,1,5),(0,5,4),(2,6,7),(2,7,3),(0,4,6),(0,6,2),(1,3,7),(1,7,5))
    verts, tris = [], []
    for x0, x1 in ((0, 10), (10, 20)):
        base = len(verts)
        verts += [(a + 100, b + 100, c) for c in (0, 3) for b in (0, 20) for a in (x0, x1)]
        tris += [tuple(base + i for i in f) for f in FACES]
    model = ('<?xml version="1.0" encoding="UTF-8"?>\n<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">\n'
      '<resources><object id="1" type="model"><mesh><vertices>'
      + "".join('<vertex x="%g" y="%g" z="%g"/>' % v for v in verts) + '</vertices><triangles>'
      + "".join('<triangle v1="%d" v2="%d" v3="%d"/>' % t for t in tris)
      + '</triangles></mesh></object></resources>\n<build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 0 0 0"/></build></model>\n')
    def volume(first, ext):
        return ('<volume firstid="%d" lastid="%d"><metadata type="volume" key="volume_type" value="ModelPart"/>'
                '<metadata type="volume" key="extruder" value="%d"/></volume>\n' % (first, first + 11, ext))
    config = ('<?xml version="1.0" encoding="UTF-8"?>\n<config><object id="1" instances_count="1">\n'
              '<metadata type="object" key="name" value="two"/>\n' + volume(0, 1) + volume(12, 2) + '</object></config>\n')
    with zipfile.ZipFile(work + "/slab.3mf") as s:
        types, rels = s.read("[Content_Types].xml"), s.read("_rels/.rels")
    with zipfile.ZipFile(work + "/two.3mf", "w") as z:
        z.writestr("[Content_Types].xml", types)
        z.writestr("_rels/.rels", rels)
        z.writestr("3D/3dmodel.model", model)
        z.writestr("Metadata/Slic3r_PE_model.config", config)


def presets(src, out):
    by = {}
    for f in glob.glob(src + "/Custom/**/*.json", recursive=True) + glob.glob(src + "/OrcaFilamentLibrary/filament/*.json") + glob.glob(src + "/OrcaFilamentLibrary/filament/base/*.json"):
        d = json.load(open(f))
        if "name" in d: by.setdefault((d.get("type"), d["name"]), d)
    def flat(t, n):
        d = by[(t, n)]
        base = flat(t, d["inherits"]) if d.get("inherits") else {}
        base.update(d); base.pop("inherits", None)
        return base
    def dump(name, d):
        json.dump(d, open(out + "/" + name, "w"), indent=1)
    dump("machine.json", flat("machine", "MyMarlin 0.4 nozzle"))
    p = flat("process", "0.20mm Standard @MyMarlin")
    p["enable_arc_fitting"] = "0"; dump("process.json", p)
    p["enable_arc_fitting"] = "1"; dump("process_arcs.json", p)
    f = flat("filament", "Generic PLA @System")
    for name, col in (("pla.json", "#FFFFFF"), ("pla_red.json", "#FF0000")):
        f["default_filament_colour"] = [col]; f["filament_colour"] = [col]; dump(name, f)


{"stl": stl, "3mf": three_mf, "presets": presets}[sys.argv[1]](*sys.argv[2:])
