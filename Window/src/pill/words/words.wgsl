// Words over the landscape. Slot 0 the words (red: letters, green: the space around them), slot 1
// the sparks, slot 2 how much of the letters shows; the last two in pixels of the landscape.

fn size() -> vec2<f32> { return vec2<f32>(rune_param(1u), rune_param(2u)); }

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let dim = rune_param(0u);
    let p = in.uv * size();
    let cell = (floor(p / rune_param(3u)) + 0.5) * rune_param(3u) / size();
    let land = rune_sample_srgb(in.uv);
    let word = rune_tex0_srgb(in.uv);
    let there = rune_tex2_srgb(cell).r;
    let room = smoothstep(0.0, 0.45, word.g) * there;

    var col = land.rgb * mix(1.0, 0.5, dim) * mix(1.0, 0.3, room);
    let spark = rune_tex1_srgb(cell).rgb * land.a;
    col = col + spark * (1.0 - col);
    col = mix(col, vec3<f32>(land.a), saturate(word.r * 1.08) * there);
    return rune_from_srgb(vec4<f32>(col, land.a));
}
