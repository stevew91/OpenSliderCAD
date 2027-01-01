# Open Slider CAD: specification

Status: **Phase 1 approved. Phase 2 (parser, rewriter, exporter, geometry) is written; results in §10.
Phase 3 (the window) is written; results in §11.**

Sources audited (read-only, unchanged): `openscad-openscad-2021.01`, `Mitcad-0.98.0`, and the
OpenSCAD 2021.01 binary folder `openscad-2021.01`.

Labels used below:
- **[source]** read directly in the reference source
- **[tested]** I ran it, on Linux
- **[design]** a choice made here, open to change

---

## 1. Decisions for you

| # | Decision | Recommendation |
|---|---|---|
| 1 | How `.mitcad` export represents geometry (§6.4) | **Hybrid**: parametric features where the script maps cleanly, exact faceted solids elsewhere |
| 2 | Extra sliders for variables OpenSCAD's own Customizer hides (§4.4) | **Yes**, in a collapsed "More parameters" group |
| 3 | `openscad.exe` as a fallback for unsupported scripts (§3.3) | **Optional, off by default, never bundled** |
| 4 | Licence of this project (§8) | Your call. Decide before publishing it |

**Approved as recommended.** The app is for personal use, so no licence was chosen.

---

## 2. Architecture and crates

Single Cargo package in `D:\Claude\OpenSliderCad` (`Cargo.toml`, `src\`, `assets\`, `tests\`).
Neither reference folder is a build input.

```
src/
  scad/                 lexer, parser (spans on every token), evaluator, built-ins
  params/               Customizer rules, default ranges, source rewriter, presets
  geom/                 tessellation, CSG, cache, text outlines, STL
  export/mitcad/        schema structs, B-rep text writer, feature mapper
  export/step.rs        STEP writer; round.rs finds the round walls
  export/fusion.rs, .py the script that builds the design in Fusion
  preview.rs            background evaluation with timing and cancellation
  main.rs, app/         the window: sidebar, editor, viewport, dialogs, settings
tests/                  one file per area
tools/mitcad-check/     development only: opens files with MitCad's own loader
```

| Purpose | Crate | Version checked | Notes |
|---|---|---|---|
| Window and UI | `eframe` / `egui`, `wgpu` backend | 0.38.1 | DirectX 12, present on every Windows 10 PC. Needs Rust 1.95+ |
| 3D viewport | `wgpu` into a texture, own WGSL shaders | wgpu 30.0.2 | Shares egui's device, and draws again only when something changed |
| File dialogs | `rfd` | 0.18.0 | Native Windows dialogs |
| Mesh booleans | `manifold-rust` | 0.19.10 | Pure Rust, Apache-2.0 |
| Fonts for `text()` | `rustybuzz` | 0.20.1 | Shapes text as OpenSCAD does. Liberation Sans, Mono and Serif are embedded |
| Data | `serde`, `serde_json`, `miniz_oxide` | current | `miniz_oxide` is also what MitCad uses for zlib |

**[tested]** This set resolves together and type-checks for `x86_64-pc-windows-msvc`. It has not been
linked or run on Windows yet. `rustc --version` must report 1.95 or newer; otherwise run `rustup update`.

**Not chosen**
- `three-d`: brings its own OpenGL context and must be kept in step with egui's.
- `csgrs`: version 0.20.1 did not resolve in a clean project during this audit.
- `parry`: collision library, not a CSG engine.
- `manifold3d` / `manifold-csg`: bindings to C++, which you ruled out.
- `openscad-rs`: GPL-3.0, which would decide this project's licence for you.

**Portability**
- Static C runtime (`-C target-feature=+crt-static`), so no VC++ redistributable is needed.
- Icon, fonts and shaders are embedded in the `.exe`.
- Settings are saved as `OpenSliderCAD.settings.json` beside the `.exe`. If that folder is read-only, the
  app runs with in-memory settings and says so. It never writes to `%APPDATA%` or the registry.
- No networking code or crates.

---

## 3. Geometry and preview

### 3.1 Engine
The app has its own OpenSCAD evaluator that produces a CSG tree. `manifold-rust` turns the tree into a mesh.

The evaluator is written here rather than taken from a crate for two reasons:
- Slider edits need the exact source position of every value.
- Parametric export needs to know the expression behind each number, e.g. `width / 2` and not just `30`.

Primitives are tessellated by our own code using OpenSCAD's rule **[source: `calc.cc`]**, so facet counts match:
`$fn > 0` gives `max($fn, 3)`; otherwise `ceil(max(min(360/$fa, 2πr/$fs), 5))`.

**[tested]** in release mode on a 2-core Linux machine:

| Operation | Time |
|---|---|
| Cube minus sphere, `$fn=100` | 8 ms |
| Cube minus sphere, `$fn=200` | 25 ms |
| Hull of two spheres, `$fn=64` | 5 ms |
| Minkowski, cube and sphere, `$fn=32` | 2 ms |
| Flush-face union / difference | under 1 ms, exact volumes |
| Plate minus 100 holes, `$fn=48` | about 1.1 s |

The last row is why the draft mode, cache and cancellation in §5 are needed.

### 3.2 Language coverage, version 1

| Area | Supported |
|---|---|
| Language | Variables, functions, function literals, modules, `children()`, `let`, `for`, `intersection_for`, `if/else`, list comprehensions, ranges, `echo`, `assert`, special variables, local `include` / `use` |
| 3D | `cube`, `sphere`, `cylinder`, `polyhedron`, STL `import` |
| 2D | `square`, `circle`, `polygon`, `text`, `offset`, `projection` |
| 2D to 3D | `linear_extrude` (twist, scale, slices), `rotate_extrude` |
| Transforms | `translate`, `rotate`, `scale`, `resize`, `mirror`, `multmatrix`, `color` |
| CSG | `union`, `difference`, `intersection`, `hull`, `minkowski`, `render`, and the `* ! # %` modifiers |

**Not in version 1:** DXF, SVG, AMF, 3MF and OFF import, `surface()`, and `$t` animation. A script using
one gets a message naming the feature and line.

**Known difference:** `rands()` with a seed gives other numbers than OpenSCAD, and a message says so.

### 3.3 Optional fallback
A setting can point to a local `openscad.exe`. One is already at `openscad-2021.01\openscad.exe`. When it is
set, an unsupported script offers **Render with OpenSCAD** and the result is loaded as a mesh. It is slower
and is not used while dragging. The app works fully without it.

The same executable serves as a **test oracle**: `tests/openscad.rs` compares volumes (§10). It has to be run
on your PC.

---

## 4. Parameters

### 4.1 Customizer rules matched from 2021.01 **[source: `comment.cpp`, `comment_lexer.l`, `comment_parser.y`, `parameterobject.cpp`]**

A top-level assignment is a parameter when all of these hold:
- Its value is a literal: number, string, boolean, or a vector or range of literals. `-5` counts; `a/2` does not.
- It sits on a line before the first `{` in the file. Braces in strings and comments do not count.
- It is in the main file, not an included one.

**Annotation:** the `//` comment on the same line. It is ignored if a second `;` comes before the comment.

| Default value | Annotation | Control |
|---|---|---|
| Boolean | any | Checkbox |
| Number | `[max]` | Slider, 0 to max, step 1 |
| Number | `[min:max]` | Slider, step 1 |
| Number | `[min:step:max]` | Slider; max is truncated to a whole number of steps |
| Number | `[a, b, c]` or `[10:S, 20:M]` | Dropdown; `value:label` |
| Number | `0.5` | Number box with that step |
| Number | none | Number box, ±1000 (**we use a slider, §4.3**) |
| String | `[a, b]` or `[v:Label]` | Dropdown |
| String | `8` or `[8]` | Text box with a maximum length |
| Vector of 1 to 4 numbers | none, or a range | One number box per item (**we use sliders**) |
| Any other vector | any | Text box |

**Description:** the line directly above, only if `//` starts in column 1.

**Groups:** `/* [Name] */` on one line.
- Several brackets join as `A-B`.
- `Hidden` is not shown.
- `Global` parameters appear in every group.
- Parameters before any group are in `Parameters`.

**Reassignment:** if a variable is assigned twice, the last value wins, and that is the one sliders edit.

### 4.2 Deliberate differences **[design]**

| 2021.01 behaviour | Ours |
|---|---|
| Windows `\r` line endings can reach the annotation parser | `\r` is stripped first |
| A plain one-line comment `/* note */` starts a new, blank-named group | Ignored unless it contains `[...]` |
| `[ Name ]` keeps its spaces, so `[ Hidden ]` is not hidden | Names are trimmed |
| No units | Units shown when the description contains e.g. `(mm)`, `[deg]` or `in mm`. Display only |

### 4.3 Default ranges for unannotated numbers **[design]**

**Step:** 1 for whole numbers, otherwise the last decimal place written (`2.5` gives 0.1).

`nice(x)` rounds up to the next of 1, 1.5, 2, 2.5, 3, 4, 5, 6, 8 or 10, times a power of ten. First match wins:

| Match | Range |
|---|---|
| `$fn`, or name contains `segments`, `facets`, `resolution` | 0 to 200, step 1 |
| `$fa` / `$fs` | 1 to 45 / 0.1 to 5 |
| Name contains `angle`, `rot`, `twist`, `tilt` | 0 to 360, or −180 to 180 if the value is ≤ 0 |
| Whole number, name contains `count`, `num`, `qty` or starts with `n_` | 0 to max(10, `nice(3v)`), step 1 |
| Name contains `ratio`, `factor`, `percent`, and 0 ≤ v ≤ 1 | 0 to 1, step 0.01 |
| v > 0 | 0 to `nice(3v)`; so 60 gives 0 to 200, and 7 gives 0 to 25 |
| v = 0 | −50 to 50 |
| v < 0 | ±`nice(3·abs(v))` |

- The range is set from the value on file open and stays fixed while dragging.
- Typing a value outside a **guessed** range widens it. Typing outside an **annotated** range clamps to it.
- Guessed ranges have a small "auto" tag. Right-click offers **Set range…**, which writes a normal
  `// [min:step:max]` comment into the script.

### 4.4 "More parameters"
You asked for *all* numeric parameters, but OpenSCAD hides literals declared after the first `{`. We list
those top-level literals in a collapsed **More parameters** group. `Hidden` parameters stay hidden unless
**Show hidden** is on.

### 4.5 Source rewriting
Only the bytes of the value itself are replaced. Comments, spacing, line endings and encoding are unchanged.
- Numbers use the shortest form at the step's precision: `12.5`, never `12.500000001`.
- One drag is one undo step.
- Vectors replace a single element.
- Named presets read and write OpenSCAD's own `.json` parameter-set format (`fileFormatVersion` `"1"`).

---

## 5. Live preview flow **[design]**

```
slider moves -> value shown at once -> scheduler -> worker thread -> new mesh swapped in
                                         200 ms      cancels stale work
```

- **Timing:** evaluation starts 200 ms after the last change, or 250 ms after the first unsent change,
  whichever is sooner. A plain debounce would show nothing until you stop dragging. The delay is adjustable
  from 150 to 250 ms.
- **Latest value wins:** a new request cancels the running one.
- **Cache:** unchanged CSG subtrees are reused, keyed by content.
- **Draft mode:** if the last evaluation took over 300 ms, dragging uses at most 32 facets per circle. The
  full-quality result follows on release. Exports always use full quality.
- **Errors:** the last good model stays, dimmed, with the message and line number. The UI thread never evaluates.

---

## 6. The `.mitcad` format

### 6.1 Container **[source: `core/model/src/file/mod.rs`, `v2.rs`]**
A `.mitcad` file is **one UTF-8 JSON document**, not a zip. MitCad 0.98.0 writes:
- `"version": 2` for a self-contained file. **We write this one.**
- `"version": 3` only inside a MitCad project folder, where solids are stored separately by SHA-256.

It stores a **feature history, not the finished shape**. MitCad rebuilds geometry on opening. Shapes without
a history are embedded as Open CASCADE (OCCT) solids in a `base` feature.

| Top-level field | Needed | Content |
|---|---|---|
| `format` | yes | `"mitcad"` |
| `version` | yes | `2` |
| `parameters` | yes | Array, may be empty |
| `features` | yes | Array in timeline order |
| `units` | no | `{"length": "mm", "angle": "deg"}` |
| `bodies` | no | Names and display settings; we always write it |

There are over 80 more optional top-level fields (assemblies, drawings, CAM and so on). We write none of them.
**Unknown fields inside parameters, features and bodies are rejected**, so our structs contain only fields
listed here.

### 6.2 Records

**Parameter**

| Field | Meaning |
|---|---|
| `name` | Letter or `_`, then letters, digits, `_`. Unique and not reserved |
| `expression` | Text, e.g. `"width / 2"` |
| `unit` | `"mm"`, `"deg"`, `"Text"`, or `""` for a plain number |
| `value` | Number in mm or radians. Information only; MitCad recalculates it |
| `comment`, `label`, `help`, `group` | Text; `group` uses `/` for nesting |
| `owner` | The feature whose dimension this is, e.g. `"F1"`. Left out for user parameters |
| `min`, `max`, `step` | Limits, as expression text |
| `values`, `value_labels` | Allowed values and their labels |
| `type` | `number`, `integer`, `boolean`, `choice`, `text` |
| `widget` | `field`, `slider` (needs `min` and `max`), `checkbox`, `dropdown`, `pictures` |
| `published` | `true` shows it on MitCad's parameter form |

**Feature:** `uid` (`"F1"`, `"F2"`…), `name`, `type`, plus the fields of that type. Dimensions are written as
**parameter names**, not numbers.

| `type` | Fields we use |
|---|---|
| `box` | `plane`, `corner` [x, y], `length`, `width`, `height`, `symmetric`, `operation` |
| `cylinder` | `plane`, `center` [x, y], `diameter`, `height`, `symmetric`, `operation` |
| `cone` | `plane`, `center`, `radius`, `top_radius`, `height`, `symmetric`, `operation` |
| `sphere` | `plane`, `center`, `diameter`, `operation` |
| `move` | `bodies`, `transform` of type `translate_xyz` or `free_values` |
| `scale` | `bodies`, `point`, `scale` |
| `combine` | `target`, `tools`, `operation` (`join`, `cut`, `intersect`), `one_body` |
| `base` | `source`, `bodies`: [{`name`, `color`, `brep`}] |

`plane` is `"xy"` or `{"origin": […], "normal": […], "x_axis": […]}` with plain numbers.
`operation` on a primitive is `"new_body"`.

**Body:** `uid` (`"<feature>.b<n>"`, e.g. `"F1.b0"`) and `name`; optional `visible`.

**Embedded solid:**
`"brep": {"format": "occt", "compression": "zlib", "size": <uncompressed bytes>, "data": "<base64>"}`.
Limits: 512 MiB per solid, 2 GiB per file, and `size` at most 64 × compressed size + 1 MiB.

### 6.3 Writing solids without C++
MitCad itself writes OCCT's *binary* format, but its reader (`geometry/src/import.cpp`) also accepts OCCT's
**text** format, `CASCADE Topology V1`. That format is simple enough to generate in pure Rust: vertices,
straight edges, planar faces, shells, solid.

**[tested]** I generated such files without using OCCT, then read them with OCCT **8.0.1**, the version
MitCad uses:

| Shape | Result |
|---|---|
| Box | Valid solid, volume exactly 6000 |
| Box with internal cavity | Valid solid, volume exactly 3504 |
| Square tube (faces with holes) | Valid solid, volume exactly 420 |
| 960-face sphere | Valid closed solid |
| Our box, then cut by OCCT with a cylinder | Boolean succeeded, result valid |

Size and speed for faceted spheres:

| Faces | Size in file | OCCT read | OCCT validity check |
|---|---|---|---|
| 960 | 0.1 MB | 0.01 s | 0.15 s |
| 9,800 | 1.2 MB | 0.1 s | 1.7 s |
| 39,600 | 5.1 MB | 0.5 s | 7.3 s |

Coplanar triangles are merged into single faces before writing. Above 20,000 faces the export dialog warns
that MitCad will be slow with the file.

### 6.4 Export modes **[design]**

| Mode | What MitCad gets | Trade-off |
|---|---|---|
| **Hybrid** (recommended) | Real features driven by your parameters where the script maps cleanly; faceted solids for the rest | Changing a parameter in MitCad updates only the mapped parts |
| **Faceted solid** | One exact solid matching the preview | Parameters are listed but drive nothing |

The dialog states before saving how much is live, e.g. "7 of 9 parts parametric; `hull()` on line 42 is a
fixed solid". In both modes, parameters that drive nothing get the comment "Reference only".

### 6.5 Mapping `.scad` to `.mitcad`

**Parameters**

| OpenSCAD | `.mitcad` |
|---|---|
| Number | `unit: ""`. OpenSCAD numbers have no units, and MitCad reads a plain number as mm or degrees where one is needed **[tested]** |
| Annotated range | `min`, `max`, `step`, `widget: "slider"` |
| Guessed range | Not exported; it is our guess, not your intent |
| Boolean | `1` or `0`, `type: "boolean"` |
| String | `'text'`, `unit: "Text"`, quotes doubled |
| Dropdown | `values`, `value_labels`, `type: "choice"` |
| Vector `size` | `size_x`, `size_y`, `size_z`, `size_w` |
| Group, description | `group` (any `/` becomes `-`), `help` |
| Reserved or invalid name (`$fn`, `m`, `in`, `E`, `PI`, `max`, `round`…) | Renamed, e.g. `fn_`, `m_1`; original kept in `label` |

**Limit trap [tested]:** MitCad clamps to `min`/`max` and snaps to `step` when it opens a file. A value of
10.25 with step 0.5 becomes 10.5. If the current value is off-step we leave out `step`, and if it is out of
range we widen the range, so the model never changes on opening.

**Geometry**

| OpenSCAD | Hybrid export |
|---|---|
| `cube` | `box`; `center=true` uses corner `-size/2` and `symmetric` |
| `cylinder` | `cylinder`, or `cone` if the radii differ |
| `sphere` | `sphere` |
| Fixed `translate` / `rotate` | Baked into the primitive's `plane` |
| `translate` / `rotate` using parameters | Position on the plane where possible, otherwise `move`. Both apply X, then Y, then Z |
| Fixed `scale` / `mirror` | Taken into the shape's own sizes and position |
| Uniform `scale` using a parameter | `scale` |
| `union` | `combine` `join` with `one_body: true` |
| `difference` | `combine` `cut` |
| `intersection` | Chain of two-body `intersect` steps, because MitCad treats several tools as their union |
| `for` | Unrolled at the current count |
| `hull`, `minkowski`, `polyhedron`, extrusions, `text`, imports | `base` solid, with its colour |
| Vectors of another kind, such as nested lists | Not written; the report names them |

**A subtree falls back to a faceted solid when:**
- a round shape has an explicit `$fn` below 24, so `$fn=6` hexagons stay hexagons;
- it is skewed, or is a stretched sphere or cylinder;
- a `difference` splits a part into several pieces, because later features would only see the first piece;

Where a parameter also acts in a way no formula follows (`if`, a loop count, `%`, `atan2`), the shape is written
as it is now, and the report and the parameter's comment say that this parameter drives only part of the model.

All other round shapes become **true** cylinders and spheres in MitCad. With OpenSCAD's coarse default `$fa` and
`$fs`, the preview shows visible facets, so volumes can differ by several percent (17 % at worst in the examples).
Use the faceted mode when the facets matter.

Parts that lie apart become separate bodies. If a parameter later makes them overlap in MitCad, they stay separate.

### 6.6 Example
A plate with a centred hole. MitCad's own expression engine accepts every parameter below and gives the
values shown **[tested]**. MitCad's loader also opens the complete file and rebuilds it to one body.

```json
{
  "format": "mitcad",
  "version": 2,
  "units": { "length": "mm", "angle": "deg" },
  "parameters": [
    { "name": "width", "expression": "60", "unit": "", "value": 60.0, "comment": "",
      "published": true, "group": "Plate", "min": "20", "max": "120", "step": "1",
      "type": "number", "help": "Plate width", "widget": "slider" },
    { "name": "depth", "expression": "40", "unit": "", "value": 40.0, "comment": "",
      "published": true, "group": "Plate", "min": "20", "max": "100", "step": "1",
      "type": "number", "widget": "slider" },
    { "name": "thick", "expression": "10", "unit": "", "value": 10.0, "comment": "",
      "published": true, "group": "Plate" },
    { "name": "hole_d", "expression": "12", "unit": "", "value": 12.0, "comment": "",
      "published": true, "group": "Hole", "min": "2", "max": "30", "step": "0.5",
      "type": "number", "widget": "slider" },
    { "name": "d1", "expression": "width", "unit": "mm", "value": 60.0, "comment": "Box1 length", "owner": "F1" },
    { "name": "d2", "expression": "depth", "unit": "mm", "value": 40.0, "comment": "Box1 width", "owner": "F1" },
    { "name": "d3", "expression": "thick", "unit": "mm", "value": 10.0, "comment": "Box1 height", "owner": "F1" },
    { "name": "d4", "expression": "width / 2", "unit": "mm", "value": 30.0, "comment": "Cylinder1 x", "owner": "F2" },
    { "name": "d5", "expression": "depth / 2", "unit": "mm", "value": 20.0, "comment": "Cylinder1 y", "owner": "F2" },
    { "name": "d6", "expression": "hole_d", "unit": "mm", "value": 12.0, "comment": "Cylinder1 diameter", "owner": "F2" },
    { "name": "d7", "expression": "thick + 2", "unit": "mm", "value": 12.0, "comment": "Cylinder1 height", "owner": "F2" }
  ],
  "features": [
    { "uid": "F1", "name": "Box1", "type": "box", "plane": "xy", "corner": [0.0, 0.0],
      "length": "d1", "width": "d2", "height": "d3", "operation": "new_body" },
    { "uid": "F2", "name": "Cylinder1", "type": "cylinder",
      "plane": { "origin": [0.0, 0.0, -1.0], "normal": [0.0, 0.0, 1.0], "x_axis": [1.0, 0.0, 0.0] },
      "center": ["d4", "d5"], "diameter": "d6", "height": "d7", "operation": "new_body" },
    { "uid": "F3", "name": "Combine1", "type": "combine",
      "target": "F1.b0", "tools": ["F2.b0"], "operation": "cut" }
  ],
  "bodies": [ { "uid": "F1.b0", "name": "Plate" } ]
}
```

---

## 7. User interface

```
+------------------------------------------------------------------------------+
| File  Edit  View  Help                  bracket.scad *          [Light/Dark] |
+---------------------+--------------------------------------+-----------------+
| PARAMETERS  [reset] |                                      | CODE   [hide]   |
| [ filter...       ] |                                      |                 |
| v Plate             |                                      | 1  width = 60;  |
|   Width          mm |            3D viewport               | 2  ...          |
|   ---O------- [ 60] |                                      |                 |
|   Depth          mm |     orbit / pan / zoom, grid         |                 |
|   --O-------- [ 40] |                                      |                 |
| > More parameters   |   [Fit] [Top] [Front] [Right] [Iso]  |                 |
+---------------------+--------------------------------------+-----------------+
| Ready | 1,284 triangles | 60 x 40 x 10 mm | 18 ms                            |
+------------------------------------------------------------------------------+
```

- The sidebar is 320 px and resizable. The code pane is **hidden by default**, so no code reading is needed.
- Each slider has a number box. Arrow keys nudge by one step, Shift+arrow by ten. Double-clicking the label
  resets that value.
- The mouse wheel scrolls the panel and never changes a slider by accident.
- Viewport: left-drag orbits, right- or middle-drag pans, the wheel zooms to the cursor, `F` fits.
- File menu: New, Open, Recent, Save, Save As, `Export` as `.mitcad`, STEP, a script for Fusion (`.f3d`), or STL.
- Drag and drop opens a `.scad`. If the file changes on disk it reloads, asking first if you have unsaved edits.
- Fonts: Inter for the window, JetBrains Mono for code. Both are embedded.
- Keys: `F` fits, `1` to `4` pick a view, `Ctrl+E` exports to `.mitcad`.

**Style:** flat, 1 px borders, 6 px corners, 8 px spacing grid, 14 px text, embedded fonts.

| Role | Dark | Light |
|---|---|---|
| Background | `#14171C` | `#F4F6F8` |
| Panel | `#1B1F26` | `#FFFFFF` |
| Raised / input | `#242A33` | `#EEF1F5` |
| Border | `#323A46` | `#CBD3DD` |
| Text | `#E6EAF0` | `#1B2230` |
| Muted text | `#9AA5B4` | `#566273` |
| Accent | `#2DD4BF` | `#0B7A6E` |
| Text on accent | `#06201C` | `#FFFFFF` |
| Warning / error | `#F5B14C` / `#FF7A7A` | `#8F5600` / `#B42323` |

| Syntax | Dark | Light |
|---|---|---|
| Keyword | `#C4A5FF` | `#6D3FC9` |
| Built-in | `#6CB8FF` | `#1762A8` |
| Number | `#F5B14C` | `#8F5600` |
| String | `#9BD88A` | `#2C6E22` |
| Special `$var` | `#FF9BB3` | `#A82B56` |
| Comment | `#8593A5` | `#5F6B7A` |

**[tested]** Every text colour has at least 4.6:1 contrast on its panel, raised or editor background, above
the 4.5:1 WCAG AA level. Syntax colours are for the editor background (`#14171C` / `#FFFFFF`).

---

## 8. Licensing
This is information, not legal advice.
- **OpenSCAD is GPL-2.0-or-later.** Its source is used here to learn behaviour and syntax. No code is copied
  or translated line by line. If you publish the app, whether it counts as a derived work is a question for
  someone qualified.
- **`openscad.exe` is not bundled**, because shipping it would bring GPL obligations.
- **MitCad is MIT**, so reusing its code is allowed with its notice kept.
- The proposed main crates are under MIT, Apache-2.0 or similar permissive licences. An `about` page will
  list the notices for every dependency.

---

## 9. Verification and risks

**Phase 2 tests**
- Annotation tests for every row in §4.1, plus the differences in §4.2.
- Rewriter: change each parameter in the bundled example scripts, then check that only the value's bytes
  differ and that the result parses back to the new value.
- Geometry: volume and bounding box against `openscad.exe` for the supported examples.
- `.mitcad`: a **development-only** test tool loads our files with MitCad's own Rust loader from
  `Mitcad-0.98.0\core\model` (`Document::from_json_at` with its mock kernel). It is never part of the app.
- One manual check in the MitCad 0.98.0 app: **done**. `plate.mitcad` opened, and changing `width` to 80 moved the hole's centre to 40.

| Risk | Handling |
|---|---|
| Our volumes have not been compared with real OpenSCAD output yet | Run the oracle test in §10 on your PC |
| `manifold-rust` is a young library | Kept behind one small interface so it can be replaced |
| Heavy scripts exceed the 250 ms target | Draft mode, caching and cancellation (§5) |
| MitCad's format may change | We target 0.98.0 / version 2. Its loader also converts older version 1 files |

---

## 10. Phase 2 results

Everything here ran on Linux. For Windows the library type-checks, but nothing has been linked or run there.

| Check | Result |
|---|---|
| `cargo test` | 53 tests pass |
| Bundled OpenSCAD examples | 41 of 48 evaluate. 7 need DXF import or `surface()`: `example007`, `008`, `009`, `010`, `013`, `015`, `surface_image`. Of the 41, 35 give a solid, 4 are flat (2D), `echo` has no model, and `example023` needs the MCAD library |
| Rewriter, every parameter in every example | Only the value's bytes change, and it parses back |
| MitCad's own loader | Opens all 160 test exports without a warning |
| OCCT 8.0.1 rebuild, faceted mode | 35 of 35 volumes match ours to 0.001 %. 34 are valid solids |
| OCCT 8.0.1 rebuild, hybrid mode | 35 of 35 are valid solids |
| Changing a parameter in the exported file, compared with changing it in the script | 45 small scripts. Where the report calls a parameter fully live, volume and centre of mass match. One script's parts overlap after the change and stay separate bodies, as §6.5 says |

**Known limit:** `example017` in faceted mode has parts that meet along a mere edge. OCCT calls that solid
invalid, and the export report warns about it. Its hybrid export is valid.

**On your PC**, in this folder (Rust 1.95 or newer):
```
cargo test
cargo test --release --test openscad -- --ignored --nocapture
```
The second command compares volumes with `openscad-2021.01\openscad.exe` and can take many minutes.

---

## 11. Phase 3 results

`cargo build --release` gives `target\release\OpenSliderCAD.exe`. Its icon, version and manifest come from the
ready-made `assets\windows\app.res`, so no resource compiler is needed.

The Windows program was built here with the GNU toolchain and run under **Wine**, a Windows compatibility
layer. It has **not** been built with MSVC or run on real Windows yet; for MSVC the code type-checks.

| Tried in the Windows program under Wine | Result |
|---|---|
| Start, 3D view, moving a slider | Works |
| Open and export through the native file dialogs | Works. The exported `.mitcad` passed MitCad's loader and rebuilt to a valid solid |
| STL export, settings beside the `.exe`, question about unsaved changes, exit | Works |
| Size of the `.exe` | About 21 MB, one file |

Tried in the Linux build only: code pane, messages, mistakes in a script, light look, range dialog, loading
presets, saving a script, reloading a file changed by another program.

`cargo test` had 65 tests on Linux and 64 on Windows at this point; one uses a stand-in shell script for OpenSCAD.

**Not tried at all:** drag and drop, saving and deleting presets, "Calculate with OpenSCAD" with the real
`openscad.exe`, and screens with a scale other than 100 %.

---

## 12. STEP and Fusion

### 12.1 STEP
Written directly, as AP214 with exact solids. No parameters: STEP has no place for them.
- Round walls of 24 or more pieces between two full circles become true cylinders and cones. This can be turned
  off, and then the file matches the preview exactly.
- Everything else stays flat-faced: spheres made of few pieces, partly cut cylinders, curved extrusions, text.
- Colours are not written.

**[tested]** 36 designs (35 examples and the sample) read back with OCCT 8.0.1: volumes match, and 35 are valid.
The exception is `example017`, as in §10.

### 12.2 Fusion (`.f3d`)
`.f3d` is Autodesk's own format, without a public description. MitCad's notes on it (`core/f3d/ASM_FORMAT.md`)
cover the solids well, but its notes on parameters and timeline are marked as only partly certain, and nothing
here could check whether Fusion accepts such a file. So Fusion writes the file itself:
- The export is a folder with a Python script and its manifest, as Fusion wants them.
- Run once in Fusion, the script adds the user parameters, builds sketches, extrusions, moves and combines with the
  same formulas as the `.mitcad` export, and saves `<name>.f3d` in its folder.
- Parts without a matching feature come along inside the script as STEP solids.
- A parameter whose name Fusion keeps for itself gets another one, and the script says so.
- Text parameters are left out.

**[tested]** against a stand-in for Fusion's API built on OCCT, which also checks units: all 36 designs build to
the volume of the `.mitcad` export, apart from the difference that true circles make (0.5 % at most). Changing
parameters gives the same results as in §10. **First run in Fusion (29 December 2026):** the parameters, the plate and the first cylinder were built; then
`MoveFeatures.createInput2` refused a second argument that the script passed. The stand-in had the same mistake.
Fixed, and the move, revolve, combine, scale, import, base feature and export calls were checked against
Autodesk's API reference. **The corrected script ran completely in Fusion on 30 December 2026** (the sample; cones, spheres,
scaling and fixed solids have not been tried there). A second run does not overwrite an
earlier `.f3d`; it saves as `<name>-2.f3d`.

`cargo test` now has 69 tests on Linux and 68 on Windows.

---

## 13. Linked sliders and surfaces

On by default; switched with the **Highlight** button, `View → Link sliders and surfaces`, or `H`.
- Pointing at a slider marks the surfaces it moves. Hidden ones show faintly through the rest. The marks stay
  while the slider is dragged.
- Pointing at a surface marks it and its sliders, and names them. A click brings the first slider into view.

**How it is found** (`src/links.rs`, `src/geom/skin.rs`): each parameter is moved one step down and one step up in
the background, and the results are compared with the model. Nothing is read out of the script, so loops,
conditions and any formula work.
- A surface is what is bounded by a visible edge; the pieces of a round wall count as one.
- *Moves* means: it is somewhere else afterwards. A side that only gets longer or wider is not marked. So `width`
  marks the end of a plate, not its top.
- A value that takes more than 4 seconds, or gives an error, is left out, and the view says so.
- During the coarse preview of slow scripts nothing is marked until the slider rests.
- Hidden parameters such as `$fn` are named only when they are shown in the sidebar.
- Single edges are not linked on their own; the surface under the pointer counts.

Time for all parameters of OpenSCAD's examples: under half a second for most, 5 s at most, always in the background.

`cargo test` now has 80 tests on Linux and 79 on Windows.
