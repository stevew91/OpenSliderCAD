//! Open Slider CAD. All of the engine is here, without any user interface;
//! [`app`] is the window.
//!
//! * [`scad`]: the OpenSCAD language (lexer, parser, evaluator)
//! * [`params`]: Customizer parameters, slider ranges and source rewriting
//! * [`geom`]: turns an evaluated design into meshes
//! * [`export`]: `.mitcad` and STL writers
//! * [`preview`]: debounced, cancellable background evaluation

pub mod app;
pub mod export;
pub mod geom;
pub mod links;
pub mod params;
pub mod preview;
pub mod scad;
