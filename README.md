# Open Slider CAD

A Windows desktop app that opens OpenSCAD-style `.scad` scripts and gives every parameter a slider. Move a slider
and the 3D model follows, without touching the code. It is written in pure Rust, works offline and is a single
portable `.exe`.

![Screenshot](/screenshot.png)

## Features

- **Automatic sliders** for the numbers in a script, plus checkboxes, dropdowns and text boxes. OpenSCAD's
  Customizer comments (ranges, groups, descriptions) are understood.
- **Live 3D preview** while you drag.
- **Linked sliders and surfaces:** point at a slider to see which surfaces it moves, or at a surface to see which
  sliders move it. Switch it with the Highlight button or `H`.
- **Export to `.mitcad`** with parameters that stay editable where the script allows it.
- **Export to STEP and STL**, and as a script that builds the design in Fusion and saves it as `.f3d`.
- **Presets** in OpenSCAD's own format.
- **Code editor**, hidden until you want it. Moving a slider changes only that value in the script.
- **Dark and light look.** Settings are kept beside the `.exe`.

Not supported yet: DXF, SVG, AMF, 3MF and OFF import, `surface()` and `$t` animation.

## Build

Needs Windows 10 or later (x64) and Rust 1.95 or newer with the MSVC toolchain.

```
cargo build --release
```

The program is then at `target\release\OpenSliderCAD.exe`.

## Tests

```
cargo test
```

Some extra checks need the OpenSCAD 2021.01 folder (`openscad-2021.01`) or the MitCad 0.98.0 source
(`Mitcad-0.98.0`) in the project folder. They are not part of this repository.

## More

[SPEC.md](SPEC.md) describes the design, the file formats and what has been tested.
Notices for fonts and libraries are in [assets/THIRD-PARTY.txt](assets/THIRD-PARTY.txt).
