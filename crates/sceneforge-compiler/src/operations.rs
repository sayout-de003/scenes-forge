use sceneforge_core::{
    renderer::RendererOperation,
    scene_ir::{
        CharacterAppearanceIR, CharacterProportionsIR, CharacterSpecIR, EnvironmentSpecIR,
        LightingSpecIR, ShotSpecIR,
    },
    timeline::ShotTimelineSpan,
    SceneIR,
};

/// Compile a single shot into typed, validated `RendererOperation` instructions.
pub fn compile_shot_operations(
    scene: &SceneIR,
    shot: &ShotSpecIR,
    span: &ShotTimelineSpan,
) -> Vec<RendererOperation> {
    let mut ops = Vec::new();
    let samples = scene.project.render_profile.samples();
    let mut scale = scene.project.render_profile.resolution_scale();
    if let Some(max_h) = scene.project.render_profile.max_height() {
        let short = scene.project.resolution[0].min(scene.project.resolution[1]).max(1);
        scale = scale.min(max_h as f32 / short as f32);
    }
    // Even dimensions keep yuv420p encoders happy.
    let even = |v: f32| ((v.round() as u32).max(128) + 1) & !1;
    let scaled_res = [
        even(scene.project.resolution[0] as f32 * scale),
        even(scene.project.resolution[1] as f32 * scale),
    ];

    ops.push(RendererOperation::InitScene {
        project_id: scene.project_id.clone(),
        title: format!("{} - {}", scene.project.title, shot.id),
        fps: scene.project.fps,
        resolution: scaled_res,
        frame_start: 1,
        frame_end: shot.duration_frames.max(1),
        render_profile: scene.project.render_profile,
        preferred_engine: scene.render_settings.preferred_engine.clone(),
        samples,
        seed: scene.project.seed.wrapping_add(span.order_index as u64),
        dimension: serde_json::to_string(&scene.project.dimension)
            .unwrap_or_else(|_| "\"mode3d\"".into())
            .trim_matches('"')
            .to_string(),
    });

    // Environment
    let env = scene
        .environments
        .iter()
        .find(|e| e.id == shot.environment)
        .cloned()
        .unwrap_or_else(|| EnvironmentSpecIR { scene_model: Default::default(), set_pieces: Default::default(), ground_material: Default::default(), hdri: Default::default(), scatter: Default::default(),
            id: shot.environment.clone(),
            name: shot.environment.clone(),
            category: "natural".into(),
            preset: shot.environment.clone(),
            seed: scene.project.seed,
            terrain_variation: 0.4,
            vegetation_density: 0.75,
            atmosphere: Default::default(),
            ground_color: None,
            foliage_color: None,
        });

    ops.push(RendererOperation::CreateEnvironment {
        shot_id: shot.id.clone(),
        environment_id: env.id,
        category: env.category,
        preset: env.preset,
        seed: env.seed,
        terrain_variation: env.terrain_variation,
        vegetation_density: env.vegetation_density,
        fog_density: env.atmosphere.fog_density,
        sky_color: env.atmosphere.sky_color,
        sun_elevation_deg: env.atmosphere.sun_elevation_deg,
        ground_color: env.ground_color,
        foliage_color: env.foliage_color,
        hdri: env.hdri,
        ground_material: env.ground_material,
        scatter: env.scatter,
        set_pieces: env.set_pieces,
        scene_model: env.scene_model,
    });

    // Characters & attached props
    for (c_idx, cid) in shot.characters.iter().enumerate() {
        let ch = scene
            .characters
            .iter()
            .find(|c| c.id == *cid)
            .cloned()
            .unwrap_or_else(|| CharacterSpecIR { model: Default::default(),
                id: cid.clone(),
                name: cid.clone(),
                archetype: "humanoid".into(),
                version: 1,
                asset_id: None,
                proportions: CharacterProportionsIR::default(),
                appearance: CharacterAppearanceIR::default(),
                rig_type: "biped_hero".into(),
                default_expression: "neutral".into(),
                initial_position: [(c_idx as f32) * 1.6, 0.0, 0.0],
                initial_rotation: [0.0, 0.0, 0.0],
            });

        ops.push(RendererOperation::CreateCharacter {
            character_id: ch.id.clone(),
            name: ch.name,
            archetype: ch.archetype,
            rig_type: ch.rig_type,
            height_meters: ch.proportions.height_meters,
            scale: ch.proportions.scale,
            build_factor: ch.proportions.build_factor,
            skin_color: ch.appearance.skin_color,
            primary_outfit_color: ch.appearance.primary_outfit_color,
            accent_color: ch.appearance.accent_color,
            hair_color: ch.appearance.hair_color,
            outfit_style: ch.appearance.outfit_style,
            accessories: ch.appearance.accessories,
            initial_position: ch.initial_position,
            initial_rotation: ch.initial_rotation,
            default_expression: ch.default_expression.clone(),
            model: ch.model.clone(),
        });

        for prop in scene
            .props
            .iter()
            .filter(|p| p.attach_to_character.as_deref() == Some(cid.as_str()))
        {
            ops.push(RendererOperation::AttachProp {
                prop_id: prop.id.clone(),
                name: prop.name.clone(),
                kind: prop.kind.clone(),
                attach_to_character: prop.attach_to_character.clone(),
                position: prop.position,
                scale: if prop.scale <= 0.0 { 1.0 } else { prop.scale },
                color: prop.color,
                model: prop.model.clone(),
            });
        }
    }

    // Standalone props
    for prop in scene
        .props
        .iter()
        .filter(|p| p.attach_to_character.is_none())
    {
        ops.push(RendererOperation::AttachProp {
            prop_id: prop.id.clone(),
            name: prop.name.clone(),
            kind: prop.kind.clone(),
            attach_to_character: None,
            position: prop.position,
            scale: if prop.scale <= 0.0 { 1.0 } else { prop.scale },
            color: prop.color,
            model: prop.model.clone(),
        });
    }

    // Animations (local shot frames 1..=duration_frames)
    for anim in &shot.animation {
        let local_start = 1 + anim.start_frame_offset;
        let local_end = anim
            .duration_frames
            .map(|d| (local_start + d.saturating_sub(1)).min(shot.duration_frames))
            .unwrap_or(shot.duration_frames)
            .max(local_start);

        ops.push(RendererOperation::ApplyAnimation {
            shot_id: shot.id.clone(),
            character_id: anim.character_id.clone(),
            action: anim.action.clone(),
            expression: anim.expression.clone(),
            frame_start: local_start,
            frame_end: local_end,
            start_position: anim.start_position,
            end_position: anim.end_position,
            facing_deg: anim.facing_deg,
            intensity: anim.intensity.unwrap_or(1.0),
            loop_motion: anim.loop_motion,
            motion: anim.motion.clone(),
        });
    }

    // Facial performance per character: expressions from animation clips,
    // lip-sync visemes from dialogue mouth cues, seeded blinks.
    let fps = scene.project.fps.max(1) as f32;
    for cid in &shot.characters {
        let mut expressions: Vec<(u32, String)> = shot
            .animation
            .iter()
            .filter(|a| &a.character_id == cid)
            .filter_map(|a| a.expression.clone().map(|e| (1 + a.start_frame_offset, e)))
            .collect();
        expressions.sort();
        let mut mouth_cues = Vec::new();
        for line in shot.dialogue.iter().filter(|d| &d.character_id == cid) {
            let base = 1 + line.start_frame_offset;
            for cue in &line.mouth_cues {
                let fs = base + (cue.start_sec * fps).round().max(0.0) as u32;
                let fe = base + (cue.end_sec * fps).round().max(0.0) as u32;
                if fs > shot.duration_frames {
                    continue;
                }
                mouth_cues.push(sceneforge_core::renderer::FrameMouthCue {
                    frame_start: fs,
                    frame_end: fe.max(fs + 1).min(shot.duration_frames + 1),
                    shape: cue.shape.clone(),
                });
            }
        }
        let default_expr = scene
            .characters
            .iter()
            .find(|c| &c.id == cid)
            .map(|c| c.default_expression.clone())
            .unwrap_or_default();
        if expressions.is_empty() && !default_expr.is_empty() {
            expressions.push((1, default_expr));
        }
        let blink_seed = scene
            .project
            .seed
            .wrapping_add(span.order_index as u64 * 7919)
            .wrapping_add(cid.bytes().map(u64::from).sum::<u64>());
        ops.push(RendererOperation::ApplyFacial {
            shot_id: shot.id.clone(),
            character_id: cid.clone(),
            expressions,
            mouth_cues,
            blink_seed,
            frame_start: 1,
            frame_end: shot.duration_frames.max(1),
        });
    }

    // Lighting
    let (preset, key_energy, key_color, volumetric) = match &shot.lighting {
        LightingSpecIR::Preset(p) => (p.clone(), 5.0, None, p.contains("forest") || p.contains("volumetric")),
        LightingSpecIR::Detailed(d) => (d.preset.clone(), d.key_energy, d.key_color, d.volumetric_fog),
    };
    ops.push(RendererOperation::SetupLighting {
        shot_id: shot.id.clone(),
        preset,
        key_energy,
        key_color,
        volumetric_fog: volumetric,
        frame_start: 1,
        frame_end: shot.duration_frames.max(1),
    });

    // Camera
    ops.push(RendererOperation::SetupCamera {
        shot_id: shot.id.clone(),
        camera_type: shot.camera.camera_type.clone(),
        movement: shot.camera.movement.clone(),
        position: shot.camera.position,
        target: shot.camera.target,
        focal_length_mm: shot.camera.focal_length_mm,
        aperture_fstop: shot.camera.aperture_fstop,
        focus_target: shot.camera.focus_target.clone(),
        depth_of_field: shot.camera.depth_of_field,
        camera_shake: shot.camera.camera_shake,
        frame_start: 1,
        frame_end: shot.duration_frames.max(1),
    });

    // VFX
    for vfx in &shot.vfx {
        let local_start = 1 + vfx.start_frame_offset;
        let local_end = vfx
            .duration_frames
            .map(|d| (local_start + d.saturating_sub(1)).min(shot.duration_frames))
            .unwrap_or(shot.duration_frames)
            .max(local_start);
        ops.push(RendererOperation::CreateVfx {
            shot_id: shot.id.clone(),
            effect_type: vfx.effect_type.clone(),
            target_character: vfx.target_character.clone(),
            position: vfx.position,
            intensity: vfx.intensity,
            color: vfx.color,
            frame_start: local_start,
            frame_end: local_end,
        });
    }

    // 2D Grease Pencil layers if any
    for layer in &shot.layers_2d {
        ops.push(RendererOperation::Create2dLayer {
            shot_id: shot.id.clone(),
            layer_id: layer.id.clone(),
            style: layer.style.clone(),
            z_depth: layer.z_depth,
            strokes: layer.strokes.clone(),
            kind: layer.kind.clone(),
            parent: layer.parent.clone(),
            pivot: layer.pivot,
            keyframes: layer.keyframes.clone(),
            frames: layer.frames.clone(),
            frame_start: 1,
            frame_end: shot.duration_frames.max(1),
        });
    }

    // Pure 2D productions are drawn entirely with 2D layers (characters are
    // cutout puppets, environments are painted backgrounds); 3D geometry ops
    // are dropped. Hybrid keeps both.
    if scene.project.dimension == sceneforge_core::scene_ir::ProductionDimension::Mode2d {
        ops.retain(|op| {
            !matches!(
                op,
                RendererOperation::CreateEnvironment { .. }
                    | RendererOperation::CreateCharacter { .. }
                    | RendererOperation::AttachProp { .. }
                    | RendererOperation::ApplyAnimation { .. }
                    | RendererOperation::ApplyFacial { .. }
            )
        });
    }

    ops
}
