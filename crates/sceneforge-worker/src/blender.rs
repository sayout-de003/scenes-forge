use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use sceneforge_core::SceneForgeError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlenderCapabilities {
    pub version: String,
    pub render_engines: Vec<String>,
    pub gpu_info: String,
}

/// Probe local Blender binary using constrained CLI flags.
pub async fn probe_blender(blender_bin: &str) -> Result<BlenderCapabilities, SceneForgeError> {
    let probe_py = "import bpy, json; engines=[p.identifier for p in bpy.context.scene.render.bl_rna.properties['engine'].enum_items]; print('SF_PROBE:' + json.dumps({'version': bpy.app.version_string, 'engines': engines}))";
    let out = Command::new(blender_bin)
        .args(["--background", "--factory-startup", "--python-expr", probe_py])
        .output()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("failed to launch blender '{blender_bin}': {e}")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(SceneForgeError::Worker(format!(
            "blender probe exited with {:?}: {stderr}",
            out.status.code()
        )));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix("SF_PROBE:"))
        .ok_or_else(|| SceneForgeError::Worker("missing SF_PROBE output from blender".into()))?;
    let val: serde_json::Value = serde_json::from_str(line)
        .map_err(|e| SceneForgeError::Worker(format!("invalid probe JSON: {e}")))?;

    let version = val["version"].as_str().unwrap_or("unknown").to_string();
    let render_engines = val["engines"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_else(|| vec!["BLENDER_EEVEE".to_string()]);

    let gpu_info = if cfg!(target_os = "macos") {
        "Apple Metal / Unified GPU".to_string()
    } else {
        "Host GPU / CPU".to_string()
    };

    Ok(BlenderCapabilities {
        version,
        render_engines,
        gpu_info,
    })
}

/// Execute the constrained `blender_adapter/scene_executor.py` inside an isolated environment.
pub async fn run_blender_adapter(
    blender_bin: &str,
    adapter_script: &Path,
    operations_json: &Path,
    config_json: &Path,
    work_dir: &Path,
    timeout: Duration,
) -> Result<String, SceneForgeError> {
    if !adapter_script.exists() {
        return Err(SceneForgeError::Worker(format!(
            "blender adapter script missing: {}",
            adapter_script.display()
        )));
    }

    let mut cmd = Command::new(blender_bin);
    cmd.current_dir(work_dir)
        .env_clear()
        .env(
            "PATH",
            std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin".into()),
        )
        .env("HOME", work_dir)
        .env("TMPDIR", work_dir)
        .args(["--background", "--factory-startup", "--python-exit-code", "1", "--python"])
        .arg(adapter_script)
        .arg("--")
        .arg("--operations")
        .arg(operations_json)
        .arg("--config")
        .arg(config_json)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let child = cmd
        .spawn()
        .map_err(|e| SceneForgeError::Worker(format!("spawn blender: {e}")))?;

    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| SceneForgeError::Worker("blender execution timed out".into()))?
        .map_err(|e| SceneForgeError::Worker(format!("wait blender: {e}")))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let combined = format!("{stdout}\n{stderr}");

    if !out.status.success() {
        return Err(SceneForgeError::Worker(format!(
            "blender exited with {:?}:\n{}",
            out.status.code(),
            combined.chars().rev().take(2000).collect::<String>().chars().rev().collect::<String>()
        )));
    }

    Ok(combined)
}
