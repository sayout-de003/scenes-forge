export interface ProjectRecord {
  id: string;
  title: string;
  creative_prompt: string;
  execution_mode: string;
  stage: string;
  status: string;
  scene_ir?: SceneIR | null;
  scene_ir_hash?: string | null;
  created_at: string;
  updated_at: string;
}

export interface SceneIR {
  schema_version: string;
  project_id: string;
  project: {
    title: string;
    fps: number;
    resolution: [number, number];
    duration_frames: number;
    render_profile: string;
    style: string;
    dimension: string;
  };
  characters: Array<{
    id: string;
    name: string;
    archetype: string;
    version: number;
    rig_type: string;
    default_expression: string;
    appearance: {
      outfit_style: string;
      primary_outfit_color: number[];
      accent_color: number[];
      accessories: string[];
    };
  }>;
  environments: Array<{
    id: string;
    name: string;
    category: string;
    preset: string;
    seed: number;
    vegetation_density: number;
  }>;
  shots: Array<{
    id: string;
    purpose: string;
    subject: string;
    duration_frames: number;
    environment: string;
    characters: string[];
    camera: {
      type: string;
      movement: string;
      focal_length_mm: number;
      aperture_fstop: number;
    };
    animation: Array<{
      character_id: string;
      action: string;
      expression?: string;
    }>;
    lighting: string | { preset: string };
    vfx: Array<{
      effect_type: string;
      intensity: number;
    }>;
  }>;
}

export interface ProductionStatus {
  project_id: string;
  title: string;
  stage: string;
  execution_mode: string;
  status: string;
  total_shots: number;
  render_jobs_total: number;
  render_jobs_completed: number;
  active_workers: number;
  pending_approvals: string[];
  latest_export_path?: string | null;
}

export interface WorkerRecord {
  id: string;
  name: string;
  status: string;
  cpu_info: string;
  ram_bytes: number;
  gpu_info: string;
  blender_version: string;
  render_engines: string[];
  current_workload: number;
  last_heartbeat_at: string;
}

export interface RenderJobRecord {
  id: string;
  project_id: string;
  shot_id: string;
  worker_id?: string | null;
  status: string;
  render_profile: string;
  frame_start: number;
  frame_end: number;
  completed_frames: number;
  failed_frames: number;
  error_message?: string | null;
  updated_at: string;
}

export interface ArtifactRecord {
  id: string;
  project_id: string;
  job_id?: string | null;
  shot_id?: string | null;
  kind: string;
  filename: string;
  content_type: string;
  sha256: string;
  storage_path: string;
  size_bytes: number;
  created_at: string;
}

export interface AssetRecord {
  id: string;
  name: string;
  kind: string;
  format: string;
  version: number;
  sha256: string;
  tags: string[];
  license: { spdx_id: string; commercial_use: boolean };
}

function authHeaders(token: string): Record<string, string> {
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (token.trim()) headers["Authorization"] = `Bearer ${token.trim()}`;
  return headers;
}

export async function apiFetch<T>(path: string, token: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: { ...authHeaders(token), ...(init?.headers || {}) },
  });
  if (!res.ok) {
    const text = await res.text();
    throw new Error(text || `HTTP ${res.status}`);
  }
  return res.json() as Promise<T>;
}

export interface QaFindingView {
  shot_id: string;
  issue: string;
  severity: string;
  details: string;
  suggested_operation?: unknown;
  inspected_frames: string[];
}
