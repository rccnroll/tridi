
uniform mat4 mvp;
uniform float psize;
uniform int mode;
uniform int axis;
uniform vec3 tint;
uniform vec3 rampA;
uniform vec3 rampB;
uniform vec3 scale[5];
uniform float lo;
uniform float span;
in vec3 pos;
in uvec4 color;
in vec3 normal;
in float scalar;
out vec3 col;
void main() {
    gl_Position = mvp * vec4(pos, 1.0);
    gl_PointSize = psize;
    if (mode == 0) {
        col = vec3(color.rgb) / 255.0;
    } else if (mode == 1) {
        col = tint;
    } else if (mode == 2) {
        col = normal * 0.5 + 0.5;
    } else {
        float s = axis == 0 ? pos.x : axis == 1 ? pos.y : axis == 2 ? pos.z : scalar;
        float t = clamp((s - lo) / span, 0.0, 1.0);
        if (mode == 3) {
            col = mix(rampA, rampB, t);
        } else {
            float x = t * 4.0;
            int i = int(min(floor(x), 3.0));
            col = mix(scale[i], scale[i + 1], x - float(i));
        }
    }
}