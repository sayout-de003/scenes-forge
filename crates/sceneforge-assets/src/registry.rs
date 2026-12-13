use chrono::Utc;
use sceneforge_core::{
    animation::MotionActionSpec,
    assets::{AssetKind, AssetLicense, AssetManifest, AssetRecord, AssetVersionRecord},
    scene_ir::{CharacterSpecIR, SceneIR},
    SceneForgeError,
};
use sceneforge_storage::{Database, StorageLayout};

use crate::{
    importers::import_asset_file,
    library::{
        builtin_character_presets, builtin_environment_presets, builtin_motion_library,
        builtin_prop_presets,
    },
    licensing::validate_license,
    procedural::{character_identity_hash, generate_procedural_character, GenerateCharacterRequest},
};

#[derive(Debug, Clone)]
pub struct AssetRegistry {
    db: Database,
    storage: StorageLayout,
}

impl AssetRegistry {
    pub fn new(db: Database, storage: StorageLayout) -> Self {
        Self { db, storage }
    }

    /// Seed built-in open-source procedural presets into the registry idempotently.
    pub async fn seed_builtin_library(&self) -> Result<(), SceneForgeError> {
        for ch in builtin_character_presets() {
            let id = ch.asset_id.clone().unwrap_or_else(|| ch.id.clone());
            if self.db.get_asset(&id).await?.is_none() {
                let bytes = serde_json::to_vec_pretty(&ch)
                    .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
                let (sha256, storage_path, size_bytes) = self
                    .storage
                    .store_content_addressed("characters", "json", &bytes)
                    .await?;
                let now = Utc::now();
                let asset = AssetRecord {
                    id: id.clone(),
                    name: ch.name.clone(),
                    kind: AssetKind::Character,
                    format: "sceneir_character".into(),
                    version: 1,
                    sha256,
                    storage_path,
                    size_bytes,
                    tags: vec![ch.archetype.clone(), ch.rig_type.clone(), "builtin".into()],
                    license: AssetLicense::default(),
                    metadata: serde_json::to_value(&ch).unwrap_or_default(),
                    created_at: now,
                    updated_at: now,
                };
                self.db
                    .insert_asset_with_version(&asset, None, "Seeded builtin character preset")
                    .await?;
            }
        }

        for env in builtin_environment_presets() {
            let id = format!("lib_env_{}", env.id);
            if self.db.get_asset(&id).await?.is_none() {
                let bytes = serde_json::to_vec_pretty(&env)
                    .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
                let (sha256, storage_path, size_bytes) = self
                    .storage
                    .store_content_addressed("environments", "json", &bytes)
                    .await?;
                let now = Utc::now();
                let asset = AssetRecord {
                    id,
                    name: env.name.clone(),
                    kind: AssetKind::Environment,
                    format: "sceneir_environment".into(),
                    version: 1,
                    sha256,
                    storage_path,
                    size_bytes,
                    tags: vec![env.category.clone(), env.preset.clone(), "builtin".into()],
                    license: AssetLicense::default(),
                    metadata: serde_json::to_value(&env).unwrap_or_default(),
                    created_at: now,
                    updated_at: now,
                };
                self.db
                    .insert_asset_with_version(&asset, None, "Seeded builtin environment preset")
                    .await?;
            }
        }

        for prop in builtin_prop_presets() {
            let id = prop.asset_id.clone().unwrap_or_else(|| prop.id.clone());
            if self.db.get_asset(&id).await?.is_none() {
                let bytes = serde_json::to_vec_pretty(&prop)
                    .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
                let (sha256, storage_path, size_bytes) = self
                    .storage
                    .store_content_addressed("props", "json", &bytes)
                    .await?;
                let now = Utc::now();
                let asset = AssetRecord {
                    id,
                    name: prop.name.clone(),
                    kind: AssetKind::Prop,
                    format: "sceneir_prop".into(),
                    version: 1,
                    sha256,
                    storage_path,
                    size_bytes,
                    tags: vec![prop.kind.clone(), "builtin".into()],
                    license: AssetLicense::default(),
                    metadata: serde_json::to_value(&prop).unwrap_or_default(),
                    created_at: now,
                    updated_at: now,
                };
                self.db
                    .insert_asset_with_version(&asset, None, "Seeded builtin prop preset")
                    .await?;
            }
        }

        Ok(())
    }

    pub async fn search_assets(
        &self,
        query: Option<&str>,
        kind: Option<AssetKind>,
    ) -> Result<Vec<AssetRecord>, SceneForgeError> {
        self.db.search_assets(query, kind).await
    }

    pub async fn get_asset(&self, id: &str) -> Result<Option<AssetRecord>, SceneForgeError> {
        self.db.get_asset(id).await
    }

    pub async fn list_asset_versions(
        &self,
        asset_id: &str,
    ) -> Result<Vec<AssetVersionRecord>, SceneForgeError> {
        self.db.list_asset_versions(asset_id).await
    }

    pub async fn register_procedural_character(
        &self,
        project_id: Option<&str>,
        req: GenerateCharacterRequest,
    ) -> Result<(CharacterSpecIR, AssetRecord), SceneForgeError> {
        let mut spec = generate_procedural_character(req);
        let bytes = serde_json::to_vec_pretty(&spec)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let (sha256, storage_path, size_bytes) = self
            .storage
            .store_content_addressed("characters", "json", &bytes)
            .await?;

        let asset_id = format!("char_asset_{}", spec.id);
        let existing = self.db.get_asset(&asset_id).await?;
        let (version, parent_ver, summary): (u32, Option<u32>, String) = match existing {
            Some(prev) => (prev.version + 1, Some(prev.version), "Character update".to_string()),
            None => (1, None, "Procedural character creation".to_string()),
        };
        spec.version = version;
        spec.asset_id = Some(asset_id.clone());

        let now = Utc::now();
        let license = AssetLicense::default();
        validate_license(&license, true)?;

        let asset = AssetRecord {
            id: asset_id.clone(),
            name: spec.name.clone(),
            kind: AssetKind::Character,
            format: "sceneir_character".into(),
            version,
            sha256,
            storage_path,
            size_bytes,
            tags: vec![spec.archetype.clone(), spec.rig_type.clone(), "procedural".into()],
            license,
            metadata: serde_json::to_value(&spec).unwrap_or_default(),
            created_at: now,
            updated_at: now,
        };
        self.db
            .insert_asset_with_version(&asset, parent_ver, &summary)
            .await?;

        let id_hash = character_identity_hash(&spec);
        self.db
            .upsert_character(project_id, &spec, &id_hash, Some(&asset_id))
            .await?;

        Ok((spec, asset))
    }

    pub async fn save_character_spec(
        &self,
        project_id: Option<&str>,
        mut spec: CharacterSpecIR,
        change_summary: &str,
    ) -> Result<CharacterSpecIR, SceneForgeError> {
        let asset_id = spec
            .asset_id
            .clone()
            .unwrap_or_else(|| format!("char_asset_{}", spec.id));
        let existing = self.db.get_asset(&asset_id).await?;
        let (version, parent_ver) = match existing {
            Some(prev) => (prev.version + 1, Some(prev.version)),
            None => (1, None),
        };
        spec.version = version;
        spec.asset_id = Some(asset_id.clone());

        let bytes = serde_json::to_vec_pretty(&spec)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let (sha256, storage_path, size_bytes) = self
            .storage
            .store_content_addressed("characters", "json", &bytes)
            .await?;

        let now = Utc::now();
        let asset = AssetRecord {
            id: asset_id.clone(),
            name: spec.name.clone(),
            kind: AssetKind::Character,
            format: "sceneir_character".into(),
            version,
            sha256,
            storage_path,
            size_bytes,
            tags: vec![spec.archetype.clone(), spec.rig_type.clone()],
            license: AssetLicense::default(),
            metadata: serde_json::to_value(&spec).unwrap_or_default(),
            created_at: now,
            updated_at: now,
        };
        self.db
            .insert_asset_with_version(&asset, parent_ver, change_summary)
            .await?;
        let id_hash = character_identity_hash(&spec);
        self.db
            .upsert_character(project_id, &spec, &id_hash, Some(&asset_id))
            .await?;
        Ok(spec)
    }

    pub async fn import_file(
        &self,
        asset_id: &str,
        name: &str,
        kind: AssetKind,
        source_path: &std::path::Path,
        tags: Vec<String>,
        license: AssetLicense,
    ) -> Result<AssetRecord, SceneForgeError> {
        import_asset_file(&self.db, &self.storage, asset_id, name, kind, source_path, tags, license)
            .await
    }

    pub fn motion_library(&self) -> Vec<MotionActionSpec> {
        builtin_motion_library()
    }

    pub async fn project_manifest(&self, scene: &SceneIR) -> Result<AssetManifest, SceneForgeError> {
        let mut assets = Vec::new();
        for ch in &scene.characters {
            if let Some(aid) = &ch.asset_id {
                if let Some(a) = self.db.get_asset(aid).await? {
                    assets.push(a);
                }
            }
        }
        for aid in scene
            .assets
            .characters
            .iter()
            .chain(scene.assets.environments.iter())
            .chain(scene.assets.props.iter())
        {
            if let Some(a) = self.db.get_asset(aid).await? {
                if !assets.iter().any(|x| x.id == a.id) {
                    assets.push(a);
                }
            }
        }
        Ok(AssetManifest {
            project_id: scene.project_id.clone(),
            generated_at: Utc::now(),
            assets,
        })
    }
}
