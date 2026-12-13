import { useEffect, useState } from "react";
import {
  apiFetch,
  ArtifactRecord,
  AssetRecord,
  ProductionStatus,
  ProjectRecord,
  QaFindingView,
  RenderJobRecord,
  WorkerRecord,
} from "./api";

type NavTab =
  | "dashboard"
  | "projects"
  | "storyboard"
  | "characters"
  | "assets"
  | "environments"
  | "animation"
  | "scene_editor"
  | "cinematography"
  | "vfx"
  | "render_queue"
  | "final_videos"
  | "settings";

const NAV_ITEMS: Array<{ id: NavTab; label: string }> = [
  { id: "dashboard", label: "Dashboard" },
  { id: "projects", label: "Projects" },
  { id: "storyboard", label: "Storyboard" },
  { id: "characters", label: "Characters" },
  { id: "assets", label: "Asset Library" },
  { id: "environments", label: "Environments" },
  { id: "animation", label: "Animation" },
  { id: "scene_editor", label: "Scene Editor" },
  { id: "cinematography", label: "Cinematography" },
  { id: "vfx", label: "VFX" },
  { id: "render_queue", label: "Render Queue" },
  { id: "final_videos", label: "Final Videos" },
  { id: "settings", label: "Settings" },
];

export function App() {
  const [tab, setTab] = useState<NavTab>("dashboard");
  const [token, setToken] = useState<string>(() => localStorage.getItem("sf_token") || "");
  const [authFailed, setAuthFailed] = useState(false);
  const [keyDraft, setKeyDraft] = useState("");
  const withKey = (url: string) =>
    token ? `${url}${url.includes("?") ? "&" : "?"}access_token=${encodeURIComponent(token)}` : url;
  const [projects, setProjects] = useState<ProjectRecord[]>([]);
  const [selectedId, setSelectedId] = useState<string>("");
  const [workers, setWorkers] = useState<WorkerRecord[]>([]);
  const [jobs, setJobs] = useState<RenderJobRecord[]>([]);
  const [artifacts, setArtifacts] = useState<ArtifactRecord[]>([]);
  const [assets, setAssets] = useState<AssetRecord[]>([]);
  const [events, setEvents] = useState<string[]>([]);
  const [error, setError] = useState<string>("");
  const [notice, setNotice] = useState<string>("");

  // Form states
  const [promptInput, setPromptInput] = useState(
    "Create a stylized young warrior standing in an ancient forest. The camera slowly moves towards the warrior. The warrior looks towards the sky as magical glowing particles appear around them. A giant mythical creature emerges in the background."
  );
  const [titleInput, setTitleInput] = useState("Ancient Forest Awakening");
  const [durationInput, setDurationInput] = useState(15);
  const [profileInput, setProfileInput] = useState("preview");
  const [modeInput, setModeInput] = useState("autonomous");
  const [dimensionInput, setDimensionInput] = useState("mode3d");
  const [formatInput, setFormatInput] = useState("landscape");
  const [status, setStatus] = useState<ProductionStatus | null>(null);
  const [sceneIrDraft, setSceneIrDraft] = useState("");
  const [realismProfile, setRealismProfile] = useState("standard");
  const [qaFindings, setQaFindings] = useState<QaFindingView[]>([]);
  const [realismLog, setRealismLog] = useState<string[]>([]);
  const [busy, setBusy] = useState("");
  const [newCharName, setNewCharName] = useState("");
  const [newCharArch, setNewCharArch] = useState("warrior");

  const activeProject = projects.find((p) => p.id === selectedId) || projects[0] || null;

  async function refreshAll(targetProjectId?: string) {
    try {
      setError("");
      const [projs, wrks, jbs, asts] = await Promise.all([
        apiFetch<ProjectRecord[]>("/api/v1/projects", token),
        apiFetch<WorkerRecord[]>("/api/v1/workers", token),
        apiFetch<RenderJobRecord[]>("/api/v1/renders", token),
        apiFetch<AssetRecord[]>("/api/v1/assets/search", token, {
          method: "POST",
          body: JSON.stringify({}),
        }),
      ]);
      setProjects(projs);
      setWorkers(wrks);
      setJobs(jbs);
      setAssets(asts);

      const pid = targetProjectId || selectedId || projs[0]?.id || "";
      if (pid && !selectedId) setSelectedId(pid);
      if (pid) {
        const arts = await apiFetch<ArtifactRecord[]>(`/api/v1/projects/${pid}/artifacts`, token);
        setArtifacts(arts);
        const found = projs.find((p) => p.id === pid);
        if (found?.scene_ir) {
          setSceneIrDraft(JSON.stringify(found.scene_ir, null, 2));
        }
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (msg.includes("UNAUTHORIZED")) {
        setAuthFailed(true);
        return;
      }
      setError(msg);
    }
  }

  useEffect(() => {
    void refreshAll();
    const es = new EventSource(withKey("/api/v1/events"));
    const onEvent = (e: MessageEvent) => {
      setEvents((prev) => [`${e.type}: ${e.data}`, ...prev.slice(0, 29)]);
      void refreshAll();
    };
    for (const evt of [
      "render_job.queued",
      "render_job.assigned",
      "render_job.progress",
      "render_job.completed",
      "render_job.failed",
      "job.reassigned",
    ]) {
      es.addEventListener(evt, onEvent);
    }
    return () => es.close();
  }, [token]);

  useEffect(() => {
    if (activeProject?.id) {
      if (activeProject.scene_ir) {
        setSceneIrDraft(JSON.stringify(activeProject.scene_ir, null, 2));
      }
      apiFetch<ArtifactRecord[]>(`/api/v1/projects/${activeProject.id}/artifacts`, token)
        .then(setArtifacts)
        .catch(() => {});
      apiFetch<ProductionStatus>(`/api/v1/projects/${activeProject.id}/status`, token)
        .then(setStatus)
        .catch(() => setStatus(null));
    }
  }, [selectedId, projects]);

  async function handleApprove(stage: string, approved: boolean) {
    if (!activeProject) return;
    try {
      setError("");
      await apiFetch(`/api/v1/projects/${activeProject.id}/approve`, token, {
        method: "POST",
        body: JSON.stringify({ stage, approved, reviewer: "frontend-user", notes: "" }),
      });
      setNotice(`${approved ? "Approved" : "Requested revision for"} ${stage}`);
      await refreshAll(activeProject.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function runRealismAction(label: string, fn: () => Promise<string[]>) {
    if (!activeProject) return;
    try {
      setError("");
      setBusy(label);
      const lines = await fn();
      setRealismLog(lines);
      setNotice(`${label} finished`);
      await refreshAll(activeProject.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy("");
    }
  }

  const handleEnhanceRealism = () =>
    runRealismAction("Enhance realism", async () => {
      const r = await apiFetch<{ changes: string[]; warnings: string[] }>(
        `/api/v1/projects/${activeProject!.id}/enhance-realism`,
        token,
        { method: "POST", body: JSON.stringify({ render_profile: realismProfile }) }
      );
      return [...r.changes, ...r.warnings.map((w) => `⚠ ${w}`)];
    });

  const handlePrepareDialogue = () =>
    runRealismAction("Prepare dialogue", async () => {
      const r = await apiFetch<{ prepared_lines: string[]; warnings: string[] }>(
        `/api/v1/projects/${activeProject!.id}/dialogue/prepare`,
        token,
        { method: "POST", body: JSON.stringify({}) }
      );
      return [...r.prepared_lines.map((l) => `voiced ${l}`), ...r.warnings.map((w) => `⚠ ${w}`)];
    });

  const handleSetFormat = (fmt: string) =>
    runRealismAction("Change format", async () => {
      await apiFetch(`/api/v1/projects/${activeProject!.id}/video-format`, token, {
        method: "POST",
        body: JSON.stringify({ video_format: fmt }),
      });
      return [`format set to ${fmt === "portrait" ? "9:16 vertical (1080×1920)" : "16:9 landscape (1920×1080)"}; re-render to apply`];
    });

  const handleInspect = () =>
    runRealismAction("Inspect renders", async () => {
      const f = await apiFetch<QaFindingView[]>(`/api/v1/projects/${activeProject!.id}/inspect`, token);
      setQaFindings(f);
      return [`${f.length} findings`];
    });

  async function handleContinue() {
    if (!activeProject) return;
    try {
      setError("");
      const res = await apiFetch<{ stage_notes: string }>(
        `/api/v1/projects/${activeProject.id}/continue`,
        token,
        { method: "POST" }
      );
      setNotice(res.stage_notes);
      await refreshAll(activeProject.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleCreateProject(autoRender: boolean) {
    try {
      setError("");
      setNotice("Creating production...");
      const res = await apiFetch<{ project: ProjectRecord }>("/api/v1/projects", token, {
        method: "POST",
        body: JSON.stringify({
          title: titleInput,
          creative_prompt: promptInput,
          duration_seconds: durationInput,
          render_profile: profileInput,
          execution_mode: modeInput,
          dimension: dimensionInput,
          video_format: formatInput,
          auto_submit_render: autoRender,
        }),
      });
      setSelectedId(res.project.id);
      setNotice(`Created project ${res.project.title} (${res.project.id})`);
      await refreshAll(res.project.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setNotice("");
    }
  }

  async function handleRenderProject(shotId?: string) {
    if (!activeProject) return;
    try {
      setError("");
      await apiFetch("/api/v1/renders", token, {
        method: "POST",
        body: JSON.stringify({ project_id: activeProject.id, shot_id: shotId }),
      });
      setNotice(shotId ? `Queued render for ${shotId}` : "Queued all shots for rendering");
      await refreshAll(activeProject.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleExportVideo() {
    if (!activeProject) return;
    try {
      setError("");
      setNotice("Assembling final MP4 via FFmpeg...");
      await apiFetch("/api/v1/exports", token, {
        method: "POST",
        body: JSON.stringify({ project_id: activeProject.id, format: "mp4" }),
      });
      setNotice("Final MP4 assembled!");
      await refreshAll(activeProject.id);
      setTab("final_videos");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setNotice("");
    }
  }

  async function handleSaveSceneIr() {
    if (!activeProject) return;
    try {
      setError("");
      const parsed = JSON.parse(sceneIrDraft);
      await apiFetch(`/api/v1/projects/${activeProject.id}/revise`, token, {
        method: "POST",
        body: JSON.stringify({ scene_ir: parsed, auto_dispatch_invalidated: false }),
      });
      setNotice("SceneIR revised & incrementally compiled.");
      await refreshAll(activeProject.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleCreateCharacter() {
    if (!newCharName.trim()) return;
    try {
      const id = newCharName.toLowerCase().replace(/[^a-z0-9]+/g, "_");
      await apiFetch("/api/v1/characters", token, {
        method: "POST",
        body: JSON.stringify({
          project_id: activeProject?.id,
          id,
          name: newCharName,
          archetype: newCharArch,
        }),
      });
      setNewCharName("");
      setNotice(`Created character ${id}`);
      await refreshAll(activeProject?.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  const projectJobs = activeProject
    ? jobs.filter((j) => j.project_id === activeProject.id)
    : jobs;
  const frameArtifacts = artifacts.filter((a) => a.kind === "render_frame");
  const videoArtifacts = artifacts.filter((a) => a.kind === "final_video");
  const blendArtifacts = artifacts.filter((a) => a.kind === "blend_project");

  if (authFailed) {
    return (
      <div style={{ display: "grid", placeItems: "center", minHeight: "100vh" }}>
        <div className="card" style={{ width: 420 }}>
          <h2>SceneForge access key</h2>
          <p className="muted">
            This studio is private. Enter the access key (SCENEFORGE_API_TOKEN) shown when the server was deployed.
            It is stored only in this browser.
          </p>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const k = keyDraft.trim();
              localStorage.setItem("sf_token", k);
              setToken(k);
              setAuthFailed(false);
              setError("");
            }}
          >
            <input
              type="password"
              autoFocus
              value={keyDraft}
              onChange={(e) => setKeyDraft(e.target.value)}
              placeholder="sf_..."
              style={{ width: "100%", marginBottom: 10 }}
            />
            <button className="btn" type="submit" disabled={!keyDraft.trim()}>
              Unlock studio
            </button>
          </form>
        </div>
      </div>
    );
  }

  return (
    <div className="layout">
      <aside className="sidebar">
        <div className="brand">
          SCENEFORGE <span>Rust Production Engine v2.0</span>
        </div>
        {NAV_ITEMS.map((item) => (
          <button
            key={item.id}
            className={`nav-btn ${tab === item.id ? "active" : ""}`}
            onClick={() => setTab(item.id)}
          >
            {item.label}
          </button>
        ))}
      </aside>

      <main className="main">
        <div className="header-bar">
          <div>
            <h1>{NAV_ITEMS.find((n) => n.id === tab)?.label}</h1>
            <div className="muted">
              Active Project:{" "}
              {activeProject ? `${activeProject.title} (${activeProject.stage})` : "None selected"}
            </div>
          </div>
          <div className="row-actions">
            {projects.length > 0 && (
              <select
                style={{ width: 220 }}
                value={activeProject?.id || ""}
                onChange={(e) => setSelectedId(e.target.value)}
              >
                {projects.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.title}
                  </option>
                ))}
              </select>
            )}
            <button className="btn secondary" onClick={() => refreshAll(activeProject?.id)}>
              Refresh
            </button>
          </div>
        </div>

        {error && (
          <div className="card" style={{ borderColor: "var(--err)", marginBottom: 14 }}>
            <strong style={{ color: "var(--err)" }}>Error:</strong> {error}
          </div>
        )}
        {notice && (
          <div className="card" style={{ borderColor: "var(--accent)", marginBottom: 14 }}>
            {notice}
          </div>
        )}

        {tab === "dashboard" && (
          <>
            <div className="grid">
              <div className="card">
                <div className="muted">Projects</div>
                <div className="stat-value">{projects.length}</div>
              </div>
              <div className="card">
                <div className="muted">Online Workers</div>
                <div className="stat-value">
                  {workers.filter((w) => w.status === "online").length}
                </div>
              </div>
              <div className="card">
                <div className="muted">Render Jobs Completed</div>
                <div className="stat-value">
                  {jobs.filter((j) => j.status === "COMPLETED").length} / {jobs.length}
                </div>
              </div>
              <div className="card">
                <div className="muted">Rendered Frames</div>
                <div className="stat-value">{frameArtifacts.length}</div>
              </div>
            </div>

            <div className="card" style={{ marginBottom: 18 }}>
              <h2>New Production (One-Prompt Scaffold)</h2>
              <div className="form-row">
                <label className="muted">Title</label>
                <input value={titleInput} onChange={(e) => setTitleInput(e.target.value)} />
              </div>
              <div className="form-row">
                <label className="muted">Creative Instruction</label>
                <textarea
                  rows={3}
                  value={promptInput}
                  onChange={(e) => setPromptInput(e.target.value)}
                />
              </div>
              <div className="grid">
                <div className="form-row">
                  <label className="muted">Duration (seconds)</label>
                  <input
                    type="number"
                    min={4}
                    max={300}
                    value={durationInput}
                    onChange={(e) => setDurationInput(Number(e.target.value))}
                  />
                </div>
                <div className="form-row">
                  <label className="muted">Render Profile</label>
                  <select value={profileInput} onChange={(e) => setProfileInput(e.target.value)}>
                    <option value="fast_cpu">Fast CPU (480p, 1 min ≈ 20-25 min on CPU)</option>
                    <option value="draft">Draft (16 samples)</option>
                    <option value="preview">Preview (64 samples)</option>
                    <option value="standard">Standard (256 samples, Cycles)</option>
                    <option value="cinematic">Cinematic (1024 samples, Cycles)</option>
                  </select>
                </div>
                <div className="form-row">
                  <label className="muted">Execution Mode</label>
                  <select value={modeInput} onChange={(e) => setModeInput(e.target.value)}>
                    <option value="autonomous">Autonomous</option>
                    <option value="supervised">Supervised (approve each major stage)</option>
                    <option value="review_first">Review-first (approve before final render)</option>
                  </select>
                </div>
                <div className="form-row">
                  <label className="muted">Production Type</label>
                  <select value={dimensionInput} onChange={(e) => setDimensionInput(e.target.value)}>
                    <option value="mode3d">3D</option>
                    <option value="mode2d">2D (cutout)</option>
                    <option value="hybrid">2D/3D hybrid</option>
                  </select>
                </div>
                <div className="form-row">
                  <label className="muted">Video Format</label>
                  <select value={formatInput} onChange={(e) => setFormatInput(e.target.value)}>
                    <option value="landscape">YouTube landscape 16:9 (1920×1080)</option>
                    <option value="portrait">YouTube Shorts vertical 9:16 (1080×1920)</option>
                  </select>
                </div>
              </div>
              <div className="row-actions">
                <button className="btn" onClick={() => handleCreateProject(false)}>
                  Create & Compile SceneIR
                </button>
                <button className="btn secondary" onClick={() => handleCreateProject(true)}>
                  Create & Queue Worker Render
                </button>
              </div>
            </div>

            <div className="card">
              <h2>Live Server Events (SSE)</h2>
              {events.length === 0 ? (
                <div className="muted">Waiting for live scheduler/worker events...</div>
              ) : (
                events.map((ev, i) => (
                  <div key={i} className="muted" style={{ padding: "4px 0" }}>
                    {ev}
                  </div>
                ))
              )}
            </div>
          </>
        )}

        {tab === "projects" && activeProject && status && (
          <div className="card" style={{ marginBottom: 18 }}>
            <h2>{status.title}</h2>
            <div className="muted">
              Mode: {status.execution_mode} · Stage: {status.stage} · Status: {status.status} ·
              Renders: {status.render_jobs_completed}/{status.render_jobs_total}
            </div>
            {status.pending_approvals.length === 0 ? (
              <div className="muted" style={{ marginTop: 8 }}>No approvals pending.</div>
            ) : (
              <div style={{ marginTop: 8 }}>
                <div className="muted">Pending approvals:</div>
                {status.pending_approvals.map((stage) => (
                  <div key={stage} className="row-actions" style={{ marginTop: 6 }}>
                    <span className="badge">{stage}</span>
                    <button className="btn" onClick={() => handleApprove(stage, true)}>
                      Approve
                    </button>
                    <button className="btn secondary" onClick={() => handleApprove(stage, false)}>
                      Request revision
                    </button>
                  </div>
                ))}
              </div>
            )}
            <div className="row-actions" style={{ marginTop: 10 }}>
              <button className="btn" onClick={handleContinue}>
                Continue Production
              </button>
            </div>

            <div className="row-actions" style={{ marginTop: 10 }}>
              <span className="muted">
                Format:{" "}
                {activeProject.scene_ir &&
                activeProject.scene_ir.project.resolution[1] > activeProject.scene_ir.project.resolution[0]
                  ? "Shorts 9:16"
                  : "Landscape 16:9"}
              </span>
              <button className="btn secondary" disabled={!!busy} onClick={() => handleSetFormat("landscape")}>
                Make 16:9
              </button>
              <button className="btn secondary" disabled={!!busy} onClick={() => handleSetFormat("portrait")}>
                Make 9:16 Shorts
              </button>
            </div>

            <h3 style={{ marginTop: 18 }}>Realism &amp; QA</h3>
            <div className="row-actions" style={{ marginTop: 6, flexWrap: "wrap" }}>
              <select value={realismProfile} onChange={(e) => setRealismProfile(e.target.value)}>
                <option value="fast_cpu">Fast CPU (480p, ~1 min video in 20-25 min)</option>
                <option value="preview">Preview (Eevee)</option>
                <option value="standard">Standard (Cycles path tracing)</option>
                <option value="cinematic">Cinematic (Cycles 1024 spp, 4K HDRI)</option>
              </select>
              <button className="btn" disabled={!!busy} onClick={handleEnhanceRealism}>
                {busy === "Enhance realism" ? "Importing assets..." : "Enhance realism (HDRI · PBR · scans)"}
              </button>
              <button className="btn secondary" disabled={!!busy} onClick={handlePrepareDialogue}>
                {busy === "Prepare dialogue" ? "Synthesizing..." : "Voice + lip-sync dialogue"}
              </button>
              <button className="btn secondary" disabled={!!busy} onClick={handleInspect}>
                Inspect renders
              </button>
            </div>
            {realismLog.length > 0 && (
              <ul className="muted" style={{ marginTop: 8 }}>
                {realismLog.map((l, i) => (
                  <li key={i}>{l}</li>
                ))}
              </ul>
            )}
            {qaFindings.length > 0 && (
              <table style={{ marginTop: 8 }}>
                <thead>
                  <tr>
                    <th>Shot</th>
                    <th>Issue</th>
                    <th>Severity</th>
                    <th>Details</th>
                  </tr>
                </thead>
                <tbody>
                  {qaFindings.map((f, i) => (
                    <tr key={i}>
                      <td>{f.shot_id}</td>
                      <td>{f.issue}</td>
                      <td>
                        <span className="badge">{f.severity}</span>
                      </td>
                      <td>{f.details}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        )}

        {tab === "projects" && (
          <div className="card">
            <h2>All Productions</h2>
            <table>
              <thead>
                <tr>
                  <th>Title</th>
                  <th>Stage</th>
                  <th>Status</th>
                  <th>Shots</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {projects.map((p) => (
                  <tr key={p.id}>
                    <td>
                      <strong>{p.title}</strong>
                      <div className="muted">{p.id}</div>
                    </td>
                    <td>{p.stage}</td>
                    <td>
                      <span className="badge">{p.status}</span>
                    </td>
                    <td>{p.scene_ir?.shots.length ?? 0}</td>
                    <td className="row-actions">
                      <button
                        className="btn secondary"
                        onClick={() => {
                          setSelectedId(p.id);
                          setTab("storyboard");
                        }}
                      >
                        Inspect
                      </button>
                      <button className="btn" onClick={() => handleRenderProject()}>
                        Queue All Shots
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {tab === "storyboard" && (
          <div className="card">
            <div className="header-bar">
              <h2>Storyboard & Shots</h2>
              <div className="row-actions">
                <button className="btn" onClick={() => handleRenderProject()}>
                  Render All Shots
                </button>
                <button className="btn secondary" onClick={handleExportVideo}>
                  Assemble Final MP4
                </button>
              </div>
            </div>
            {!activeProject?.scene_ir ? (
              <div className="muted">Select a project with compiled SceneIR.</div>
            ) : (
              <table>
                <thead>
                  <tr>
                    <th>Shot</th>
                    <th>Purpose</th>
                    <th>Frames</th>
                    <th>Camera</th>
                    <th>Lighting</th>
                    <th>Action</th>
                  </tr>
                </thead>
                <tbody>
                  {activeProject.scene_ir.shots.map((s) => (
                    <tr key={s.id}>
                      <td><strong>{s.id}</strong></td>
                      <td>{s.purpose || s.subject}</td>
                      <td>{s.duration_frames}</td>
                      <td>
                        {s.camera.type} / {s.camera.movement} ({s.camera.focal_length_mm}mm)
                      </td>
                      <td>
                        {typeof s.lighting === "string" ? s.lighting : s.lighting.preset}
                      </td>
                      <td>
                        <button className="btn secondary" onClick={() => handleRenderProject(s.id)}>
                          Render Shot
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        )}

        {tab === "characters" && (
          <>
            <div className="card" style={{ marginBottom: 16 }}>
              <h2>Create Procedural Character</h2>
              <div className="grid">
                <input
                  placeholder="Character Name (e.g. Warrior Arjuna)"
                  value={newCharName}
                  onChange={(e) => setNewCharName(e.target.value)}
                />
                <select value={newCharArch} onChange={(e) => setNewCharArch(e.target.value)}>
                  <option value="warrior">Stylized Warrior</option>
                  <option value="mythological">Mythological</option>
                  <option value="mythical_creature">Mythical Creature</option>
                  <option value="humanoid">Humanoid</option>
                </select>
                <button className="btn" onClick={handleCreateCharacter}>
                  Generate Character
                </button>
              </div>
            </div>
            <div className="card">
              <h2>Project Characters</h2>
              <table>
                <thead>
                  <tr>
                    <th>ID</th>
                    <th>Name</th>
                    <th>Archetype</th>
                    <th>Rig</th>
                    <th>Expression</th>
                    <th>Version</th>
                  </tr>
                </thead>
                <tbody>
                  {(activeProject?.scene_ir?.characters || []).map((c) => (
                    <tr key={c.id}>
                      <td>{c.id}</td>
                      <td>{c.name}</td>
                      <td>{c.archetype}</td>
                      <td>{c.rig_type}</td>
                      <td>{c.default_expression}</td>
                      <td>v{c.version}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}

        {tab === "assets" && (
          <div className="card">
            <h2>Content-Addressed Asset Registry</h2>
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Kind</th>
                  <th>Format</th>
                  <th>Version</th>
                  <th>License</th>
                  <th>SHA-256</th>
                </tr>
              </thead>
              <tbody>
                {assets.map((a) => (
                  <tr key={a.id}>
                    <td>{a.name}</td>
                    <td>{a.kind}</td>
                    <td>{a.format}</td>
                    <td>v{a.version}</td>
                    <td>{a.license.spdx_id}</td>
                    <td className="muted">{a.sha256.slice(0, 12)}...</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {tab === "environments" && (
          <div className="card">
            <h2>Environments</h2>
            {(activeProject?.scene_ir?.environments || []).map((e) => (
              <div key={e.id} className="card" style={{ marginBottom: 10 }}>
                <strong>{e.name}</strong> ({e.id}) — {e.category} / {e.preset} · seed {e.seed} ·
                density {e.vegetation_density}
              </div>
            ))}
          </div>
        )}

        {tab === "animation" && (
          <div className="card">
            <h2>Shot Animation Sequences</h2>
            {(activeProject?.scene_ir?.shots || []).map((s) => (
              <div key={s.id} style={{ marginBottom: 12 }}>
                <strong>{s.id}</strong>
                {s.animation.map((a, idx) => (
                  <div key={idx} className="muted">
                    {a.character_id}: {a.action} (expression: {a.expression || "neutral"})
                  </div>
                ))}
              </div>
            ))}
          </div>
        )}

        {tab === "scene_editor" && (
          <div className="card">
            <div className="header-bar">
              <h2>SceneIR JSON Editor (Deterministic Compilation)</h2>
              <button className="btn" onClick={handleSaveSceneIr}>
                Save & Recompile Incremental
              </button>
            </div>
            <textarea
              className="mono"
              rows={24}
              value={sceneIrDraft}
              onChange={(e) => setSceneIrDraft(e.target.value)}
            />
          </div>
        )}

        {tab === "cinematography" && (
          <div className="card">
            <h2>Cinematography Plan</h2>
            <table>
              <thead>
                <tr>
                  <th>Shot</th>
                  <th>Framing</th>
                  <th>Movement</th>
                  <th>Lens</th>
                  <th>Aperture</th>
                </tr>
              </thead>
              <tbody>
                {(activeProject?.scene_ir?.shots || []).map((s) => (
                  <tr key={s.id}>
                    <td>{s.id}</td>
                    <td>{s.camera.type}</td>
                    <td>{s.camera.movement}</td>
                    <td>{s.camera.focal_length_mm}mm</td>
                    <td>f/{s.camera.aperture_fstop}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {tab === "vfx" && (
          <div className="card">
            <h2>Parameterized VFX Layers</h2>
            {(activeProject?.scene_ir?.shots || []).map((s) => (
              <div key={s.id} style={{ marginBottom: 10 }}>
                <strong>{s.id}</strong>:{" "}
                {s.vfx.length === 0
                  ? "None"
                  : s.vfx.map((v) => `${v.effect_type} (x${v.intensity})`).join(", ")}
              </div>
            ))}
          </div>
        )}

        {tab === "render_queue" && (
          <>
            <div className="card" style={{ marginBottom: 16 }}>
              <h2>Connected Render Workers</h2>
              {workers.length === 0 ? (
                <div className="muted">
                  No workers registered yet. Run <code>sceneforge-worker</code> on your laptop.
                </div>
              ) : (
                <table>
                  <thead>
                    <tr>
                      <th>Name</th>
                      <th>Status</th>
                      <th>Blender</th>
                      <th>CPU / GPU</th>
                      <th>Workload</th>
                    </tr>
                  </thead>
                  <tbody>
                    {workers.map((w) => (
                      <tr key={w.id}>
                        <td>{w.name}</td>
                        <td>
                          <span className={`badge ${w.status === "online" ? "ok" : "err"}`}>
                            {w.status}
                          </span>
                        </td>
                        <td>{w.blender_version}</td>
                        <td>
                          {w.cpu_info} · {w.gpu_info}
                        </td>
                        <td>{w.current_workload}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <div className="header-bar">
                <h2>Render Jobs (Actual Worker Progress)</h2>
                <button className="btn" onClick={handleExportVideo}>
                  Assemble Final MP4
                </button>
              </div>
              <table>
                <thead>
                  <tr>
                    <th>Shot</th>
                    <th>Status</th>
                    <th>Frames</th>
                    <th>Worker</th>
                    <th>Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {projectJobs.map((j) => {
                    const total = j.frame_end - j.frame_start + 1;
                    return (
                      <tr key={j.id}>
                        <td>{j.shot_id}</td>
                        <td>
                          <span
                            className={`badge ${
                              j.status === "COMPLETED"
                                ? "ok"
                                : j.status === "FAILED"
                                ? "err"
                                : "warn"
                            }`}
                          >
                            {j.status}
                          </span>
                        </td>
                        <td>
                          {j.completed_frames} / {total} (failed: {j.failed_frames})
                        </td>
                        <td className="muted">{j.worker_id || "unassigned"}</td>
                        <td className="row-actions">
                          <button
                            className="btn secondary"
                            onClick={async () => {
                              await apiFetch(`/api/v1/renders/${j.id}/retry`, token, {
                                method: "POST",
                              });
                              await refreshAll(activeProject?.id);
                            }}
                          >
                            Retry Failed Frames
                          </button>
                          <button
                            className="btn danger"
                            onClick={async () => {
                              await apiFetch(`/api/v1/renders/${j.id}/cancel`, token, {
                                method: "POST",
                              });
                              await refreshAll(activeProject?.id);
                            }}
                          >
                            Cancel
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            <div className="card">
              <h2>Rendered Frame Previews ({frameArtifacts.length})</h2>
              <div className="frame-grid">
                {frameArtifacts.slice(0, 24).map((f) => (
                  <div key={f.id} className="frame-tile">
                    <img src={withKey(`/api/v1/artifacts/${f.id}/download`)} alt={f.filename} />
                    <div className="meta">
                      {f.shot_id} · {f.filename}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </>
        )}

        {tab === "final_videos" && (
          <div className="card">
            <h2>Final Videos & Editable .blend Exports</h2>
            {videoArtifacts.length === 0 ? (
              <div className="muted">
                No final video exported yet. Complete shot renders and click "Assemble Final MP4".
              </div>
            ) : (
              videoArtifacts.map((v) => (
                <div key={v.id} style={{ marginBottom: 20 }}>
                  <video
                    controls
                    style={{ width: "100%", maxWidth: 860, borderRadius: 8 }}
                    src={withKey(`/api/v1/exports/${v.id}/download`)}
                  />
                  <div className="row-actions" style={{ marginTop: 10 }}>
                    <a
                      className="btn"
                      href={withKey(`/api/v1/exports/${v.id}/download`)}
                      download={v.filename}
                    >
                      Download {v.filename}
                    </a>
                    {blendArtifacts.map((b) => (
                      <a
                        key={b.id}
                        className="btn secondary"
                        href={withKey(`/api/v1/artifacts/${b.id}/download`)}
                        download={b.filename}
                      >
                        Download {b.filename}
                      </a>
                    ))}
                  </div>
                </div>
              ))
            )}
          </div>
        )}

        {tab === "settings" && (
          <div className="card">
            <h2>Controller & API Authentication</h2>
            <div className="form-row">
              <label className="muted">Bearer API Token (optional in local dev)</label>
              <input
                type="password"
                value={token}
                onChange={(e) => {
                  setToken(e.target.value);
                  localStorage.setItem("sf_token", e.target.value);
                }}
                placeholder="SCENEFORGE_API_TOKEN"
              />
            </div>
            <div className="muted">
              Supported AI Controllers: Claude Code (.mcp.json) &amp; Google Antigravity (MCP Streamable HTTP at <code>/mcp</code> or stdio binary <code>sceneforge-mcp</code>).
            </div>
          </div>
        )}
      </main>
    </div>
  );
}
