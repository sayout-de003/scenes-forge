-- SceneForge initial SQLite schema (PRD Section 21.1)

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    creative_prompt TEXT NOT NULL,
    execution_mode TEXT NOT NULL DEFAULT 'autonomous',
    stage TEXT NOT NULL DEFAULT 'creative_interpretation',
    status TEXT NOT NULL DEFAULT 'active',
    scene_ir_json TEXT,
    scene_ir_hash TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS scenes (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    environment_id TEXT NOT NULL,
    definition_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS shots (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    scene_id TEXT,
    order_index INTEGER NOT NULL,
    purpose TEXT NOT NULL DEFAULT '',
    subject TEXT NOT NULL DEFAULT '',
    duration_frames INTEGER NOT NULL,
    environment_id TEXT NOT NULL,
    camera_type TEXT NOT NULL,
    camera_movement TEXT NOT NULL,
    lighting_preset TEXT NOT NULL,
    shot_json TEXT NOT NULL,
    dependency_hash TEXT,
    approved INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS characters (
    id TEXT PRIMARY KEY,
    project_id TEXT,
    name TEXT NOT NULL,
    archetype TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    identity_hash TEXT NOT NULL,
    spec_json TEXT NOT NULL,
    asset_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS assets (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    format TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    sha256 TEXT NOT NULL,
    storage_path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    tags_json TEXT NOT NULL,
    license_json TEXT NOT NULL,
    metadata_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS asset_versions (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    storage_path TEXT NOT NULL,
    parent_version INTEGER,
    change_summary TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS animations (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    category TEXT NOT NULL,
    layer TEXT NOT NULL,
    default_duration_frames INTEGER NOT NULL,
    loopable INTEGER NOT NULL DEFAULT 0,
    spec_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS workers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'online',
    cpu_info TEXT NOT NULL,
    ram_bytes INTEGER NOT NULL,
    gpu_info TEXT NOT NULL,
    blender_version TEXT NOT NULL,
    render_engines_json TEXT NOT NULL,
    disk_free_bytes INTEGER NOT NULL,
    os_name TEXT NOT NULL,
    current_workload INTEGER NOT NULL DEFAULT 0,
    supported_formats_json TEXT NOT NULL,
    last_heartbeat_at TEXT NOT NULL,
    registered_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS render_jobs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    shot_id TEXT NOT NULL,
    worker_id TEXT REFERENCES workers(id) ON DELETE SET NULL,
    status TEXT NOT NULL DEFAULT 'QUEUED',
    render_profile TEXT NOT NULL DEFAULT 'preview',
    frame_start INTEGER NOT NULL,
    frame_end INTEGER NOT NULL,
    completed_frames INTEGER NOT NULL DEFAULT 0,
    failed_frames INTEGER NOT NULL DEFAULT 0,
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    compiled_scene_hash TEXT NOT NULL,
    blend_artifact_id TEXT,
    error_message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS render_frames (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES render_jobs(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL,
    shot_id TEXT NOT NULL,
    frame_number INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'PENDING',
    attempt INTEGER NOT NULL DEFAULT 0,
    sha256 TEXT,
    artifact_id TEXT,
    storage_path TEXT,
    error_message TEXT,
    updated_at TEXT NOT NULL,
    UNIQUE(job_id, frame_number)
);

CREATE TABLE IF NOT EXISTS artifacts (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    job_id TEXT,
    shot_id TEXT,
    kind TEXT NOT NULL,
    filename TEXT NOT NULL,
    content_type TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    storage_path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS approvals (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    stage TEXT NOT NULL,
    approved INTEGER NOT NULL,
    reviewer TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT,
    job_id TEXT,
    event_type TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_shots_project ON shots(project_id, order_index);
CREATE INDEX IF NOT EXISTS idx_jobs_project_status ON render_jobs(project_id, status);
CREATE INDEX IF NOT EXISTS idx_frames_job_status ON render_frames(job_id, status);
CREATE INDEX IF NOT EXISTS idx_artifacts_project ON artifacts(project_id, kind);
CREATE INDEX IF NOT EXISTS idx_events_project ON events(project_id, id);
