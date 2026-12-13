//! Deterministic 2D production assets (PRD Section 15).
//!
//! * `build_cutout_character` turns a persistent `CharacterSpecIR` into a
//!   layered, bone-parented cutout puppet (torso → head → eyes/mouth/hair,
//!   torso → arms, torso → legs) with explicit transform keyframes for the
//!   requested action and frame-by-frame replacement drawings for blinks,
//!   expressions and lip-sync.
//! * `build_background_2d` paints a layered background from an
//!   `EnvironmentSpecIR` (sky, sun/moon, far hills, ground, vegetation or
//!   architecture) using a seeded deterministic generator.
//!
//! Everything is computed here in Rust so the SceneIR is renderer
//! independent: the Blender adapter only replays strokes and keyframes.
//!
//! Coordinate system: 2D space is the XZ plane (x right, z up). The default
//! 2D camera frames x ∈ [-5, 5], z ∈ [0, 5.625] (16:9). `z_depth` pushes a
//! layer into the screen (larger = further back).

use std::f32::consts::{PI, TAU};

use sceneforge_core::scene_ir::{
    CharacterSpecIR, EnvironmentSpecIR, Frame2dIR, Keyframe2dIR, Layer2dSpecIR, Stroke2dIR,
};

/// Ground line height in 2D screen space.
pub const GROUND_Z: f32 = 0.9;
const OUTLINE: [f32; 4] = [0.08, 0.06, 0.07, 1.0];

// ---------------------------------------------------------------------------
// Geometry helpers
// ---------------------------------------------------------------------------

fn p(x: f32, z: f32) -> [f32; 3] {
    [x, 0.0, z]
}

fn poly(points: &[(f32, f32)], fill: [f32; 4], line_width: f32) -> Stroke2dIR {
    Stroke2dIR {
        points: points.iter().map(|&(x, z)| p(x, z)).collect(),
        color: OUTLINE,
        line_width,
        fill: Some(fill),
        cyclic: true,
    }
}

fn line(points: &[(f32, f32)], color: [f32; 4], line_width: f32) -> Stroke2dIR {
    Stroke2dIR {
        points: points.iter().map(|&(x, z)| p(x, z)).collect(),
        color,
        line_width,
        fill: None,
        cyclic: false,
    }
}

fn ellipse(cx: f32, cz: f32, rx: f32, rz: f32, segments: usize) -> Vec<(f32, f32)> {
    (0..segments)
        .map(|i| {
            let a = i as f32 / segments as f32 * TAU;
            (cx + rx * a.cos(), cz + rz * a.sin())
        })
        .collect()
}

fn arc(cx: f32, cz: f32, r: f32, a0: f32, a1: f32, segments: usize) -> Vec<(f32, f32)> {
    (0..=segments)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / segments as f32;
            (cx + r * a.cos(), cz + r * a.sin())
        })
        .collect()
}

/// Rounded limb from the pivot (0,0) straight down to `-length`.
fn limb(width: f32, length: f32) -> Vec<(f32, f32)> {
    let hw = width / 2.0;
    let mut pts = vec![(-hw, 0.0), (-hw * 0.9, -length + hw)];
    pts.extend(arc(0.0, -length + hw, hw * 0.9, PI, TAU, 6).into_iter().skip(1));
    pts.push((hw, 0.0));
    pts
}

fn shade(c: [f32; 4], k: f32) -> [f32; 4] {
    [
        (c[0] * k).clamp(0.0, 1.0),
        (c[1] * k).clamp(0.0, 1.0),
        (c[2] * k).clamp(0.0, 1.0),
        c[3],
    ]
}

/// Small deterministic LCG so backgrounds are reproducible from the env seed.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_f32(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32) / ((1u64 << 24) as f32)
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next_f32()
    }
}

fn layer(id: String, kind: &str, z_depth: f32, pivot: [f32; 2], parent: Option<String>) -> Layer2dSpecIR {
    Layer2dSpecIR {
        id,
        style: "cutout".into(),
        source_path: None,
        z_depth,
        strokes: vec![],
        kind: kind.into(),
        parent,
        pivot,
        keyframes: vec![],
        frames: vec![],
    }
}

// ---------------------------------------------------------------------------
// Motion
// ---------------------------------------------------------------------------

/// Sample a periodic motion every `step` frames over the shot.
fn sample<F: Fn(f32) -> Keyframe2dIR>(frames: u32, step: u32, f: F) -> Vec<Keyframe2dIR> {
    let mut out = Vec::new();
    let mut t = 0;
    while t < frames {
        out.push(f(t as f32));
        t += step.max(1);
    }
    out.push(f(frames.saturating_sub(1) as f32));
    out.dedup_by(|a, b| a.frame_offset == b.frame_offset);
    out
}

fn key(frame: f32, offset: [f32; 2], rot: f32) -> Keyframe2dIR {
    Keyframe2dIR {
        frame_offset: frame.round().max(0.0) as u32,
        offset,
        rotation_deg: rot,
        scale: 1.0,
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Default)]
struct PuppetMotion {
    root: Vec<Keyframe2dIR>,
    head: Vec<Keyframe2dIR>,
    arm_l: Vec<Keyframe2dIR>,
    arm_r: Vec<Keyframe2dIR>,
    leg_l: Vec<Keyframe2dIR>,
    leg_r: Vec<Keyframe2dIR>,
}

/// Build deterministic cutout motion for a library action name.
fn puppet_motion(action: &str, frames: u32, travel: (f32, f32), unit: f32) -> PuppetMotion {
    let a = action.to_lowercase();
    let n = frames.max(2) as f32;
    let travel_at = |t: f32| travel.0 + (travel.1 - travel.0) * (t / (n - 1.0)).clamp(0.0, 1.0);
    let mut m = PuppetMotion::default();

    let cycle = |period: f32, swing: f32, bob: f32, m: &mut PuppetMotion| {
        m.root = sample(frames, 2, |t| {
            let ph = t / period * TAU;
            key(t, [travel_at(t), bob * unit * (2.0 * ph).cos().abs()], 0.0)
        });
        m.leg_l = sample(frames, 2, |t| key(t, [0.0, 0.0], swing * (t / period * TAU).sin()));
        m.leg_r = sample(frames, 2, |t| key(t, [0.0, 0.0], -swing * (t / period * TAU).sin()));
        m.arm_l = sample(frames, 2, |t| key(t, [0.0, 0.0], -0.8 * swing * (t / period * TAU).sin()));
        m.arm_r = sample(frames, 2, |t| key(t, [0.0, 0.0], 0.8 * swing * (t / period * TAU).sin()));
    };

    if a.contains("run") {
        cycle(14.0, 38.0, 0.06, &mut m);
    } else if a.contains("walk") || a.contains("exit") || a.contains("enter") {
        cycle(24.0, 24.0, 0.03, &mut m);
    } else if a.contains("jump") {
        let air = (n * 0.6).max(8.0);
        let start = (n - air) / 2.0;
        m.root = sample(frames, 2, |t| {
            let u = ((t - start) / air).clamp(0.0, 1.0);
            key(t, [travel_at(t), 4.0 * 0.45 * unit * u * (1.0 - u)], 0.0)
        });
        let tuck = |t: f32| if t > start && t < start + air { 28.0 } else { 0.0 };
        m.leg_l = sample(frames, 2, |t| key(t, [0.0, 0.0], tuck(t)));
        m.leg_r = sample(frames, 2, |t| key(t, [0.0, 0.0], -tuck(t)));
        m.arm_l = sample(frames, 2, |t| key(t, [0.0, 0.0], -2.5 * tuck(t)));
        m.arm_r = sample(frames, 2, |t| key(t, [0.0, 0.0], 2.5 * tuck(t)));
    } else if a.contains("wave") {
        m.root = sample(frames, 6, |t| key(t, [travel_at(t), 0.0], 0.0));
        m.arm_r = sample(frames, 2, |t| {
            let raise = ease(t / 10.0);
            key(t, [0.0, 0.0], raise * (135.0 + 20.0 * (t / 8.0 * TAU).sin()))
        });
        m.arm_l = vec![key(0.0, [0.0, 0.0], -6.0)];
    } else if a.contains("dance") {
        m.root = sample(frames, 2, |t| {
            let ph = t / 20.0 * TAU;
            key(t, [travel_at(t) + 0.08 * unit * ph.sin(), 0.04 * unit * (2.0 * ph).cos().abs()], 8.0 * ph.sin())
        });
        m.arm_l = sample(frames, 2, |t| key(t, [0.0, 0.0], -100.0 - 40.0 * (t / 20.0 * TAU).sin()));
        m.arm_r = sample(frames, 2, |t| key(t, [0.0, 0.0], 100.0 - 40.0 * (t / 20.0 * TAU).sin()));
        m.leg_l = sample(frames, 2, |t| key(t, [0.0, 0.0], 12.0 * (t / 20.0 * TAU).sin().max(0.0)));
        m.leg_r = sample(frames, 2, |t| key(t, [0.0, 0.0], -12.0 * (t / 20.0 * TAU).sin().min(0.0)));
    } else if a.contains("sit") {
        m.root = sample(frames, 2, |t| key(t, [travel_at(t), -0.42 * unit * ease(t / 18.0)], 0.0));
        m.leg_l = sample(frames, 2, |t| key(t, [0.0, 0.0], 85.0 * ease(t / 18.0)));
        m.leg_r = sample(frames, 2, |t| key(t, [0.0, 0.0], 85.0 * ease(t / 18.0)));
    } else if a.contains("flute") {
        m.root = sample(frames, 4, |t| key(t, [travel_at(t), 0.0], 2.5 * (t / 48.0 * TAU).sin()));
        m.arm_l = sample(frames, 4, |t| key(t, [0.0, 0.0], -118.0 + 4.0 * (t / 12.0 * TAU).sin()));
        m.arm_r = sample(frames, 4, |t| key(t, [0.0, 0.0], 112.0 + 4.0 * (t / 12.0 * TAU).cos()));
        m.head = sample(frames, 4, |t| key(t, [0.0, 0.0], 5.0 + 3.0 * (t / 48.0 * TAU).sin()));
    } else if a.contains("look_up") || a.contains("sky") {
        m.root = sample(frames, 6, |t| key(t, [travel_at(t), 0.0], 0.0));
        m.head = sample(frames, 2, |t| key(t, [0.0, 0.02 * unit * ease(t / 20.0)], 10.0 * ease(t / 20.0)));
    } else if a.contains("raise_arms") || a.contains("cheer") || a.contains("surprise") {
        m.root = sample(frames, 6, |t| key(t, [travel_at(t), 0.0], 0.0));
        m.arm_l = sample(frames, 2, |t| key(t, [0.0, 0.0], -150.0 * ease(t / 12.0)));
        m.arm_r = sample(frames, 2, |t| key(t, [0.0, 0.0], 150.0 * ease(t / 12.0)));
    } else if a.contains("punch") || a.contains("attack") {
        m.root = sample(frames, 2, |t| key(t, [travel_at(t), 0.0], -6.0 * (t / 16.0 * TAU).sin().max(0.0)));
        m.arm_r = sample(frames, 2, |t| key(t, [0.0, 0.0], 90.0 * (t / 16.0 * TAU).sin().max(0.0)));
    } else if a.contains("turn") {
        m.root = sample(frames, 2, |t| key(t, [travel_at(t), 0.0], 0.0));
        m.head = sample(frames, 2, |t| key(t, [0.0, 0.0], -12.0 * ease(t / 12.0)));
    } else {
        // idle / breathing
        m.root = sample(frames, 4, |t| key(t, [travel_at(t), 0.012 * unit * (t / 72.0 * TAU).sin()], 0.0));
        m.arm_l = sample(frames, 6, |t| key(t, [0.0, 0.0], -4.0 - 2.0 * (t / 72.0 * TAU).sin()));
        m.arm_r = sample(frames, 6, |t| key(t, [0.0, 0.0], 4.0 + 2.0 * (t / 72.0 * TAU).sin()));
    }
    m
}

// ---------------------------------------------------------------------------
// Faces: frame-by-frame expressions, blinks and lip-sync
// ---------------------------------------------------------------------------

fn mouth_strokes(shape: &str, s: f32) -> Vec<Stroke2dIR> {
    let lw = 0.012 * s;
    let dark = [0.32, 0.08, 0.1, 1.0];
    match shape {
        "open" => vec![poly(&ellipse(0.0, -0.11 * s, 0.045 * s, 0.04 * s, 12), dark, lw)],
        "o" => vec![poly(&ellipse(0.0, -0.11 * s, 0.03 * s, 0.035 * s, 12), dark, lw)],
        "frown" => vec![line(&arc(0.0, -0.17 * s, 0.07 * s, 0.25 * PI, 0.75 * PI, 8), OUTLINE, lw)],
        "flat" => vec![line(&[(-0.05 * s, -0.11 * s), (0.05 * s, -0.11 * s)], OUTLINE, lw)],
        "grin" => vec![poly(
            &arc(0.0, -0.07 * s, 0.07 * s, 1.15 * PI, 1.85 * PI, 10),
            [0.95, 0.95, 0.95, 1.0],
            lw,
        )],
        _ => vec![line(&arc(0.0, -0.06 * s, 0.07 * s, 1.2 * PI, 1.8 * PI, 8), OUTLINE, lw)], // smile
    }
}

fn expression_mouth(expression: &str) -> &'static str {
    let e = expression.to_lowercase();
    if e.contains("anger") || e.contains("angry") || e.contains("sad") || e.contains("fear") || e.contains("frown") {
        "frown"
    } else if e.contains("surprise") || e.contains("awe") || e.contains("wonder") || e.contains("shock") {
        "o"
    } else if e.contains("determined") || e.contains("neutral") || e.contains("serious") {
        "flat"
    } else if e.contains("joy") || e.contains("happy") || e.contains("laugh") || e.contains("excite") {
        "grin"
    } else {
        "smile"
    }
}

fn eye_strokes(open: bool, expression: &str, s: f32) -> Vec<Stroke2dIR> {
    let lw = 0.01 * s;
    let mut out = Vec::new();
    let e = expression.to_lowercase();
    for side in [-1.0f32, 1.0] {
        let cx = side * 0.1 * s;
        let cz = 0.02 * s;
        if open {
            let rz = if e.contains("surprise") || e.contains("awe") || e.contains("wonder") { 0.05 } else { 0.04 } * s;
            out.push(poly(&ellipse(cx, cz, 0.035 * s, rz, 12), [1.0, 1.0, 1.0, 1.0], lw));
            out.push(poly(&ellipse(cx, cz - 0.004 * s, 0.018 * s, 0.022 * s, 10), [0.1, 0.07, 0.06, 1.0], lw * 0.5));
        } else {
            out.push(line(&arc(cx, cz + 0.02 * s, 0.035 * s, 1.15 * PI, 1.85 * PI, 6), OUTLINE, lw));
        }
        // brows carry the emotion
        let (tilt, lift) = if e.contains("anger") || e.contains("angry") || e.contains("determined") {
            (-0.025, 0.0)
        } else if e.contains("sad") || e.contains("fear") {
            (0.025, 0.0)
        } else if e.contains("surprise") || e.contains("awe") || e.contains("wonder") {
            (0.0, 0.025)
        } else {
            (0.0, 0.0)
        };
        let inner = (cx - side * 0.04 * s, cz + (0.075 + lift + tilt) * s);
        let outer = (cx + side * 0.04 * s, cz + (0.075 + lift - tilt) * s);
        out.push(line(&[inner, outer], OUTLINE, lw * 1.4));
    }
    out
}

fn blink_frames(frames: u32, expression: &str, s: f32, seed: u64) -> Vec<Frame2dIR> {
    let mut out = vec![Frame2dIR {
        frame_offset: 0,
        strokes: eye_strokes(true, expression, s),
    }];
    let mut rng = Rng::new(seed);
    let mut t = rng.range(30.0, 60.0) as u32;
    while t + 4 < frames {
        out.push(Frame2dIR { frame_offset: t, strokes: eye_strokes(false, expression, s) });
        out.push(Frame2dIR { frame_offset: t + 3, strokes: eye_strokes(true, expression, s) });
        t += rng.range(60.0, 110.0) as u32;
    }
    out
}

/// Rhubarb shape -> drawn mouth.
fn rhubarb_mouth(shape: &str, base: &'static str) -> &'static str {
    match shape {
        "A" | "G" | "X" => if shape == "X" { base } else { "flat" },
        "B" | "H" => "flat",
        "C" | "D" => "open",
        "E" | "F" => "o",
        _ => base,
    }
}

fn mouth_frames(frames: u32, action: &str, expression: &str, s: f32, cues: &[(u32, String)]) -> Vec<Frame2dIR> {
    let base = expression_mouth(expression);
    if !cues.is_empty() {
        let mut out = vec![Frame2dIR { frame_offset: 0, strokes: mouth_strokes(base, s) }];
        for (f, shape) in cues {
            if *f < frames {
                let m = rhubarb_mouth(shape, base);
                out.retain(|fr| fr.frame_offset != *f);
                out.push(Frame2dIR { frame_offset: *f, strokes: mouth_strokes(m, s) });
            }
        }
        out.sort_by_key(|f| f.frame_offset);
        return out;
    }
    let a = action.to_lowercase();
    if a.contains("talk") || a.contains("speak") || a.contains("sing") || a.contains("speech") {
        // Simple deterministic lip-flap cycle (real lip-sync timing can be
        // supplied as explicit frames in SceneIR).
        let shapes = ["open", "flat", "o", base, "open", base];
        (0..frames)
            .step_by(4)
            .enumerate()
            .map(|(i, f)| Frame2dIR {
                frame_offset: f,
                strokes: mouth_strokes(shapes[i % shapes.len()], s),
            })
            .collect()
    } else if a.contains("flute") {
        vec![Frame2dIR { frame_offset: 0, strokes: mouth_strokes("o", s) }]
    } else {
        vec![Frame2dIR { frame_offset: 0, strokes: mouth_strokes(base, s) }]
    }
}

// ---------------------------------------------------------------------------
// Public builders
// ---------------------------------------------------------------------------

/// Parameters for one character's appearance in one 2D shot.
pub struct CutoutPlacement<'a> {
    pub shot_id: &'a str,
    pub action: &'a str,
    pub expression: &'a str,
    pub frames: u32,
    /// Screen x at start and end of the shot (walks interpolate).
    pub x_start: f32,
    pub x_end: f32,
    /// Base depth (characters further back appear behind).
    pub depth: f32,
    /// Timed Rhubarb mouth shapes (frame offset within the shot, A-H/X).
    pub mouth_cues: Vec<(u32, String)>,
}

/// Build a parented cutout puppet for `spec` with motion for `placement`.
pub fn build_cutout_character(spec: &CharacterSpecIR, placement: &CutoutPlacement) -> Vec<Layer2dSpecIR> {
    let app = &spec.appearance;
    // 1.0 == a 1.75 m character (~2.2 screen units tall in the default 2D camera).
    let s = ((spec.proportions.height_meters / 1.75).clamp(0.4, 4.0)
        * spec.proportions.scale.clamp(0.2, 5.0))
    .max(0.3);
    let build = spec.proportions.build_factor.clamp(0.6, 1.6);
    let lw = 0.018 * s;

    let leg_len = 0.95 * s;
    let hip_z = GROUND_Z + leg_len;
    let torso_h = 0.85 * s;
    let shoulder_w = 0.3 * s * build;
    let pfx = format!("{}_{}", placement.shot_id, spec.id);
    let id = |part: &str| format!("{pfx}_{part}");
    let d = placement.depth;

    let motion = puppet_motion(placement.action, placement.frames, (0.0, placement.x_end - placement.x_start), s);

    let mut layers = Vec::new();

    // Torso is the root bone (pivot at the hip).
    let mut torso = layer(id("torso"), "character_part", d, [placement.x_start, hip_z], None);
    torso.strokes = vec![
        poly(
            &[
                (-0.2 * s * build, 0.0),
                (-shoulder_w, torso_h * 0.92),
                (-shoulder_w * 0.7, torso_h),
                (shoulder_w * 0.7, torso_h),
                (shoulder_w, torso_h * 0.92),
                (0.2 * s * build, 0.0),
            ],
            app.primary_outfit_color,
            lw,
        ),
        // belt / accent sash
        poly(
            &[(-0.21 * s * build, 0.0), (-0.22 * s * build, 0.1 * s), (0.22 * s * build, 0.1 * s), (0.21 * s * build, 0.0)],
            app.accent_color,
            lw * 0.7,
        ),
    ];
    torso.keyframes = motion.root;

    // Legs (back leg slightly behind torso, front leg in front).
    for (side, name, depth_off, keys) in [(-1.0f32, "leg_l", 0.02f32, motion.leg_l), (1.0, "leg_r", -0.01, motion.leg_r)] {
        let mut leg = layer(id(name), "character_part", d + depth_off, [side * 0.1 * s * build, 0.0], Some(id("torso")));
        let mut pts = limb(0.15 * s * build, leg_len);
        pts.iter_mut().for_each(|pt| pt.1 = pt.1.max(-leg_len));
        leg.strokes = vec![
            poly(&pts, shade(app.primary_outfit_color, 0.7), lw),
            // foot
            poly(
                &ellipse(side * 0.04 * s, -leg_len + 0.03 * s, 0.11 * s, 0.045 * s, 12),
                shade(app.accent_color, 0.6),
                lw,
            ),
        ];
        leg.keyframes = keys;
        layers.push(leg);
    }
    layers.push(torso);

    // Head (child of torso) with hair, eyes and mouth as children of head.
    let head_r = 0.25 * s;
    let mut head = layer(id("head"), "character_part", d - 0.02, [0.0, torso_h + 0.04 * s], Some(id("torso")));
    head.strokes = vec![
        poly(&[(-0.06 * s, -0.02 * s), (-0.06 * s, 0.1 * s), (0.06 * s, 0.1 * s), (0.06 * s, -0.02 * s)], app.skin_color, lw), // neck
        poly(&ellipse(0.0, 0.32 * s, head_r * 0.92, head_r, 24), app.skin_color, lw),
    ];
    head.keyframes = motion.head;

    let mut hair = layer(id("hair"), "character_part", d - 0.03, [0.0, 0.32 * s], Some(id("head")));
    let mut hair_pts = arc(0.0, 0.0, head_r * 1.02, -0.1 * PI, 1.1 * PI, 16);
    hair_pts.push((-head_r * 0.7, 0.05 * s));
    hair_pts.push((head_r * 0.7, 0.05 * s));
    hair_pts.rotate_right(1);
    hair.strokes = vec![poly(&hair_pts, app.hair_color, lw)];
    if spec.appearance.accessories.iter().any(|a| a.contains("crown") || a.contains("peacock") || a.contains("feather")) {
        hair.strokes.push(poly(
            &[(0.05 * s, head_r * 0.9), (0.16 * s, head_r * 1.8), (0.1 * s, head_r * 0.95)],
            app.accent_color,
            lw * 0.7,
        ));
    }

    let mut eyes = layer(id("eyes"), "character_part", d - 0.04, [0.0, 0.32 * s], Some(id("head")));
    eyes.frames = blink_frames(placement.frames, placement.expression, s, spec.id.len() as u64 * 7919 + placement.frames as u64);
    let mut mouth = layer(id("mouth"), "character_part", d - 0.04, [0.0, 0.32 * s], Some(id("head")));
    mouth.frames = mouth_frames(placement.frames, placement.action, placement.expression, s, &placement.mouth_cues);

    // Arms (child of torso, pivot at shoulders). Back arm behind torso.
    for (side, name, depth_off, keys) in [(-1.0f32, "arm_l", 0.03f32, motion.arm_l), (1.0, "arm_r", -0.03, motion.arm_r)] {
        let mut arm = layer(id(name), "character_part", d + depth_off, [side * (shoulder_w - 0.05 * s), torso_h * 0.9], Some(id("torso")));
        arm.strokes = vec![
            poly(&limb(0.12 * s, 0.72 * s), shade(app.primary_outfit_color, 0.85), lw),
            poly(&ellipse(0.0, -0.74 * s, 0.065 * s, 0.065 * s, 12), app.skin_color, lw),
        ];
        arm.keyframes = keys;
        layers.push(arm);
    }

    layers.push(head);
    layers.push(hair);
    layers.push(eyes);
    layers.push(mouth);

    // Ground shadow (static, not parented so it stays on the floor).
    let mut shadow = layer(id("shadow"), "effect", d + 0.05, [placement.x_start, GROUND_Z], None);
    shadow.strokes = vec![Stroke2dIR {
        points: ellipse(0.0, 0.0, 0.38 * s, 0.06 * s, 16).into_iter().map(|(x, z)| p(x, z)).collect(),
        color: [0.0, 0.0, 0.0, 0.0],
        line_width: 0.001,
        fill: Some([0.0, 0.0, 0.0, 0.25]),
        cyclic: true,
    }];
    if (placement.x_end - placement.x_start).abs() > f32::EPSILON {
        shadow.keyframes = vec![
            key(0.0, [0.0, 0.0], 0.0),
            key(placement.frames.saturating_sub(1) as f32, [placement.x_end - placement.x_start, 0.0], 0.0),
        ];
    }
    layers.push(shadow);

    layers
}

/// Paint a layered, deterministic background for `env`.
pub fn build_background_2d(env: &EnvironmentSpecIR, shot_id: &str) -> Vec<Layer2dSpecIR> {
    let preset = format!("{} {} {}", env.category, env.preset, env.name).to_lowercase();
    let mut rng = Rng::new(env.seed);
    let sky = env.atmosphere.sky_color;
    let ground = env.ground_color.unwrap_or(if preset.contains("snow") {
        [0.92, 0.94, 0.98, 1.0]
    } else if preset.contains("desert") {
        [0.86, 0.7, 0.45, 1.0]
    } else {
        [0.26, 0.48, 0.24, 1.0]
    });
    let foliage = env.foliage_color.unwrap_or([0.16, 0.42, 0.2, 1.0]);
    let id = |part: &str| format!("{shot_id}_{}_{part}", env.id);
    let mut layers = Vec::new();

    // Sky: vertical bands from horizon to zenith.
    let mut sky_l = layer(id("sky"), "background", 40.0, [0.0, 0.0], None);
    let bands = 6;
    for b in 0..bands {
        // Sky reaches 9.0 so vertical (9:16) frames are covered too.
        let z0 = GROUND_Z + b as f32 * (9.0 - GROUND_Z) / bands as f32;
        let z1 = GROUND_Z + (b + 1) as f32 * (9.0 - GROUND_Z) / bands as f32 + 0.02;
        let k = 1.25 - b as f32 * 0.08;
        sky_l.strokes.push(Stroke2dIR {
            points: [(-8.0, z0), (-8.0, z1), (8.0, z1), (8.0, z0)].iter().map(|&(x, z)| p(x, z)).collect(),
            color: [0.0; 4],
            line_width: 0.001,
            fill: Some(shade(sky, k)),
            cyclic: true,
        });
    }
    layers.push(sky_l);

    // Sun or moon.
    let night = preset.contains("night") || preset.contains("moon");
    let elev = env.atmosphere.sun_elevation_deg.clamp(2.0, 80.0) / 80.0;
    let mut sun = layer(id("sun"), "background", 38.0, [1.4, GROUND_Z + 0.6 + elev * 3.6], None);
    let sun_col = if night { [0.92, 0.94, 1.0, 1.0] } else { [1.0, 0.86, 0.5, 1.0] };
    sun.strokes.push(Stroke2dIR {
        points: ellipse(0.0, 0.0, 0.45, 0.45, 28).into_iter().map(|(x, z)| p(x, z)).collect(),
        color: [0.0; 4],
        line_width: 0.001,
        fill: Some(sun_col),
        cyclic: true,
    });
    layers.push(sun);

    // Far hills / mountains / dunes / skyline.
    let mut far = layer(id("far"), "background", 30.0, [0.0, 0.0], None);
    if preset.contains("city") || preset.contains("village") || preset.contains("street") || preset.contains("palace") || preset.contains("temple") {
        let mut x = -7.5;
        while x < 7.5 {
            let w = rng.range(0.6, 1.4);
            let h = if preset.contains("city") { rng.range(1.2, 3.6) } else { rng.range(0.6, 1.4) };
            far.strokes.push(poly(
                &[(x, GROUND_Z), (x, GROUND_Z + h), (x + w, GROUND_Z + h), (x + w, GROUND_Z)],
                shade(sky, 0.55),
                0.008,
            ));
            if preset.contains("temple") || preset.contains("palace") {
                far.strokes.push(poly(
                    &[(x, GROUND_Z + h), (x + w / 2.0, GROUND_Z + h + w * 0.8), (x + w, GROUND_Z + h)],
                    shade([0.85, 0.55, 0.3, 1.0], 0.8),
                    0.008,
                ));
            }
            x += w + rng.range(0.05, 0.4);
        }
    } else {
        let peaky = preset.contains("mountain") || preset.contains("snow");
        let mut pts = vec![(-8.0, GROUND_Z)];
        let mut x = -8.0;
        while x <= 8.0 {
            let h = if peaky { rng.range(1.2, 3.0) } else { rng.range(0.4, 1.2) };
            pts.push((x, GROUND_Z + h));
            x += if peaky { rng.range(1.0, 2.0) } else { rng.range(0.8, 1.6) };
        }
        pts.push((8.0, GROUND_Z));
        far.strokes.push(poly(&pts, shade(foliage, 0.55).map_alpha(1.0), 0.008));
        if peaky {
            // snow caps
            for w in pts.windows(3) {
                let (_, top, _) = (w[0], w[1], w[2]);
                if top.1 > GROUND_Z + 2.0 {
                    far.strokes.push(poly(
                        &[(top.0 - 0.3, top.1 - 0.4), (top.0, top.1), (top.0 + 0.3, top.1 - 0.4)],
                        [0.96, 0.97, 1.0, 1.0],
                        0.006,
                    ));
                }
            }
        }
    }
    layers.push(far);

    // Ground plane.
    let mut ground_l = layer(id("ground"), "background", 20.0, [0.0, 0.0], None);
    ground_l.strokes.push(poly(&[(-8.0, -1.0), (-8.0, GROUND_Z), (8.0, GROUND_Z), (8.0, -1.0)], ground, 0.006));
    // Path / river
    if preset.contains("river") || preset.contains("lake") {
        ground_l.strokes.push(poly(
            &[(-8.0, 0.2), (-3.0, 0.45), (2.0, 0.3), (8.0, 0.55), (8.0, 0.35), (2.0, 0.12), (-3.0, 0.25), (-8.0, 0.0)],
            [0.35, 0.6, 0.85, 1.0],
            0.006,
        ));
    }
    layers.push(ground_l);

    // Vegetation (mid and foreground), density-driven.
    let vegetated = !(preset.contains("desert") || preset.contains("city") || preset.contains("interior"));
    if vegetated {
        let count = (6.0 + 14.0 * env.vegetation_density.clamp(0.0, 1.0)) as usize;
        let mut mid = layer(id("trees"), "background", 10.0, [0.0, 0.0], None);
        for _ in 0..count {
            let x = rng.range(-7.0, 7.0);
            // keep a clearing for the characters
            if x.abs() < 1.3 {
                continue;
            }
            let h = rng.range(1.2, 2.6);
            let base = GROUND_Z + rng.range(-0.05, 0.08);
            mid.strokes.push(poly(
                &[(x - 0.08, base), (x - 0.06, base + h * 0.55), (x + 0.06, base + h * 0.55), (x + 0.08, base)],
                [0.36, 0.24, 0.15, 1.0],
                0.008,
            ));
            let pine = preset.contains("snow") || preset.contains("mountain");
            if pine {
                mid.strokes.push(poly(
                    &[(x - 0.5, base + h * 0.35), (x, base + h * 1.15), (x + 0.5, base + h * 0.35)],
                    shade(foliage, rng.range(0.8, 1.1)),
                    0.008,
                ));
            } else {
                let r = rng.range(0.4, 0.7);
                mid.strokes.push(poly(
                    &ellipse(x, base + h * 0.75, r, r * 0.85, 18),
                    shade(foliage, rng.range(0.85, 1.15)),
                    0.008,
                ));
            }
        }
        layers.push(mid);

        // Flowers / grass tufts in the foreground.
        let mut fg = layer(id("flowers"), "background", 1.0, [0.0, 0.0], None);
        let flowers = (8.0 + 20.0 * env.vegetation_density.clamp(0.0, 1.0)) as usize;
        for i in 0..flowers {
            let x = rng.range(-5.2, 5.2);
            let z = rng.range(0.15, GROUND_Z - 0.1);
            let petal = match i % 4 {
                0 => [0.95, 0.45, 0.6, 1.0],
                1 => [1.0, 0.85, 0.3, 1.0],
                2 => [0.75, 0.55, 0.95, 1.0],
                _ => [1.0, 1.0, 1.0, 1.0],
            };
            fg.strokes.push(line(&[(x, z - 0.12), (x, z)], shade(foliage, 0.8), 0.012));
            fg.strokes.push(poly(&ellipse(x, z, 0.05, 0.05, 8), petal, 0.004));
        }
        layers.push(fg);
    }

    layers
}

trait MapAlpha {
    fn map_alpha(self, a: f32) -> Self;
}
impl MapAlpha for [f32; 4] {
    fn map_alpha(mut self, a: f32) -> Self {
        self[3] = a;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{builtin_character_presets, builtin_environment_presets};

    #[test]
    fn cutout_is_deterministic_and_parented() {
        let ch = builtin_character_presets().remove(0);
        let pl = CutoutPlacement {
            shot_id: "shot_001",
            action: "walk",
            expression: "happy",
            frames: 48,
            x_start: -2.0,
            x_end: 2.0,
            depth: 0.0,
            mouth_cues: vec![],
        };
        let a = build_cutout_character(&ch, &pl);
        let b = build_cutout_character(&ch, &pl);
        assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap());
        let ids: Vec<_> = a.iter().map(|l| l.id.clone()).collect();
        for l in &a {
            if let Some(parent) = &l.parent {
                assert!(ids.contains(parent), "missing parent {parent}");
            }
        }
        let env = builtin_environment_presets().remove(0);
        assert!(!build_background_2d(&env, "shot_001").is_empty());
    }
}
