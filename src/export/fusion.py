"""Made by Open Slider CAD. Run it in Autodesk Fusion: Utilities > Add-Ins >
Scripts and Add-Ins > + > Script or add-in from device, choose this folder,
then Run. It builds the design in a new document and saves it as an .f3d file
in this folder. The parameters are under Modify > Change Parameters."""

import base64
import json
import os
import re
import tempfile
import traceback
import zlib

import adsk.core
import adsk.fusion

DESIGN = json.loads("@DESIGN@")

NEW = adsk.fusion.FeatureOperations.NewBodyFeatureOperation


class Builder:
    def __init__(self, app, design):
        self.app = app
        self.design = design
        self.root = design.rootComponent
        self.bodies = {}
        self.names = {}
        self.expressions = {}
        self.notes = []

    # ---- numbers ----

    def rename(self, text):
        return re.sub(r"(?<![\w.])[A-Za-z_]\w*", lambda m: self.names.get(m[0], m[0]), text)

    def parameters(self):
        """The user's parameters. The dimensions of features are formulas."""
        value = adsk.core.ValueInput.createByString
        for p in DESIGN["parameters"]:
            if "owner" in p:
                unit = p["unit"]
                text = self.rename(p["expression"])
                if unit:
                    text = "( " + text + " ) * 1 " + unit
                self.expressions[p["name"]] = (text, p["value"])
                continue
            if p["unit"] == "Text":
                continue
            note = p.get("label") or ""
            if p.get("help"):
                note = (note + ": " if note else "") + p["help"]
            if p["comment"]:
                note = (note + ". " if note else "") + p["comment"].replace("MitCad", "Fusion")
            # Fusion keeps names such as units for itself.
            made = None
            for name in (p["name"], p["name"] + "_p", "p_" + p["name"]):
                try:
                    made = self.design.userParameters.add(name, value(p["expression"]), "", note)
                except RuntimeError:
                    made = None
                if made:
                    if name != p["name"]:
                        self.names[p["name"]] = name
                        self.notes.append("The parameter %s is called %s here." % (p["name"], name))
                    break
            if not made:
                raise RuntimeError("Fusion does not take the parameter " + p["name"])

    def text(self, name):
        return self.expressions[name][0]

    def input(self, name):
        return adsk.core.ValueInput.createByString(self.text(name))

    def mm(self, name):
        """The value now, in Fusion's centimetres."""
        return self.expressions[name][1] / 10

    def coordinate(self, c):
        """A formula and its value in centimetres."""
        if isinstance(c, str):
            return self.text(c), self.mm(c)
        return "%r mm" % c, c / 10

    # ---- bodies ----

    def collection(self, items):
        out = adsk.core.ObjectCollection.create()
        for i in items:
            out.add(i)
        return out

    def translate(self, body, texts, values):
        """Moves by three formulas; not at all when that never moves."""
        fixed = not any(re.search(r"[A-Za-z_]", t.replace("mm", "")) for t in texts)
        if fixed and all(abs(v) < 1e-12 for v in values):
            return
        moves = self.root.features.moveFeatures
        i = moves.createInput2(self.collection([body]))
        x, y, z = (adsk.core.ValueInput.createByString(t) for t in texts)
        i.defineAsTranslateXYZ(x, y, z, True)
        moves.add(i)

    def transform(self, body, rows):
        """Moves by a matrix in millimetres."""
        flat = [rows[r][c] / (10 if c == 3 else 1) for r in range(3) for c in range(4)] + [0, 0, 0, 1]
        if all(abs(a - b) < 1e-12 for a, b in zip(flat, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1])):
            return
        m = adsk.core.Matrix3D.create()
        m.setWithArray(flat)
        moves = self.root.features.moveFeatures
        i = moves.createInput2(self.collection([body]))
        i.defineAsFreeMove(m)
        moves.add(i)

    def rotate(self, body, name, axis):
        text, value = self.expressions[name]
        if text.replace(" ", "") in ("(0)*1deg", "(0.0)*1deg"):
            return
        moves = self.root.features.moveFeatures
        i = moves.createInput2(self.collection([body]))
        i.defineAsRotate(axis, self.input(name))
        moves.add(i)

    def place(self, body, f, centered):
        """From the origin to the feature's place on its plane."""
        u, v = (self.coordinate(c) for c in f.get("corner") or f["center"])
        if centered:
            h = f["height"]
            w = ("-( " + self.text(h) + " ) / 2", -self.mm(h) / 2)
        else:
            w = ("0 mm", 0)
        self.translate(body, (u[0], v[0], w[0]), (u[1], v[1], w[1]))
        plane = f["plane"]
        if plane != "xy":
            z, x, o = plane["normal"], plane["x_axis"], plane["origin"]
            y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]]
            self.transform(body, [[x[r], y[r], z[r], o[r]] for r in range(3)])

    def sketch(self, plane, name):
        s = self.root.sketches.add(plane)
        s.name = name
        return s

    def extrude(self, sketch, f):
        profile = sketch.profiles.item(0)
        body = self.root.features.extrudeFeatures.addSimple(profile, self.input(f["height"]), NEW)
        sketch.isVisible = False
        return body

    def revolve(self, sketch):
        features = self.root.features.revolveFeatures
        i = features.createInput(sketch.profiles.item(0), self.root.zConstructionAxis, NEW)
        i.setAngleExtent(False, adsk.core.ValueInput.createByString("360 deg"))
        made = features.add(i)
        sketch.isVisible = False
        return made

    def box(self, f):
        s = self.sketch(self.root.xYConstructionPlane, f["name"])
        l, w = self.mm(f["length"]), self.mm(f["width"])
        point = adsk.core.Point3D.create
        lines = s.sketchCurves.sketchLines.addTwoPointRectangle(point(0, 0, 0), point(l, w, 0))
        self.fix(s, lines.item(0).startSketchPoint)
        for a in range(4):
            c = s.geometricConstraints
            self.constrain(c.addVertical if a % 2 else c.addHorizontal, lines.item(a))
        self.dimension(s, lines.item(0), f["length"], point(l / 2, -0.5, 0))
        self.dimension(s, lines.item(1), f["width"], point(l + 0.5, w / 2, 0))
        return self.extrude(s, f)

    def fix(self, sketch, p):
        """Holds a point that was drawn at the origin there."""
        try:
            sketch.geometricConstraints.addCoincident(p, sketch.originPoint)
        except RuntimeError:
            p.isFixed = True

    def constrain(self, add, *what):
        """Fusion refuses what the sketch has already."""
        try:
            add(*what)
        except RuntimeError:
            pass

    def dimension(self, sketch, line, name, at):
        d = sketch.sketchDimensions.addDistanceDimension(
            line.startSketchPoint,
            line.endSketchPoint,
            adsk.fusion.DimensionOrientations.AlignedDimensionOrientation,
            at,
        )
        d.parameter.expression = self.text(name)

    def cylinder(self, f):
        s = self.sketch(self.root.xYConstructionPlane, f["name"])
        r = self.mm(f["diameter"]) / 2
        point = adsk.core.Point3D.create
        c = s.sketchCurves.sketchCircles.addByCenterRadius(point(0, 0, 0), r)
        self.fix(s, c.centerSketchPoint)
        d = s.sketchDimensions.addDiameterDimension(c, point(r * 1.4, r * 1.4, 0))
        d.parameter.expression = self.text(f["diameter"])
        return self.extrude(s, f)

    def half(self, name, points):
        """A sketch across the axis; points are (distance from it, height)."""
        s = self.sketch(self.root.xZConstructionPlane, name)
        at = [s.modelToSketchSpace(adsk.core.Point3D.create(x, 0, z)) for x, z in points]
        lines = s.sketchCurves.sketchLines
        out = []
        for i in range(len(at)):
            a = out[-1].endSketchPoint if out else at[0]
            b = out[0].startSketchPoint if i == len(at) - 1 else at[i + 1]
            out.append(lines.addByTwoPoints(a, b))
        self.fix(s, out[0].startSketchPoint)
        return s, out

    def cone(self, f):
        r, t, h = (self.mm(f[k]) for k in ("radius", "top_radius", "height"))
        near = adsk.core.Point3D.create(-0.5, -0.5, 0)
        tip = [k for k, v in (("radius", r), ("top_radius", t)) if v < 1e-9]
        points = [(0, 0)] + ([(r, 0)] if r >= 1e-9 else []) + ([(t, h)] if t >= 1e-9 else []) + [(0, h)]
        s, lines = self.half(f["name"], points)
        c = s.geometricConstraints
        # Level lines lie along the sketch's x axis, the axis along its y axis.
        self.constrain(c.addVertical, lines[-1])
        self.dimension(s, lines[-1], f["height"], near)
        if r >= 1e-9:
            self.constrain(c.addHorizontal, lines[0])
            self.dimension(s, lines[0], f["radius"], near)
        if t >= 1e-9:
            self.constrain(c.addHorizontal, lines[-2])
            self.dimension(s, lines[-2], f["top_radius"], near)
        for k in tip:
            if re.search(r"[A-Za-z_]", self.text(f[k]).replace("mm", "")):
                self.notes.append("%s: a radius that is zero now stays zero." % f["name"])
        return self.revolve(s)

    def sphere(self, f):
        r = self.mm(f["diameter"]) / 2
        s = self.sketch(self.root.xZConstructionPlane, f["name"])
        point = adsk.core.Point3D.create
        a, b, side = (s.modelToSketchSpace(point(x, 0, z)) for x, z in ((0, -r), (0, r), (r, 0)))
        arc = s.sketchCurves.sketchArcs.addByThreePoints(a, side, b)
        line = s.sketchCurves.sketchLines.addByTwoPoints(arc.startSketchPoint, arc.endSketchPoint)
        self.constrain(s.geometricConstraints.addVertical, line)
        self.fix(s, arc.centerSketchPoint)
        # The middle of the arc is on the line: exactly half a circle.
        self.constrain(s.geometricConstraints.addCoincident, arc.centerSketchPoint, line)
        d = s.sketchDimensions.addRadialDimension(arc, point(r * 1.4, r * 1.4, 0))
        d.parameter.expression = "( " + self.text(f["diameter"]) + " ) / 2"
        return self.revolve(s)

    def solid(self, f):
        """A fixed solid, which comes along as a STEP file."""
        data = f["bodies"][0]["brep"]["data"]
        handle, path = tempfile.mkstemp(".step")
        with os.fdopen(handle, "wb") as out:
            out.write(zlib.decompress(base64.b64decode(data)))
        try:
            manager = self.app.importManager
            before = self.root.occurrences.count
            manager.importToTarget(manager.createSTEPImportOptions(path), self.root)
        finally:
            os.remove(path)
        found, made = [], []
        copy = adsk.fusion.TemporaryBRepManager.get()
        for i in range(before, self.root.occurrences.count):
            o = self.root.occurrences.item(i)
            made.append(o)
            for part in [o] + list(o.childOccurrences or []):
                found += [copy.copy(b) for b in part.bRepBodies]
        if not found:
            raise RuntimeError("Fusion found no solid in the STEP data of " + f["name"])
        # Out of the component it came in, into this one.
        for o in made:
            o.deleteMe()
        base = self.root.features.baseFeatures.add()
        base.name = f["name"]
        base.startEdit()
        for b in found:
            self.root.bRepBodies.add(b, base)
        base.finishEdit()
        return base

    def join(self, f, target, tools, operation, keep=False):
        features = self.root.features.combineFeatures
        i = features.createInput(target[0], self.collection(target[1:] + tools))
        i.operation = operation
        i.isKeepToolBodies = keep
        made = features.add(i)
        made.name = f["name"]
        return [b for b in made.bodies] or [target[0]]

    def combine(self, f):
        op = adsk.fusion.FeatureOperations
        operation = {
            "join": op.JoinFeatureOperation,
            "cut": op.CutFeatureOperation,
            "intersect": op.IntersectFeatureOperation,
        }[f["operation"]]
        target = self.bodies[f["target"]]
        tools = [b for t in f["tools"] for b in self.bodies.pop(t)]
        if f["operation"] != "join":
            # Fusion takes one target. Pieces of a fixed solid go one by one
            # and need the tools again, all but the last time.
            out = []
            for n, t in enumerate(target):
                out += self.join(f, [t], tools, operation, n < len(target) - 1)
            self.bodies[f["target"]] = out
            return
        try:
            self.bodies[f["target"]] = self.join(f, target, tools, operation)
        except RuntimeError:
            # Bodies that do not touch cannot be one: join those that do.
            self.notes.append("%s: some parts do not touch and stay bodies of their own." % f["name"])
            rest = [b for b in target + tools if b.isValid]
            out = []
            while rest:
                one, more = [rest.pop(0)], True
                while more:
                    more = False
                    for b in list(rest):
                        try:
                            one = self.join(f, one, [b], operation)
                        except RuntimeError:
                            continue
                        rest.remove(b)
                        more = True
                out += one
            self.bodies[f["target"]] = out

    def move(self, f):
        t = f["transform"]
        for uid in f["bodies"]:
            for b in self.bodies[uid]:
                if t["type"] == "free":
                    self.transform(b, t["matrix"])
                    continue
                if t["type"] == "free_values":
                    r = self.root
                    self.rotate(b, t["x_angle"], r.xConstructionAxis)
                    self.rotate(b, t["y_angle"], r.yConstructionAxis)
                    self.rotate(b, t["z_angle"], r.zConstructionAxis)
                names = [t["x"], t["y"], t["z"]]
                self.translate(b, [self.text(n) for n in names], [self.mm(n) for n in names])

    def scale(self, f):
        features = self.root.features.scaleFeatures
        for uid in f["bodies"]:
            i = features.createInput(
                self.collection(self.bodies[uid]), self.root.originConstructionPoint, self.input(f["scale"]["factor"])
            )
            features.add(i)

    def build(self):
        self.parameters()
        makers = {"box": self.box, "cylinder": self.cylinder, "cone": self.cone, "sphere": self.sphere}
        for f in DESIGN["features"]:
            kind = f["type"]
            try:
                if kind == "base":
                    self.bodies[f["uid"] + ".b0"] = [b for b in self.solid(f).bodies]
                elif kind == "combine":
                    self.combine(f)
                elif kind == "move":
                    self.move(f)
                elif kind == "scale":
                    self.scale(f)
                else:
                    made = makers[kind](f)
                    made.name = f["name"]
                    body = made.bodies.item(0)
                    self.bodies[f["uid"] + ".b0"] = [body]
                    self.place(body, f, f.get("symmetric", False) and kind != "sphere")
            except Exception as e:
                raise RuntimeError("%s (%s) could not be built" % (f["name"], kind)) from e
        for b in DESIGN["bodies"]:
            for i, body in enumerate(self.bodies.get(b["uid"], [])):
                body.name = b["name"] if i == 0 else "%s (%d)" % (b["name"], i + 1)


def run(context):
    ui = None
    try:
        app = adsk.core.Application.get()
        ui = app.userInterface
        app.documents.add(adsk.core.DocumentTypes.FusionDesignDocumentType)
        design = adsk.fusion.Design.cast(app.activeProduct)
        design.designType = adsk.fusion.DesignTypes.ParametricDesignType
        design.fusionUnitsManager.distanceDisplayUnits = adsk.fusion.DistanceUnits.MillimeterDistanceUnits
        b = Builder(app, design)
        b.build()
        app.activeViewport.fit()
        name = os.path.splitext(os.path.basename(__file__))[0]
        folder = os.path.dirname(os.path.abspath(__file__))
        path = os.path.join(folder, name + ".f3d")
        # A file from an earlier run may have been worked on since.
        n = 2
        while os.path.exists(path):
            path = os.path.join(folder, "%s-%d.f3d" % (name, n))
            n += 1
        manager = design.exportManager
        try:
            saved = manager.execute(manager.createFusionArchiveExportOptions(path))
        except RuntimeError:
            saved = False
        text = "Built %s.\n\n" % name
        text += "Saved as\n" + path if saved else "It could not be saved as .f3d. Use File > Export instead."
        if b.notes:
            text += "\n\n" + "\n".join(dict.fromkeys(b.notes))
        ui.messageBox(text, "Open Slider CAD")
    except Exception:
        if ui:
            ui.messageBox("The design could not be built.\n\n" + traceback.format_exc(), "Open Slider CAD")
