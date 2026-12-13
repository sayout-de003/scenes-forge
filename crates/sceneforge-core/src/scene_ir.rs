use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Render quality profile (PRD Section 14 & 16.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RenderProfile {
    Draft,
    #[default]
    Preview,
    Standard,
    Cinematic,
    /// CPU-only speed profile: <=480p, every 2nd frame rendered (shown twice),
    /// 8 samples + denoise, no fluid/volume simulation, light scatter.
    /// Target: ~2 s per rendered frame on a 4-8 core CPU (1 min video ~ 20-25 min).
    FastCpu,
}

impl RenderProfile {
    /// Render every Nth frame of the 24 fps timeline; assembly holds each frame N times.
    pub fn frame_step(&self) -> u32 {
        match self {
            Self::FastCpu => 2,
            _ => 1,
        }
    }

    pub fn frame_step_for(profile: &str) -> u32 {
        if profile.eq_ignore_ascii_case("fast_cpu") { 2 } else { 1 }
    }

    /// Maximum length of the frame's short side (480p for landscape and portrait).
    pub fn max_height(&self) -> Option<u32> {
        match self {
            Self::FastCpu => Some(480),
            _ => None,
        }
    }

    pub fn samples(&self) -> u32 {
        match self {
            Self::FastCpu => 8,
            Self::Draft => 16,
            Self::Preview => 64,
            Self::Standard => 256,
            Self::Cinematic => 1024,
        }
    }

    pub fn resolution_scale(&self) -> f32 {
        match self {
            Self::FastCpu => 1.0,
            Self::Draft => 0.5,
            Self::Preview => 0.75,
            Self::Standard => 1.0,
            Self::Cinematic => 1.0,
        }
    }
}

/// Delivery frame format, chosen by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VideoFormat {
    /// 16:9 landscape, 1920x1080: standard YouTube video.
    #[default]
    #[serde(alias = "youtube", alias = "16:9", alias = "horizontal")]
    Landscape,
    /// 9:16 vertical, 1080x1920: YouTube Shorts / Reels / TikTok.
    #[serde(alias = "shorts", alias = "9:16", alias = "vertical")]
    Portrait,
}

impl VideoFormat {
    pub fn resolution(&self) -> [u32; 2] {
        match self {
            Self::Landscape => [1920, 1080],
            Self::Portrait => [1080, 1920],
        }
    }

    pub fn of_resolution(res: [u32; 2]) -> Self {
        if res[1] > res[0] { Self::Portrait } else { Self::Landscape }
    }

    pub fn is_portrait(&self) -> bool {
        matches!(self, Self::Portrait)
    }
}

/// 2D, 3D, or 2D/3D hybrid production mode (PRD Section 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductionDimension {
    #[default]
    Mode3d,
    Mode2d,
    Hybrid,
}

/// Top-level SceneIR v1.0 document — the deterministic, renderer-independent production representation.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SceneIR {
    pub schema_version: String,
    pub project_id: String,
    pub project: ProjectMetaIR,
    #[serde(default)]
    pub assets: AssetReferencesIR,
    #[serde(default)]
    pub characters: Vec<CharacterSpecIR>,
    #[serde(default)]
    pub environments: Vec<EnvironmentSpecIR>,
    #[serde(default)]
    pub props: Vec<PropSpecIR>,
    #[serde(default)]
    pub scenes: Vec<SceneDefinitionIR>,
    #[serde(default)]
    pub shots: Vec<ShotSpecIR>,
    #[serde(default)]
    pub audio: Vec<AudioTrackIR>,
    #[serde(default)]
    pub subtitles: Vec<SubtitleCueIR>,
    #[serde(default)]
    pub render_settings: RenderSettingsIR,
    #[serde(default)]
    pub dependencies: Vec<DependencyRefIR>,
    #[serde(default)]
    pub provenance: ProvenanceIR,
}

impl SceneIR {
    /// Compute deterministic SHA-256 hash of the canonical JSON representation.
    pub fn canonical_hash(&self) -> Result<String, serde_json::Error> {
        use sha2::{Digest, Sha256};
        let json = serde_json::to_vec(self)?;
        let mut hasher = Sha256::new();
        hasher.update(json);
        Ok(hex::encode(hasher.finalize()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectMetaIR {
    pub title: String,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_resolution")]
    pub resolution: [u32; 2],
    pub duration_frames: u32,
    #[serde(default)]
    pub render_profile: RenderProfile,
    #[serde(default = "default_style")]
    pub style: String,
    #[serde(default)]
    pub dimension: ProductionDimension,
    #[serde(default)]
    pub art_direction: ArtDirectionIR,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

fn default_fps() -> u32 {
    24
}

fn default_resolution() -> [u32; 2] {
    [1280, 720]
}

fn default_style() -> String {
    "stylized_cinematic_3d".to_string()
}

fn default_seed() -> u64 {
    42
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ArtDirectionIR {
    #[serde(default)]
    pub palette: Vec<String>,
    #[serde(default)]
    pub lighting_language: String,
    #[serde(default)]
    pub mood: String,
    #[serde(default)]
    pub reference_notes: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AssetReferencesIR {
    #[serde(default)]
    pub characters: Vec<String>,
    #[serde(default)]
    pub environments: Vec<String>,
    #[serde(default)]
    pub props: Vec<String>,
    #[serde(default)]
    pub materials: Vec<String>,
    #[serde(default)]
    pub animations: Vec<String>,
    #[serde(default)]
    pub vfx: Vec<String>,
}

/// Persistent character specification (PRD Section 9).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CharacterSpecIR {
    pub id: String,
    pub name: String,
    #[serde(default = "default_character_archetype")]
    pub archetype: String,
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub proportions: CharacterProportionsIR,
    #[serde(default)]
    pub appearance: CharacterAppearanceIR,
    #[serde(default = "default_rig_type")]
    pub rig_type: String,
    #[serde(default)]
    pub default_expression: String,
    #[serde(default)]
    pub initial_position: [f32; 3],
    #[serde(default)]
    pub initial_rotation: [f32; 3],
    /// Professional rigged model (GLB/glTF/FBX/BLEND) from the asset registry.
    /// When absent the procedural stand-in rig is used.
    #[serde(default)]
    pub model: Option<CharacterModelIR>,
}

/// Binding of a character identity to an imported, rigged production model.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct CharacterModelIR {
    pub asset_id: String,
    /// File inside the asset bundle (e.g. `hero.glb`); first model file when omitted.
    #[serde(default)]
    pub entry: Option<String>,
    /// auto | mixamo | rigify | unreal | character_creator | mpfb | custom
    #[serde(default = "default_auto")]
    pub rig_profile: String,
    /// Explicit canonical-role -> bone-name overrides (e.g. {"head": "Head_M"}).
    #[serde(default)]
    pub bone_map: std::collections::BTreeMap<String, String>,
    /// Facial rig convention: auto | arkit | oculus_visemes | custom
    #[serde(default = "default_auto")]
    pub face_profile: String,
    /// Normalise the imported model to the character's `height_meters`.
    #[serde(default = "default_true")]
    pub normalize_height: bool,
}

fn default_auto() -> String {
    "auto".to_string()
}
fn default_true() -> bool {
    true
}

/// Reference to a model file inside an asset bundle.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ModelRefIR {
    pub asset_id: String,
    #[serde(default)]
    pub entry: Option<String>,
}

/// Image-based lighting from an HDRI asset.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct HdriIR {
    pub asset_id: String,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default = "default_one")]
    pub strength: f32,
    #[serde(default)]
    pub rotation_deg: f32,
}

fn default_one() -> f32 {
    1.0
}

/// PBR texture set (diffuse / roughness / normal / displacement / AO) asset.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct TextureSetIR {
    pub asset_id: String,
    /// Texture repeats across the ground plane.
    #[serde(default = "default_texture_scale")]
    pub scale: f32,
}

fn default_texture_scale() -> f32 {
    12.0
}

/// Seeded instanced scattering of a model (trees, rocks, plants, debris).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ScatterIR {
    pub model: ModelRefIR,
    pub count: u32,
    #[serde(default = "default_scatter_min")]
    pub min_scale: f32,
    #[serde(default = "default_scatter_max")]
    pub max_scale: f32,
    /// `[x_min, y_min, x_max, y_max]` scatter region on the ground.
    #[serde(default = "default_scatter_area")]
    pub area: [f32; 4],
    /// Keep this radius around the origin (hero mark) clear.
    #[serde(default = "default_clear_radius")]
    pub clear_radius: f32,
    #[serde(default)]
    pub seed_offset: u64,
}

fn default_scatter_min() -> f32 {
    0.8
}
fn default_scatter_max() -> f32 {
    1.25
}
fn default_scatter_area() -> [f32; 4] {
    [-18.0, -4.0, 18.0, 26.0]
}
fn default_clear_radius() -> f32 {
    2.5
}

/// A single placed hero/set-piece model.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct PlacedModelIR {
    pub id: String,
    pub model: ModelRefIR,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_one")]
    pub scale: f32,
}

fn default_character_archetype() -> String {
    "humanoid".to_string()
}

fn default_rig_type() -> String {
    "biped_hero".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CharacterProportionsIR {
    #[serde(default = "default_height")]
    pub height_meters: f32,
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default = "default_shoulder_width")]
    pub build_factor: f32,
}

impl Default for CharacterProportionsIR {
    fn default() -> Self {
        Self {
            height_meters: 1.75,
            scale: 1.0,
            build_factor: 1.0,
        }
    }
}

fn default_height() -> f32 {
    1.75
}
fn default_scale() -> f32 {
    1.0
}
fn default_shoulder_width() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CharacterAppearanceIR {
    #[serde(default = "default_skin_color")]
    pub skin_color: [f32; 4],
    #[serde(default = "default_outfit_color")]
    pub primary_outfit_color: [f32; 4],
    #[serde(default = "default_accent_color")]
    pub accent_color: [f32; 4],
    #[serde(default = "default_hair_color")]
    pub hair_color: [f32; 4],
    #[serde(default)]
    pub outfit_style: String,
    #[serde(default)]
    pub accessories: Vec<String>,
    #[serde(default)]
    pub material: PbrMaterialIR,
}

impl Default for CharacterAppearanceIR {
    fn default() -> Self {
        Self {
            skin_color: default_skin_color(),
            primary_outfit_color: default_outfit_color(),
            accent_color: default_accent_color(),
            hair_color: default_hair_color(),
            outfit_style: "stylized_tunic".to_string(),
            accessories: Vec::new(),
            material: PbrMaterialIR::default(),
        }
    }
}

fn default_skin_color() -> [f32; 4] {
    [0.78, 0.57, 0.44, 1.0]
}
fn default_outfit_color() -> [f32; 4] {
    [0.16, 0.28, 0.48, 1.0]
}
fn default_accent_color() -> [f32; 4] {
    [0.85, 0.65, 0.22, 1.0]
}
fn default_hair_color() -> [f32; 4] {
    [0.12, 0.09, 0.08, 1.0]
}

/// PBR material configuration (PRD Section 13).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PbrMaterialIR {
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub metallic: f32,
    #[serde(default)]
    pub emission_color: [f32; 4],
    #[serde(default)]
    pub emission_strength: f32,
    #[serde(default)]
    pub subsurface_weight: f32,
}

impl Default for PbrMaterialIR {
    fn default() -> Self {
        Self {
            roughness: 0.55,
            metallic: 0.0,
            emission_color: [0.0, 0.0, 0.0, 1.0],
            emission_strength: 0.0,
            subsurface_weight: 0.0,
        }
    }
}

fn default_roughness() -> f32 {
    0.55
}

/// Environment specification (PRD Section 11).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EnvironmentSpecIR {
    pub id: String,
    pub name: String,
    #[serde(default = "default_env_category")]
    pub category: String,
    #[serde(default = "default_env_preset")]
    pub preset: String,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default)]
    pub terrain_variation: f32,
    #[serde(default = "default_density")]
    pub vegetation_density: f32,
    #[serde(default)]
    pub atmosphere: AtmosphereIR,
    #[serde(default)]
    pub ground_color: Option<[f32; 4]>,
    #[serde(default)]
    pub foliage_color: Option<[f32; 4]>,
    #[serde(default)]
    pub hdri: Option<HdriIR>,
    #[serde(default)]
    pub ground_material: Option<TextureSetIR>,
    #[serde(default)]
    pub scatter: Vec<ScatterIR>,
    #[serde(default)]
    pub set_pieces: Vec<PlacedModelIR>,
    /// Full external scene/environment model (GLB/glTF/FBX/BLEND/USD).
    /// When set, replaces the procedural ground grid and procedural trees.
    #[serde(default)]
    pub scene_model: Option<ModelRefIR>,
}

fn default_env_category() -> String {
    "natural".to_string()
}
fn default_env_preset() -> String {
    "ancient_forest".to_string()
}
fn default_density() -> f32 {
    0.7
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AtmosphereIR {
    #[serde(default = "default_fog_density")]
    pub fog_density: f32,
    #[serde(default = "default_sky_color")]
    pub sky_color: [f32; 4],
    #[serde(default = "default_sun_elevation")]
    pub sun_elevation_deg: f32,
}

impl Default for AtmosphereIR {
    fn default() -> Self {
        Self {
            fog_density: 0.02,
            sky_color: default_sky_color(),
            sun_elevation_deg: 22.0,
        }
    }
}

fn default_fog_density() -> f32 {
    0.02
}
fn default_sky_color() -> [f32; 4] {
    [0.18, 0.30, 0.48, 1.0]
}
fn default_sun_elevation() -> f32 {
    22.0
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PropSpecIR {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub attach_to_character: Option<String>,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub scale: f32,
    #[serde(default)]
    pub color: Option<[f32; 4]>,
    #[serde(default)]
    pub model: Option<ModelRefIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SceneDefinitionIR {
    pub id: String,
    pub name: String,
    pub environment_id: String,
    #[serde(default)]
    pub shot_ids: Vec<String>,
    #[serde(default)]
    pub objects: Vec<String>,
}

/// Shot specification (PRD Section 8.1 & 12.4).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShotSpecIR {
    pub id: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub subject: String,
    pub duration_frames: u32,
    pub environment: String,
    #[serde(default)]
    pub characters: Vec<String>,
    pub camera: CameraSpecIR,
    #[serde(default)]
    pub animation: Vec<ShotAnimationIR>,
    #[serde(default)]
    pub lighting: LightingSpecIR,
    #[serde(default)]
    pub vfx: Vec<VfxSpecIR>,
    #[serde(default)]
    pub layers_2d: Vec<Layer2dSpecIR>,
    #[serde(default)]
    pub transition: Option<TransitionSpecIR>,
    #[serde(default)]
    pub dialogue: Vec<DialogueLineIR>,
}

/// Cinematography contract (PRD Section 12).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CameraSpecIR {
    #[serde(rename = "type", default = "default_camera_type")]
    pub camera_type: String,
    #[serde(default = "default_camera_movement")]
    pub movement: String,
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default)]
    pub target: Option<[f32; 3]>,
    #[serde(default = "default_focal_length")]
    pub focal_length_mm: f32,
    #[serde(default = "default_aperture")]
    pub aperture_fstop: f32,
    #[serde(default)]
    pub focus_target: Option<String>,
    #[serde(default)]
    pub depth_of_field: bool,
    #[serde(default)]
    pub motion_blur: bool,
    #[serde(default)]
    pub camera_shake: f32,
    #[serde(default)]
    pub composition: String,
}

fn default_camera_type() -> String {
    "medium".to_string()
}
fn default_camera_movement() -> String {
    "slow_dolly_in".to_string()
}
fn default_focal_length() -> f32 {
    35.0
}
fn default_aperture() -> f32 {
    2.8
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShotAnimationIR {
    pub character_id: String,
    pub action: String,
    #[serde(default)]
    pub expression: Option<String>,
    #[serde(default)]
    pub start_frame_offset: u32,
    #[serde(default)]
    pub duration_frames: Option<u32>,
    #[serde(default)]
    pub start_position: Option<[f32; 3]>,
    #[serde(default)]
    pub end_position: Option<[f32; 3]>,
    #[serde(default)]
    pub facing_deg: Option<f32>,
    #[serde(default)]
    pub intensity: Option<f32>,
    #[serde(default)]
    pub loop_motion: bool,
    /// Motion-capture / keyframed clip asset (FBX/GLB/BLEND) retargeted onto the character.
    #[serde(default)]
    pub motion: Option<MotionClipIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct MotionClipIR {
    pub asset_id: String,
    #[serde(default)]
    pub entry: Option<String>,
    /// Action inside the file (first action when omitted).
    #[serde(default)]
    pub action_name: Option<String>,
    #[serde(default = "default_one")]
    pub speed: f32,
}

/// One spoken line (PRD 18.1): audio is supplied or synthesised, then analysed
/// into timed mouth shapes for lip-sync.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DialogueLineIR {
    pub id: String,
    pub character_id: String,
    pub text: String,
    #[serde(default)]
    pub start_frame_offset: u32,
    /// Local TTS voice name (Qwen3-TTS speaker or Piper model) when no recorded audio is supplied.
    #[serde(default)]
    pub voice: Option<String>,
    /// Natural-language emotion/style instruction for expressive TTS (e.g. "awe-struck whisper", "angry booming").
    #[serde(default)]
    pub emotion: Option<String>,
    /// Recorded or synthesised WAV in the asset registry.
    #[serde(default)]
    pub audio_asset_id: Option<String>,
    /// Storage-relative path of the line's WAV (filled by `prepare_dialogue`).
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub duration_sec: Option<f32>,
    /// Timed mouth shapes (Rhubarb A-H, X) relative to the line start.
    #[serde(default)]
    pub mouth_cues: Vec<MouthCueIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct MouthCueIR {
    pub start_sec: f32,
    pub end_sec: f32,
    /// Rhubarb shape: A B C D E F G H X
    pub shape: String,
}

/// Supports both shorthand preset string (e.g. "golden_hour_forest") and full structured config.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum LightingSpecIR {
    Preset(String),
    Detailed(DetailedLightingIR),
}

impl Default for LightingSpecIR {
    fn default() -> Self {
        Self::Preset("cinematic_key_fill_rim".to_string())
    }
}

impl LightingSpecIR {
    pub fn preset_name(&self) -> &str {
        match self {
            Self::Preset(p) => p.as_str(),
            Self::Detailed(d) => d.preset.as_str(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DetailedLightingIR {
    pub preset: String,
    #[serde(default = "default_key_energy")]
    pub key_energy: f32,
    #[serde(default)]
    pub key_color: Option<[f32; 3]>,
    #[serde(default)]
    pub volumetric_fog: bool,
    #[serde(default)]
    pub maintain_continuity: bool,
}

fn default_key_energy() -> f32 {
    5.0
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VfxSpecIR {
    pub effect_type: String,
    #[serde(default)]
    pub target_character: Option<String>,
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default = "default_vfx_intensity")]
    pub intensity: f32,
    #[serde(default)]
    pub color: Option<[f32; 4]>,
    #[serde(default)]
    pub start_frame_offset: u32,
    #[serde(default)]
    pub duration_frames: Option<u32>,
}

fn default_vfx_intensity() -> f32 {
    1.0
}

/// 2D animation layer (PRD Section 15).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Layer2dSpecIR {
    pub id: String,
    pub style: String,
    #[serde(default)]
    pub source_path: Option<String>,
    /// Depth into the screen (larger = further back). 2D space is the XZ plane.
    #[serde(default)]
    pub z_depth: f32,
    /// Base drawing (shown from the first frame).
    #[serde(default)]
    pub strokes: Vec<Stroke2dIR>,
    /// background | character_part | effect | drawing
    #[serde(default = "default_layer_kind")]
    pub kind: String,
    /// Parent layer id for bone-like cutout/puppet hierarchies.
    #[serde(default)]
    pub parent: Option<String>,
    /// Joint/pivot position `[x, z]` (relative to the parent's pivot when parented).
    /// Strokes are drawn relative to this pivot.
    #[serde(default)]
    pub pivot: [f32; 2],
    /// Transform keyframes (cutout / puppet animation), relative to the shot start.
    #[serde(default)]
    pub keyframes: Vec<Keyframe2dIR>,
    /// Frame-by-frame replacement drawings (expressions, blinks, lip-sync, traditional animation).
    #[serde(default)]
    pub frames: Vec<Frame2dIR>,
}

fn default_layer_kind() -> String {
    "drawing".to_string()
}

/// One cutout transform key. `rotation_deg` is counter-clockwise on screen.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Keyframe2dIR {
    pub frame_offset: u32,
    #[serde(default)]
    pub offset: [f32; 2],
    #[serde(default)]
    pub rotation_deg: f32,
    #[serde(default = "default_scale_2d")]
    pub scale: f32,
}

fn default_scale_2d() -> f32 {
    1.0
}

/// A replacement drawing held from `frame_offset` until the next frame entry.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Frame2dIR {
    pub frame_offset: u32,
    #[serde(default)]
    pub strokes: Vec<Stroke2dIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Stroke2dIR {
    pub points: Vec<[f32; 3]>,
    pub color: [f32; 4],
    pub line_width: f32,
    /// Fill colour; a filled stroke is automatically closed.
    #[serde(default)]
    pub fill: Option<[f32; 4]>,
    #[serde(default)]
    pub cyclic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TransitionSpecIR {
    pub kind: String,
    pub duration_frames: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AudioTrackIR {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub source_path: Option<String>,
    /// Imported audio asset bundle id (WAV/MP3/OGG/FLAC in asset registry).
    #[serde(default)]
    pub audio_asset_id: Option<String>,
    #[serde(default)]
    pub start_time_sec: f32,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub procedural_mood: Option<String>,
}

fn default_volume() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SubtitleCueIR {
    pub index: u32,
    pub start_sec: f32,
    pub end_sec: f32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderSettingsIR {
    #[serde(default = "default_engine")]
    pub preferred_engine: String,
    #[serde(default = "default_output_format")]
    pub frame_format: String,
    #[serde(default = "default_video_codec")]
    pub video_codec: String,
    #[serde(default = "default_denoising")]
    pub denoising: bool,
}

impl Default for RenderSettingsIR {
    fn default() -> Self {
        Self {
            preferred_engine: default_engine(),
            frame_format: default_output_format(),
            video_codec: default_video_codec(),
            denoising: true,
        }
    }
}

fn default_engine() -> String {
    "BLENDER_EEVEE".to_string()
}
fn default_output_format() -> String {
    "PNG".to_string()
}
fn default_video_codec() -> String {
    "libx264".to_string()
}
fn default_denoising() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DependencyRefIR {
    pub target_id: String,
    pub kind: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ProvenanceIR {
    #[serde(default)]
    pub controller: String,
    #[serde(default)]
    pub creative_prompt: String,
    #[serde(default)]
    pub license_summary: String,
}
