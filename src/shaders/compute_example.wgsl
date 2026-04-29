@group(0) @binding(0)
var output_texture: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(output_texture);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }

    let uv = vec2<f32>(id.xy) / vec2<f32>(size);
    let center = uv - vec2<f32>(0.5, 0.5);
    let distance = length(center);
    let ring = 0.5 + 0.5 * cos(80.0 * distance);

    let color = vec4<f32>(
        uv.x,
        uv.y,
        ring * (1.0 - smoothstep(0.2, 0.7, distance)),
        1.0,
    );

    textureStore(output_texture, vec2<i32>(id.xy), color);
}
