// A small sample to try the sliders with. File > Open loads your own script.

/* [Plate] */
// Outer width (mm)
width = 80; // [30:1:160]
// Outer depth (mm)
depth = 50; // [30:1:120]
thickness = 6; // [2:0.5:20]

/* [Holes] */
hole_diameter = 5; // [2:0.5:12]
// From the edge to the middle of a hole (mm)
hole_inset = 8; // [5:0.5:14]

/* [Post] */
show_post = true;
post_height = 25;
post_wall = 3;

/* [Hidden] */
$fn = 64;

module hole(x, y) {
    translate([x, y, -1]) cylinder(d = hole_diameter, h = thickness + 2);
}

difference() {
    cube([width, depth, thickness]);
    hole(hole_inset, hole_inset);
    hole(width - hole_inset, hole_inset);
    hole(hole_inset, depth - hole_inset);
    hole(width - hole_inset, depth - hole_inset);
}

if (show_post) {
    translate([width / 2, depth / 2, thickness - 1]) difference() {
        cylinder(d = 24, h = post_height + 1);
        translate([0, 0, 1]) cylinder(d = 24 - 2 * post_wall, h = post_height + 1);
    }
}
