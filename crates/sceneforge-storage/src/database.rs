use std::str::FromStr;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    Row, SqlitePool,
};

use sceneforge_core::{
    assets::{AssetKind, AssetLicense, AssetRecord, AssetVersionRecord},
    project::{ExecutionMode, ProductionStage, ProjectRecord},
    scene_ir::{CharacterSpecIR, SceneIR},
    SceneForgeError,
};

use crate::artifacts::ArtifactRecord;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorkerRecord {
    pub id: String,
    pub name: String,
    pub status: String,
    pub cpu_info: String,
    pub ram_bytes: u64,
    pub gpu_info: String,
    pub blender_version: String,
    pub render_engines: Vec<String>,
    pub disk_free_bytes: u64,
    pub os_name: String,
    pub current_workload: u32,
    pub supported_formats: Vec<String>,
    pub last_heartbeat_at: DateTime<Utc>,
    pub registered_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderJobRecord {
    pub id: String,
    pub project_id: String,
    pub shot_id: String,
    pub worker_id: Option<String>,
    pub status: String,
    pub render_profile: String,
    pub frame_start: u32,
    pub frame_end: u32,
    pub completed_frames: u32,
    pub failed_frames: u32,
    pub attempt: u32,
    pub max_attempts: u32,
    pub compiled_scene_hash: String,
    pub blend_artifact_id: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderFrameRecord {
    pub id: String,
    pub job_id: String,
    pub project_id: String,
    pub shot_id: String,
    pub frame_number: u32,
    pub status: String,
    pub attempt: u32,
    pub sha256: Option<String>,
    pub artifact_id: Option<String>,
    pub storage_path: Option<String>,
    pub error_message: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub id: String,
    pub project_id: String,
    pub stage: String,
    pub approved: bool,
    pub reviewer: String,
    pub notes: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEventRecord {
    pub id: i64,
    pub project_id: Option<String>,
    pub job_id: Option<String>,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Database {
    pool: SqlitePool,
}

fn db_err(e: sqlx::Error) -> SceneForgeError {
    SceneForgeError::Storage(format!("database error: {e}"))
}

fn parse_dt(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn enum_to_snake<T: Serialize>(val: &T) -> String {
    serde_json::to_string(val)
        .unwrap_or_else(|_| "\"unknown\"".to_string())
        .trim_matches('"')
        .to_string()
}

fn snake_to_enum<T: for<'de> Deserialize<'de> + Default>(raw: &str) -> T {
    let quoted = format!("\"{raw}\"");
    serde_json::from_str(&quoted).unwrap_or_default()
}

impl Database {
    /// Connect to SQLite (or `:memory:`) and run embedded migrations.
    pub async fn connect(database_url: &str) -> Result<Self, SceneForgeError> {
        let opts = SqliteConnectOptions::from_str(database_url)
            .map_err(db_err)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(5));

        let max_conns = if database_url.contains(":memory:") { 1 } else { 8 };
        let pool = SqlitePoolOptions::new()
            .max_connections(max_conns)
            .connect_with(opts)
            .await
            .map_err(db_err)?;

        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("migration error: {e}")))?;

        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    // ---------------------------------------------------------------------
    // Projects & Shots
    // ---------------------------------------------------------------------

    pub async fn create_project(
        &self,
        id: &str,
        title: &str,
        creative_prompt: &str,
        execution_mode: ExecutionMode,
        scene_ir: Option<&SceneIR>,
    ) -> Result<ProjectRecord, SceneForgeError> {
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mode_str = enum_to_snake(&execution_mode);
        let stage = ProductionStage::CreativeInterpretation;
        let stage_str = enum_to_snake(&stage);
        let (ir_json, ir_hash) = match scene_ir {
            Some(ir) => (
                Some(serde_json::to_string(ir).map_err(|e| SceneForgeError::Internal(e.to_string()))?),
                Some(ir.canonical_hash().map_err(|e| SceneForgeError::Internal(e.to_string()))?),
            ),
            None => (None, None),
        };

        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query(
            "INSERT INTO projects (id, title, creative_prompt, execution_mode, stage, status, scene_ir_json, scene_ir_hash, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, 'active', ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(title)
        .bind(creative_prompt)
        .bind(&mode_str)
        .bind(&stage_str)
        .bind(&ir_json)
        .bind(&ir_hash)
        .bind(&now_str)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if let Some(ir) = scene_ir {
            Self::sync_shots_tx(&mut tx, id, ir, &now_str).await?;
        }
        tx.commit().await.map_err(db_err)?;

        self.get_project(id)
            .await?
            .ok_or_else(|| SceneForgeError::Internal("created project missing".into()))
    }

    async fn sync_shots_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        project_id: &str,
        ir: &SceneIR,
        now_str: &str,
    ) -> Result<(), SceneForgeError> {
        sqlx::query("DELETE FROM shots WHERE project_id = ?")
            .bind(project_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;

        for (idx, shot) in ir.shots.iter().enumerate() {
            let shot_json = serde_json::to_string(shot)
                .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
            let row_id = format!("{project_id}::{}", shot.id);
            sqlx::query(
                "INSERT INTO shots (id, project_id, scene_id, order_index, purpose, subject, duration_frames, environment_id, camera_type, camera_movement, lighting_preset, shot_json, approved, updated_at)
                 VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?)",
            )
            .bind(&row_id)
            .bind(project_id)
            .bind(idx as i64)
            .bind(&shot.purpose)
            .bind(&shot.subject)
            .bind(shot.duration_frames as i64)
            .bind(&shot.environment)
            .bind(&shot.camera.camera_type)
            .bind(&shot.camera.movement)
            .bind(shot.lighting.preset_name())
            .bind(&shot_json)
            .bind(now_str)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        }
        Ok(())
    }

    pub async fn update_project_scene_ir(
        &self,
        project_id: &str,
        scene_ir: &SceneIR,
        stage: Option<ProductionStage>,
        status: Option<&str>,
    ) -> Result<ProjectRecord, SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        let ir_json =
            serde_json::to_string(scene_ir).map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let ir_hash = scene_ir
            .canonical_hash()
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;

        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let existing = sqlx::query("SELECT stage, status FROM projects WHERE id = ?")
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;

        let next_stage = stage
            .map(|s| enum_to_snake(&s))
            .unwrap_or_else(|| existing.get::<String, _>("stage"));
        let next_status = status
            .map(ToString::to_string)
            .unwrap_or_else(|| existing.get::<String, _>("status"));

        sqlx::query(
            "UPDATE projects SET title = ?, stage = ?, status = ?, scene_ir_json = ?, scene_ir_hash = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&scene_ir.project.title)
        .bind(&next_stage)
        .bind(&next_status)
        .bind(&ir_json)
        .bind(&ir_hash)
        .bind(&now_str)
        .bind(project_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        Self::sync_shots_tx(&mut tx, project_id, scene_ir, &now_str).await?;
        tx.commit().await.map_err(db_err)?;

        self.get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))
    }

    pub async fn update_project_stage(
        &self,
        project_id: &str,
        stage: ProductionStage,
        status: &str,
    ) -> Result<(), SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        let res = sqlx::query("UPDATE projects SET stage = ?, status = ?, updated_at = ? WHERE id = ?")
            .bind(enum_to_snake(&stage))
            .bind(status)
            .bind(&now_str)
            .bind(project_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(SceneForgeError::NotFound(format!("project {project_id}")));
        }
        Ok(())
    }

    pub async fn get_project(&self, id: &str) -> Result<Option<ProjectRecord>, SceneForgeError> {
        let row = sqlx::query("SELECT * FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.map(Self::row_to_project).transpose()
    }

    pub async fn list_projects(&self) -> Result<Vec<ProjectRecord>, SceneForgeError> {
        let rows = sqlx::query("SELECT * FROM projects ORDER BY updated_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        rows.into_iter().map(Self::row_to_project).collect()
    }

    pub async fn delete_project(&self, id: &str) -> Result<bool, SceneForgeError> {
        let res = sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(res.rows_affected() > 0)
    }

    fn row_to_project(row: sqlx::sqlite::SqliteRow) -> Result<ProjectRecord, SceneForgeError> {
        let ir_str: Option<String> = row.get("scene_ir_json");
        let scene_ir = match ir_str {
            Some(s) if !s.is_empty() => Some(
                serde_json::from_str(&s)
                    .map_err(|e| SceneForgeError::Storage(format!("corrupt scene_ir_json: {e}")))?,
            ),
            _ => None,
        };
        Ok(ProjectRecord {
            id: row.get("id"),
            title: row.get("title"),
            creative_prompt: row.get("creative_prompt"),
            execution_mode: snake_to_enum(&row.get::<String, _>("execution_mode")),
            stage: snake_to_enum(&row.get::<String, _>("stage")),
            status: row.get("status"),
            scene_ir,
            scene_ir_hash: row.get("scene_ir_hash"),
            created_at: parse_dt(&row.get::<String, _>("created_at")),
            updated_at: parse_dt(&row.get::<String, _>("updated_at")),
        })
    }

    // ---------------------------------------------------------------------
    // Characters & Assets
    // ---------------------------------------------------------------------

    pub async fn upsert_character(
        &self,
        project_id: Option<&str>,
        spec: &CharacterSpecIR,
        identity_hash: &str,
        asset_id: Option<&str>,
    ) -> Result<(), SceneForgeError> {
        let now = Utc::now().to_rfc3339();
        let spec_json =
            serde_json::to_string(spec).map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        sqlx::query(
            "INSERT INTO characters (id, project_id, name, archetype, version, identity_hash, spec_json, asset_id, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                archetype = excluded.archetype,
                version = excluded.version,
                identity_hash = excluded.identity_hash,
                spec_json = excluded.spec_json,
                asset_id = excluded.asset_id,
                updated_at = excluded.updated_at",
        )
        .bind(&spec.id)
        .bind(project_id)
        .bind(&spec.name)
        .bind(&spec.archetype)
        .bind(spec.version.max(1) as i64)
        .bind(identity_hash)
        .bind(&spec_json)
        .bind(asset_id)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_character(&self, id: &str) -> Result<Option<CharacterSpecIR>, SceneForgeError> {
        let row = sqlx::query("SELECT spec_json FROM characters WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.map(|r| {
            serde_json::from_str(&r.get::<String, _>("spec_json"))
                .map_err(|e| SceneForgeError::Storage(e.to_string()))
        })
        .transpose()
    }

    pub async fn list_characters(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<CharacterSpecIR>, SceneForgeError> {
        let rows = if let Some(pid) = project_id {
            sqlx::query("SELECT spec_json FROM characters WHERE project_id = ? ORDER BY updated_at DESC")
                .bind(pid)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        } else {
            sqlx::query("SELECT spec_json FROM characters ORDER BY updated_at DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        };
        rows.into_iter()
            .map(|r| {
                serde_json::from_str(&r.get::<String, _>("spec_json"))
                    .map_err(|e| SceneForgeError::Storage(e.to_string()))
            })
            .collect()
    }

    pub async fn insert_asset_with_version(
        &self,
        asset: &AssetRecord,
        parent_version: Option<u32>,
        change_summary: &str,
    ) -> Result<(), SceneForgeError> {
        let now_str = asset.created_at.to_rfc3339();
        let upd_str = asset.updated_at.to_rfc3339();
        let kind_str = enum_to_snake(&asset.kind);
        let tags_json = serde_json::to_string(&asset.tags)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let license_json = serde_json::to_string(&asset.license)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let metadata_json = serde_json::to_string(&asset.metadata)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;

        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query(
            "INSERT INTO assets (id, name, kind, format, version, sha256, storage_path, size_bytes, tags_json, license_json, metadata_json, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                version = excluded.version,
                sha256 = excluded.sha256,
                storage_path = excluded.storage_path,
                size_bytes = excluded.size_bytes,
                tags_json = excluded.tags_json,
                license_json = excluded.license_json,
                metadata_json = excluded.metadata_json,
                updated_at = excluded.updated_at",
        )
        .bind(&asset.id)
        .bind(&asset.name)
        .bind(&kind_str)
        .bind(&asset.format)
        .bind(asset.version as i64)
        .bind(&asset.sha256)
        .bind(&asset.storage_path)
        .bind(asset.size_bytes as i64)
        .bind(&tags_json)
        .bind(&license_json)
        .bind(&metadata_json)
        .bind(&now_str)
        .bind(&upd_str)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        let ver_id = format!("{}::v{}", asset.id, asset.version);
        sqlx::query(
            "INSERT OR IGNORE INTO asset_versions (id, asset_id, version, sha256, storage_path, parent_version, change_summary, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&ver_id)
        .bind(&asset.id)
        .bind(asset.version as i64)
        .bind(&asset.sha256)
        .bind(&asset.storage_path)
        .bind(parent_version.map(|v| v as i64))
        .bind(change_summary)
        .bind(&upd_str)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn get_asset(&self, id: &str) -> Result<Option<AssetRecord>, SceneForgeError> {
        let row = sqlx::query("SELECT * FROM assets WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.map(Self::row_to_asset).transpose()
    }

    pub async fn search_assets(
        &self,
        query: Option<&str>,
        kind: Option<AssetKind>,
    ) -> Result<Vec<AssetRecord>, SceneForgeError> {
        let rows = match (query, kind) {
            (Some(q), Some(k)) => {
                let pat = format!("%{q}%");
                sqlx::query(
                    "SELECT * FROM assets WHERE kind = ? AND (name LIKE ? OR tags_json LIKE ?) ORDER BY updated_at DESC",
                )
                .bind(enum_to_snake(&k))
                .bind(&pat)
                .bind(&pat)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
            }
            (Some(q), None) => {
                let pat = format!("%{q}%");
                sqlx::query(
                    "SELECT * FROM assets WHERE name LIKE ? OR tags_json LIKE ? ORDER BY updated_at DESC",
                )
                .bind(&pat)
                .bind(&pat)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
            }
            (None, Some(k)) => sqlx::query("SELECT * FROM assets WHERE kind = ? ORDER BY updated_at DESC")
                .bind(enum_to_snake(&k))
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?,
            (None, None) => sqlx::query("SELECT * FROM assets ORDER BY updated_at DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?,
        };
        rows.into_iter().map(Self::row_to_asset).collect()
    }

    pub async fn list_asset_versions(
        &self,
        asset_id: &str,
    ) -> Result<Vec<AssetVersionRecord>, SceneForgeError> {
        let rows = sqlx::query(
            "SELECT * FROM asset_versions WHERE asset_id = ? ORDER BY version DESC",
        )
        .bind(asset_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| AssetVersionRecord {
                id: r.get("id"),
                asset_id: r.get("asset_id"),
                version: r.get::<i64, _>("version") as u32,
                sha256: r.get("sha256"),
                storage_path: r.get("storage_path"),
                parent_version: r.get::<Option<i64>, _>("parent_version").map(|v| v as u32),
                change_summary: r.get("change_summary"),
                created_at: parse_dt(&r.get::<String, _>("created_at")),
            })
            .collect())
    }

    fn row_to_asset(row: sqlx::sqlite::SqliteRow) -> Result<AssetRecord, SceneForgeError> {
        let kind_str: String = row.get("kind");
        let kind: AssetKind = serde_json::from_str(&format!("\"{kind_str}\""))
            .map_err(|e| SceneForgeError::Storage(format!("invalid asset kind: {e}")))?;
        let tags: Vec<String> = serde_json::from_str(&row.get::<String, _>("tags_json"))
            .unwrap_or_default();
        let license: AssetLicense = serde_json::from_str(&row.get::<String, _>("license_json"))
            .unwrap_or_default();
        let metadata: serde_json::Value =
            serde_json::from_str(&row.get::<String, _>("metadata_json"))
                .unwrap_or_else(|_| serde_json::json!({}));
        Ok(AssetRecord {
            id: row.get("id"),
            name: row.get("name"),
            kind,
            format: row.get("format"),
            version: row.get::<i64, _>("version") as u32,
            sha256: row.get("sha256"),
            storage_path: row.get("storage_path"),
            size_bytes: row.get::<i64, _>("size_bytes") as u64,
            tags,
            license,
            metadata,
            created_at: parse_dt(&row.get::<String, _>("created_at")),
            updated_at: parse_dt(&row.get::<String, _>("updated_at")),
        })
    }

    // ---------------------------------------------------------------------
    // Workers
    // ---------------------------------------------------------------------

    pub async fn upsert_worker(
        &self,
        worker: &WorkerRecord,
        token_hash: &str,
    ) -> Result<(), SceneForgeError> {
        let engines = serde_json::to_string(&worker.render_engines).unwrap_or_else(|_| "[]".into());
        let formats =
            serde_json::to_string(&worker.supported_formats).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT INTO workers (id, name, token_hash, status, cpu_info, ram_bytes, gpu_info, blender_version, render_engines_json, disk_free_bytes, os_name, current_workload, supported_formats_json, last_heartbeat_at, registered_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                token_hash = excluded.token_hash,
                status = excluded.status,
                cpu_info = excluded.cpu_info,
                ram_bytes = excluded.ram_bytes,
                gpu_info = excluded.gpu_info,
                blender_version = excluded.blender_version,
                render_engines_json = excluded.render_engines_json,
                disk_free_bytes = excluded.disk_free_bytes,
                os_name = excluded.os_name,
                current_workload = excluded.current_workload,
                supported_formats_json = excluded.supported_formats_json,
                last_heartbeat_at = excluded.last_heartbeat_at",
        )
        .bind(&worker.id)
        .bind(&worker.name)
        .bind(token_hash)
        .bind(&worker.status)
        .bind(&worker.cpu_info)
        .bind(worker.ram_bytes as i64)
        .bind(&worker.gpu_info)
        .bind(&worker.blender_version)
        .bind(&engines)
        .bind(worker.disk_free_bytes as i64)
        .bind(&worker.os_name)
        .bind(worker.current_workload as i64)
        .bind(&formats)
        .bind(worker.last_heartbeat_at.to_rfc3339())
        .bind(worker.registered_at.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn update_worker_heartbeat(
        &self,
        worker_id: &str,
        current_workload: u32,
        disk_free_bytes: u64,
        status: &str,
    ) -> Result<bool, SceneForgeError> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE workers SET last_heartbeat_at = ?, current_workload = ?, disk_free_bytes = ?, status = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(current_workload as i64)
        .bind(disk_free_bytes as i64)
        .bind(status)
        .bind(worker_id)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn get_worker_token_hash(
        &self,
        worker_id: &str,
    ) -> Result<Option<String>, SceneForgeError> {
        let row = sqlx::query("SELECT token_hash FROM workers WHERE id = ?")
            .bind(worker_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(row.map(|r| r.get("token_hash")))
    }

    /// Set (or slide) the expiry of a worker's short-lived credential.
    pub async fn set_worker_token_expiry(
        &self,
        worker_id: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<(), SceneForgeError> {
        sqlx::query("UPDATE workers SET token_expires_at = ? WHERE id = ?")
            .bind(expires_at.to_rfc3339())
            .bind(worker_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    /// Return `(token_hash, token_expires_at)` for a worker.
    pub async fn get_worker_credentials(
        &self,
        worker_id: &str,
    ) -> Result<Option<(String, Option<DateTime<Utc>>)>, SceneForgeError> {
        let row = sqlx::query("SELECT token_hash, token_expires_at FROM workers WHERE id = ?")
            .bind(worker_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(row.map(|r| {
            let exp: Option<String> = r.get("token_expires_at");
            (r.get("token_hash"), exp.map(|e| parse_dt(&e)))
        }))
    }

    pub async fn list_workers(&self) -> Result<Vec<WorkerRecord>, SceneForgeError> {
        let rows = sqlx::query("SELECT * FROM workers ORDER BY last_heartbeat_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(|r| WorkerRecord {
                id: r.get("id"),
                name: r.get("name"),
                status: r.get("status"),
                cpu_info: r.get("cpu_info"),
                ram_bytes: r.get::<i64, _>("ram_bytes") as u64,
                gpu_info: r.get("gpu_info"),
                blender_version: r.get("blender_version"),
                render_engines: serde_json::from_str(&r.get::<String, _>("render_engines_json"))
                    .unwrap_or_default(),
                disk_free_bytes: r.get::<i64, _>("disk_free_bytes") as u64,
                os_name: r.get("os_name"),
                current_workload: r.get::<i64, _>("current_workload") as u32,
                supported_formats: serde_json::from_str(
                    &r.get::<String, _>("supported_formats_json"),
                )
                .unwrap_or_default(),
                last_heartbeat_at: parse_dt(&r.get::<String, _>("last_heartbeat_at")),
                registered_at: parse_dt(&r.get::<String, _>("registered_at")),
            })
            .collect())
    }

    pub async fn mark_stale_workers_offline(
        &self,
        cutoff: DateTime<Utc>,
    ) -> Result<Vec<String>, SceneForgeError> {
        let cutoff_str = cutoff.to_rfc3339();
        let rows = sqlx::query(
            "SELECT id FROM workers WHERE status = 'online' AND last_heartbeat_at < ?",
        )
        .bind(&cutoff_str)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let ids: Vec<String> = rows.into_iter().map(|r| r.get("id")).collect();
        if !ids.is_empty() {
            sqlx::query(
                "UPDATE workers SET status = 'offline' WHERE status = 'online' AND last_heartbeat_at < ?",
            )
            .bind(&cutoff_str)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        }
        Ok(ids)
    }

    // ---------------------------------------------------------------------
    // Render Jobs & Frames
    // ---------------------------------------------------------------------

    pub async fn create_render_job(
        &self,
        job: &RenderJobRecord,
    ) -> Result<RenderJobRecord, SceneForgeError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let now_str = job.created_at.to_rfc3339();
        let upd_str = job.updated_at.to_rfc3339();
        sqlx::query(
            "INSERT INTO render_jobs (id, project_id, shot_id, worker_id, status, render_profile, frame_start, frame_end, completed_frames, failed_frames, attempt, max_attempts, compiled_scene_hash, blend_artifact_id, error_message, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&job.id)
        .bind(&job.project_id)
        .bind(&job.shot_id)
        .bind(&job.worker_id)
        .bind(&job.status)
        .bind(&job.render_profile)
        .bind(job.frame_start as i64)
        .bind(job.frame_end as i64)
        .bind(job.completed_frames as i64)
        .bind(job.failed_frames as i64)
        .bind(job.attempt as i64)
        .bind(job.max_attempts as i64)
        .bind(&job.compiled_scene_hash)
        .bind(&job.blend_artifact_id)
        .bind(&job.error_message)
        .bind(&now_str)
        .bind(&upd_str)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        let step = if job.render_profile.eq_ignore_ascii_case("fast_cpu") { 2 } else { 1 };
        for frame_num in (job.frame_start..=job.frame_end).step_by(step) {
            let fid = format!("{}::f{frame_num:05}", job.id);
            sqlx::query(
                "INSERT INTO render_frames (id, job_id, project_id, shot_id, frame_number, status, attempt, updated_at)
                 VALUES (?, ?, ?, ?, ?, 'PENDING', 0, ?)",
            )
            .bind(&fid)
            .bind(&job.id)
            .bind(&job.project_id)
            .bind(&job.shot_id)
            .bind(frame_num as i64)
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(job.clone())
    }

    pub async fn claim_next_render_job(
        &self,
        worker_id: &str,
    ) -> Result<Option<RenderJobRecord>, SceneForgeError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let candidate = sqlx::query(
            "SELECT id FROM render_jobs WHERE status IN ('QUEUED', 'RETRY_PENDING', 'REASSIGNED') ORDER BY created_at ASC LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        let Some(row) = candidate else {
            tx.commit().await.map_err(db_err)?;
            return Ok(None);
        };
        let job_id: String = row.get("id");
        let now_str = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE render_jobs SET worker_id = ?, status = 'ASSIGNED', attempt = attempt + 1, updated_at = ?
             WHERE id = ? AND status IN ('QUEUED', 'RETRY_PENDING', 'REASSIGNED')",
        )
        .bind(worker_id)
        .bind(&now_str)
        .bind(&job_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if res.rows_affected() == 0 {
            tx.commit().await.map_err(db_err)?;
            return Ok(None);
        }

        let job_row = sqlx::query("SELECT * FROM render_jobs WHERE id = ?")
            .bind(&job_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(Some(Self::row_to_job(job_row)))
    }

    pub async fn update_job_status(
        &self,
        job_id: &str,
        status: &str,
        error_message: Option<&str>,
        blend_artifact_id: Option<&str>,
    ) -> Result<(), SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE render_jobs
             SET status = ?,
                 error_message = COALESCE(?, error_message),
                 blend_artifact_id = COALESCE(?, blend_artifact_id),
                 updated_at = ?
             WHERE id = ?",
        )
        .bind(status)
        .bind(error_message)
        .bind(blend_artifact_id)
        .bind(&now_str)
        .bind(job_id)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn mark_frame_result(
        &self,
        job_id: &str,
        frame_number: u32,
        status: &str,
        sha256: Option<&str>,
        artifact_id: Option<&str>,
        storage_path: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<(), SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query(
            "UPDATE render_frames
             SET status = ?,
                 attempt = attempt + 1,
                 sha256 = COALESCE(?, sha256),
                 artifact_id = COALESCE(?, artifact_id),
                 storage_path = COALESCE(?, storage_path),
                 error_message = ?,
                 updated_at = ?
             WHERE job_id = ? AND frame_number = ?",
        )
        .bind(status)
        .bind(sha256)
        .bind(artifact_id)
        .bind(storage_path)
        .bind(error_message)
        .bind(&now_str)
        .bind(job_id)
        .bind(frame_number as i64)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        let counts = sqlx::query(
            "SELECT
                SUM(CASE WHEN status = 'COMPLETED' THEN 1 ELSE 0 END) AS done_cnt,
                SUM(CASE WHEN status = 'FAILED' THEN 1 ELSE 0 END) AS fail_cnt
             FROM render_frames WHERE job_id = ?",
        )
        .bind(job_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        let done_cnt: i64 = counts.get::<Option<i64>, _>("done_cnt").unwrap_or(0);
        let fail_cnt: i64 = counts.get::<Option<i64>, _>("fail_cnt").unwrap_or(0);
        sqlx::query(
            "UPDATE render_jobs SET completed_frames = ?, failed_frames = ?, updated_at = ? WHERE id = ?",
        )
        .bind(done_cnt)
        .bind(fail_cnt)
        .bind(&now_str)
        .bind(job_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn reset_failed_frames_for_retry(
        &self,
        job_id: &str,
    ) -> Result<Vec<u32>, SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT frame_number FROM render_frames WHERE job_id = ? AND status != 'COMPLETED' ORDER BY frame_number ASC",
        )
        .bind(job_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;
        let pending_frames: Vec<u32> = rows
            .into_iter()
            .map(|r| r.get::<i64, _>("frame_number") as u32)
            .collect();
        if !pending_frames.is_empty() {
            sqlx::query(
                "UPDATE render_frames SET status = 'PENDING', error_message = NULL, updated_at = ?
                 WHERE job_id = ? AND status != 'COMPLETED'",
            )
            .bind(&now_str)
            .bind(job_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

            sqlx::query(
                "UPDATE render_jobs SET status = 'RETRY_PENDING', failed_frames = 0, error_message = NULL, updated_at = ? WHERE id = ?",
            )
            .bind(&now_str)
            .bind(job_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(pending_frames)
    }

    pub async fn reassign_jobs_for_worker(&self, worker_id: &str) -> Result<Vec<String>, SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        let rows = sqlx::query(
            "SELECT id FROM render_jobs WHERE worker_id = ? AND status IN ('ASSIGNED', 'DOWNLOADING', 'PREPARING', 'RENDERING', 'UPLOADING')",
        )
        .bind(worker_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let ids: Vec<String> = rows.into_iter().map(|r| r.get("id")).collect();
        if !ids.is_empty() {
            sqlx::query(
                "UPDATE render_jobs
                 SET worker_id = NULL, status = 'REASSIGNED', error_message = 'worker disconnected', updated_at = ?
                 WHERE worker_id = ? AND status IN ('ASSIGNED', 'DOWNLOADING', 'PREPARING', 'RENDERING', 'UPLOADING')",
            )
            .bind(&now_str)
            .bind(worker_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        }
        Ok(ids)
    }

    pub async fn get_render_job(
        &self,
        job_id: &str,
    ) -> Result<Option<RenderJobRecord>, SceneForgeError> {
        let row = sqlx::query("SELECT * FROM render_jobs WHERE id = ?")
            .bind(job_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(row.map(Self::row_to_job))
    }

    pub async fn list_render_jobs(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<RenderJobRecord>, SceneForgeError> {
        let rows = if let Some(pid) = project_id {
            sqlx::query("SELECT * FROM render_jobs WHERE project_id = ? ORDER BY created_at DESC")
                .bind(pid)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        } else {
            sqlx::query("SELECT * FROM render_jobs ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        };
        Ok(rows.into_iter().map(Self::row_to_job).collect())
    }

    pub async fn list_render_frames(
        &self,
        job_id: &str,
    ) -> Result<Vec<RenderFrameRecord>, SceneForgeError> {
        let rows = sqlx::query(
            "SELECT * FROM render_frames WHERE job_id = ? ORDER BY frame_number ASC",
        )
        .bind(job_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(|r| RenderFrameRecord {
                id: r.get("id"),
                job_id: r.get("job_id"),
                project_id: r.get("project_id"),
                shot_id: r.get("shot_id"),
                frame_number: r.get::<i64, _>("frame_number") as u32,
                status: r.get("status"),
                attempt: r.get::<i64, _>("attempt") as u32,
                sha256: r.get("sha256"),
                artifact_id: r.get("artifact_id"),
                storage_path: r.get("storage_path"),
                error_message: r.get("error_message"),
                updated_at: parse_dt(&r.get::<String, _>("updated_at")),
            })
            .collect())
    }

    fn row_to_job(r: sqlx::sqlite::SqliteRow) -> RenderJobRecord {
        RenderJobRecord {
            id: r.get("id"),
            project_id: r.get("project_id"),
            shot_id: r.get("shot_id"),
            worker_id: r.get("worker_id"),
            status: r.get("status"),
            render_profile: r.get("render_profile"),
            frame_start: r.get::<i64, _>("frame_start") as u32,
            frame_end: r.get::<i64, _>("frame_end") as u32,
            completed_frames: r.get::<i64, _>("completed_frames") as u32,
            failed_frames: r.get::<i64, _>("failed_frames") as u32,
            attempt: r.get::<i64, _>("attempt") as u32,
            max_attempts: r.get::<i64, _>("max_attempts") as u32,
            compiled_scene_hash: r.get("compiled_scene_hash"),
            blend_artifact_id: r.get("blend_artifact_id"),
            error_message: r.get("error_message"),
            created_at: parse_dt(&r.get::<String, _>("created_at")),
            updated_at: parse_dt(&r.get::<String, _>("updated_at")),
        }
    }

    // ---------------------------------------------------------------------
    // Artifacts, Approvals & Audit Events
    // ---------------------------------------------------------------------

    pub async fn insert_artifact(&self, art: &ArtifactRecord) -> Result<(), SceneForgeError> {
        let meta = serde_json::to_string(&art.metadata).unwrap_or_else(|_| "{}".into());
        sqlx::query(
            "INSERT INTO artifacts (id, project_id, job_id, shot_id, kind, filename, content_type, sha256, storage_path, size_bytes, metadata_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&art.id)
        .bind(&art.project_id)
        .bind(&art.job_id)
        .bind(&art.shot_id)
        .bind(&art.kind)
        .bind(&art.filename)
        .bind(&art.content_type)
        .bind(&art.sha256)
        .bind(&art.storage_path)
        .bind(art.size_bytes as i64)
        .bind(&meta)
        .bind(art.created_at.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_artifact(&self, id: &str) -> Result<Option<ArtifactRecord>, SceneForgeError> {
        let row = sqlx::query("SELECT * FROM artifacts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(row.map(Self::row_to_artifact))
    }

    pub async fn list_artifacts(
        &self,
        project_id: &str,
        kind: Option<&str>,
    ) -> Result<Vec<ArtifactRecord>, SceneForgeError> {
        let rows = if let Some(k) = kind {
            sqlx::query(
                "SELECT * FROM artifacts WHERE project_id = ? AND kind = ? ORDER BY created_at DESC",
            )
            .bind(project_id)
            .bind(k)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?
        } else {
            sqlx::query("SELECT * FROM artifacts WHERE project_id = ? ORDER BY created_at DESC")
                .bind(project_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        };
        Ok(rows.into_iter().map(Self::row_to_artifact).collect())
    }

    fn row_to_artifact(r: sqlx::sqlite::SqliteRow) -> ArtifactRecord {
        ArtifactRecord {
            id: r.get("id"),
            project_id: r.get("project_id"),
            job_id: r.get("job_id"),
            shot_id: r.get("shot_id"),
            kind: r.get("kind"),
            filename: r.get("filename"),
            content_type: r.get("content_type"),
            sha256: r.get("sha256"),
            storage_path: r.get("storage_path"),
            size_bytes: r.get::<i64, _>("size_bytes") as u64,
            metadata: serde_json::from_str(&r.get::<String, _>("metadata_json"))
                .unwrap_or_else(|_| serde_json::json!({})),
            created_at: parse_dt(&r.get::<String, _>("created_at")),
        }
    }

    pub async fn record_approval(
        &self,
        project_id: &str,
        stage: &str,
        approved: bool,
        reviewer: &str,
        notes: &str,
    ) -> Result<ApprovalRecord, SceneForgeError> {
        let rec = ApprovalRecord {
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project_id.to_string(),
            stage: stage.to_string(),
            approved,
            reviewer: reviewer.to_string(),
            notes: notes.to_string(),
            created_at: Utc::now(),
        };
        sqlx::query(
            "INSERT INTO approvals (id, project_id, stage, approved, reviewer, notes, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&rec.id)
        .bind(&rec.project_id)
        .bind(&rec.stage)
        .bind(if rec.approved { 1i64 } else { 0i64 })
        .bind(&rec.reviewer)
        .bind(&rec.notes)
        .bind(rec.created_at.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(rec)
    }

    pub async fn list_approvals(
        &self,
        project_id: &str,
    ) -> Result<Vec<ApprovalRecord>, SceneForgeError> {
        let rows = sqlx::query(
            "SELECT * FROM approvals WHERE project_id = ? ORDER BY created_at ASC",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(|r| ApprovalRecord {
                id: r.get("id"),
                project_id: r.get("project_id"),
                stage: r.get("stage"),
                approved: r.get::<i64, _>("approved") != 0,
                reviewer: r.get("reviewer"),
                notes: r.get("notes"),
                created_at: parse_dt(&r.get::<String, _>("created_at")),
            })
            .collect())
    }

    pub async fn record_event(
        &self,
        project_id: Option<&str>,
        job_id: Option<&str>,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> Result<i64, SceneForgeError> {
        let now_str = Utc::now().to_rfc3339();
        let payload_str = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());
        let res = sqlx::query(
            "INSERT INTO events (project_id, job_id, event_type, payload_json, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(project_id)
        .bind(job_id)
        .bind(event_type)
        .bind(&payload_str)
        .bind(&now_str)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(res.last_insert_rowid())
    }

    pub async fn list_events(
        &self,
        project_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditEventRecord>, SceneForgeError> {
        let rows = if let Some(pid) = project_id {
            sqlx::query("SELECT * FROM events WHERE project_id = ? ORDER BY id DESC LIMIT ?")
                .bind(pid)
                .bind(limit)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        } else {
            sqlx::query("SELECT * FROM events ORDER BY id DESC LIMIT ?")
                .bind(limit)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        };
        Ok(rows
            .into_iter()
            .map(|r| AuditEventRecord {
                id: r.get("id"),
                project_id: r.get("project_id"),
                job_id: r.get("job_id"),
                event_type: r.get("event_type"),
                payload: serde_json::from_str(&r.get::<String, _>("payload_json"))
                    .unwrap_or_else(|_| serde_json::json!({})),
                created_at: parse_dt(&r.get::<String, _>("created_at")),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn database_migrates_and_tracks_jobs_and_frames() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let proj = db
            .create_project("p1", "Demo", "Make a forest shot", ExecutionMode::Autonomous, None)
            .await
            .unwrap();
        assert_eq!(proj.id, "p1");

        let job = RenderJobRecord {
            id: "job1".into(),
            project_id: "p1".into(),
            shot_id: "shot_001".into(),
            worker_id: None,
            status: "QUEUED".into(),
            render_profile: "draft".into(),
            frame_start: 1,
            frame_end: 5,
            completed_frames: 0,
            failed_frames: 0,
            attempt: 0,
            max_attempts: 3,
            compiled_scene_hash: "abc".into(),
            blend_artifact_id: None,
            error_message: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        db.create_render_job(&job).await.unwrap();
        let frames = db.list_render_frames("job1").await.unwrap();
        assert_eq!(frames.len(), 5);

        db.mark_frame_result("job1", 1, "COMPLETED", Some("h1"), None, None, None)
            .await
            .unwrap();
        db.mark_frame_result("job1", 2, "FAILED", None, None, None, Some("crash"))
            .await
            .unwrap();

        let retried = db.reset_failed_frames_for_retry("job1").await.unwrap();
        assert_eq!(retried, vec![2, 3, 4, 5]);
        let j = db.get_render_job("job1").await.unwrap().unwrap();
        assert_eq!(j.completed_frames, 1);
        assert_eq!(j.status, "RETRY_PENDING");
    }
}
