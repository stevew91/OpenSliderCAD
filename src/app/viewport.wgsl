struct Scene {
    matrix: mat4x4<f32>,
    // Towards the right, up and the viewer; the last one's fourth number is
    // how far lines are kept from faces.
    right: vec4<f32>,
    up: vec4<f32>,
    back: vec4<f32>,
    // For parts without a colour of their own.
    plain: vec4<f32>,
    edge: vec4<f32>,
    grid: vec4<f32>,
    // The middle of the grid, its spacing and how far it goes.
    ground: vec4<f32>,
}
@group(0) @binding(0) var<uniform> scene: Scene;

struct Corner {
    // Marked surfaces are drawn again at exactly the same depth.
    @builtin(position) @invariant at: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn part_vertex(@location(0) p: vec3<f32>, @location(1) n: vec4<f32>, @location(2) c: vec4<f32>) -> Corner {
    var out: Corner;
    out.at = scene.matrix * vec4(p, 1.0);
    out.normal = n.xyz;
    out.color = select(c, scene.plain, c.a == 0.0);
    return out;
}

@fragment
fn part_fragment(v: Corner) -> @location(0) vec4<f32> {
    let w = normalize(v.normal);
    let n = vec3(dot(w, scene.right.xyz), dot(w, scene.up.xyz), dot(w, scene.back.xyz));
    let key = max(dot(n, normalize(vec3(-0.45, 0.65, 0.75))), 0.0);
    let fill = max(dot(n, normalize(vec3(0.8, -0.1, 0.5))), 0.0);
    let light = 0.42 + 0.5 * key + 0.16 * fill;
    // The result is multiplied by its opacity.
    return vec4(v.color.rgb * light * v.color.a, v.color.a);
}

@vertex
fn edge_vertex(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    // A little in front of the faces it belongs to.
    return scene.matrix * vec4(p + scene.back.xyz * scene.back.w, 1.0);
}

@fragment
fn edge_fragment() -> @location(0) vec4<f32> {
    return vec4(scene.edge.rgb * scene.edge.a, scene.edge.a);
}

struct Ground {
    @builtin(position) at: vec4<f32>,
    @location(0) p: vec2<f32>,
}

@vertex
fn grid_vertex(@builtin(vertex_index) i: u32) -> Ground {
    let corner = vec2(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    let p = scene.ground.xy + corner * scene.ground.w;
    var out: Ground;
    // A little behind a face that lies on the ground.
    out.at = scene.matrix * vec4(vec3(p, 0.0) - scene.back.xyz * scene.back.w, 1.0);
    out.p = p;
    return out;
}

// How much of a pixel the lines at every whole number cover.
fn lines(p: vec2<f32>, width: f32) -> f32 {
    let d = max(fwidth(p), vec2(1e-6));
    let near = abs(fract(p - 0.5) - 0.5) / d;
    // Lines closer than a few pixels would only flicker.
    let sparse = clamp(vec2(0.35) - d, vec2(0.0), vec2(0.35)) / 0.35;
    let cover = clamp(vec2(width + 0.5) - near, vec2(0.0), vec2(1.0)) * sparse;
    return max(cover.x, cover.y);
}

@fragment
fn grid_fragment(v: Ground) -> @location(0) vec4<f32> {
    let step = scene.ground.z;
    var alpha = max(lines(v.p / step, 0.25) * 0.35, lines(v.p / step / 10.0, 0.4) * 0.8);
    var color = scene.grid.rgb;
    let axis = clamp(vec2(1.3) - abs(v.p) / max(fwidth(v.p), vec2(1e-6)), vec2(0.0), vec2(1.0));
    if axis.y > 0.0 {
        color = mix(color, vec3(0.86, 0.30, 0.30), axis.y);
        alpha = max(alpha, axis.y);
    }
    if axis.x > 0.0 {
        color = mix(color, vec3(0.36, 0.66, 0.30), axis.x);
        alpha = max(alpha, axis.x);
    }
    let fade = 1.0 - smoothstep(0.35, 1.0, length(v.p - scene.ground.xy) / scene.ground.w);
    alpha *= fade * scene.grid.a;
    return vec4(color * alpha, alpha);
}
