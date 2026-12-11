// The pill as loose pixels. Slot 0 says for each cell which pixel of the pill is there now
// (red: its column, green: its row, blue: how), slot 1 what the
// screen shows there, slot 2 what the pill showed while it listened.
// Blue: 0 nothing, 1-239 loose (upper half: how solid, lower: its luck), 240-254 burning, 255 whole.

const CELL: f32 = 2.0;

fn corner() -> vec2<f32> { return vec2<f32>(rune_param(1u), rune_param(2u)); }
fn pill() -> vec2<f32> { return vec2<f32>(rune_param(3u), rune_param(4u)); }

// Below zero inside the pill.
fn outside(p: vec2<f32>) -> f32 {
    let half = pill() * 0.5;
    let q = abs(p - corner() - half) - half + vec2<f32>(half.y);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - half.y;
}

fn middle(cell: vec2<f32>) -> vec2<f32> { return (cell + 0.5) * CELL; }

// What the pill showed here while it listened, bright enough to fly.
fn heard(at: vec2<f32>) -> vec3<f32> {
    let seen = rune_tex2_srgb((at - corner()) / pill()).rgb;
    return seen * max(1.0, 0.78 / max(max(seen.r, max(seen.g, seen.b)), 0.05));
}

fn shown(p: vec2<f32>) -> vec4<f32> { return rune_sample_srgb(p / u_rune.size); }

fn over(top: vec4<f32>, low: vec4<f32>) -> vec4<f32> {
    let a = top.a + low.a * (1.0 - top.a);
    if (a <= 0.001) { return vec4<f32>(0.0); }
    return vec4<f32>((top.rgb * top.a + low.rgb * low.a * (1.0 - top.a)) / a, a);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let p = in.uv * u_rune.size;
    let cell = floor(p / CELL);
    let centre = middle(cell);
    let at = centre / u_rune.size;
    let said = round(rune_tex0_srgb(at) * 255.0);
    let how = said.b;

    if (how >= 240.0) {
        if (how >= 255.0) { return rune_from_srgb(shown(p)); }
        var held = shown(centre);
        held = vec4<f32>(mix(held.rgb, mix(heard(centre), vec3<f32>(1.0), 0.2), (how - 240.0) / 14.0 * 0.8), held.a);
        return rune_from_srgb(held);
    }
    var low = vec4<f32>(0.0);
    if (outside(p) > 0.5 || outside(centre) > 0.0) {
        low = shown(p);
        low.a *= rune_param(0u);
    }
    if (how < 16.0) { return rune_from_srgb(low); }

    let home = middle(said.rg);
    let solid = floor(how / 16.0) / 14.0;
    let luck = (how % 16.0) / 15.0;
    let seen = shown(home);
    let lit = saturate((max(seen.r, max(seen.g, seen.b)) - 0.12) * 2.0);
    // The dark of the pill mostly just goes; what was drawn on it flies.
    if (luck > mix(0.4, 1.0, lit)) { return rune_from_srgb(low); }

    // Deeper over a light screen, and at last the colour of what it flies over.
    let under = rune_tex1_srgb(at);
    let light = dot(under.rgb, vec3<f32>(0.3, 0.59, 0.11)) * under.a;
    let most = max(under.r, max(under.g, under.b));
    let colour = (most - min(under.r, min(under.g, under.b))) * under.a;
    let vivid = under.rgb / max(most, 0.01) * mix(1.0, 0.6, light);
    var rgb = mix(seen.rgb * mix(1.0, 0.45, light), heard(home) * mix(1.0, 0.7, light), mix(0.95, 0.25, lit));
    rgb = mix(rgb, vivid, saturate(colour * 1.6) * (1.0 - solid));
    return rune_from_srgb(over(vec4<f32>(rgb, solid * mix(0.88, 1.0, lit)), low));
}
