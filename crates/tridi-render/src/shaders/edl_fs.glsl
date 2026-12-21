
uniform sampler2D colorTex;
uniform sampler2D depthTex;
uniform float near;
uniform float far;
uniform int ortho;
uniform vec2 px;
uniform float strength;
in vec2 uv;
layout (location = 0) out vec4 outColor;
// log2 of the eye-space distance: an orthographic depth is linear, a
// perspective one hyperbolic
float logz(float d) {
    if (ortho == 1) return log2(near + d * (far - near));
    float z = d * 2.0 - 1.0;
    return log2(2.0 * near * far / (far + near - z * (far - near)));
}
void main() {
    float d = texture(depthTex, uv).r;
    if (d >= 1.0) discard;
    float c = logz(d);
    float s = 0.0;
    for (int i = 0; i < 8; i++) {
        float a = float(i) * 0.785398;
        float n = texture(depthTex, uv + vec2(cos(a), sin(a)) * px).r;
        s += max(0.0, c - (n >= 1.0 ? log2(far) : logz(n)));
    }
    // half its color at the darkest: a far point seen through a gap in a
    // sparse cloud stays its color, not a black speck
    vec4 color = texture(colorTex, uv);
    outColor = vec4(color.rgb * max(exp(-strength * s), 0.5), color.a);
    gl_FragDepth = d;
}