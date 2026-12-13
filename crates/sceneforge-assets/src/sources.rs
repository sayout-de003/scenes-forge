//! External professional asset sources.
//!
//! * Poly Haven (<https://polyhaven.com>): CC0 HDRIs, PBR texture sets and
//!   photoscanned models, fetched through its public API and stored as
//!   verified bundles with provenance.
//! * Licensed URL / local imports for rigged characters, motion clips and
//!   models from any source (Mixamo, Character Creator, MetaHuman exports,
//!   Sketchfab, Quaternius, in-house artists). A licence declaration is
//!   mandatory (PRD 25).

use std::collections::BTreeMap;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use sceneforge_core::{
    assets::{AssetKind, AssetLicense, AssetRecord},
    SceneForgeError,
};
use sceneforge_storage::{sha256_bytes, Database, StorageLayout};

use crate::bundles::{http_client, is_model_file, BundleWriter};

const POLYHAVEN_API: &str = "https://api.polyhaven.com";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PolyHavenType {
    Hdris,
    Textures,
    Models,
}

impl PolyHavenType {
    fn api(&self) -> &'static str {
        match self {
            Self::Hdris => "hdris",
            Self::Textures => "textures",
            Self::Models => "models",
        }
    }
    fn kind(&self) -> AssetKind {
        match self {
            Self::Hdris => AssetKind::Hdri,
            Self::Textures => AssetKind::Texture,
            Self::Models => AssetKind::Model,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PolyHavenHit {
    pub id: String,
    pub name: String,
    pub asset_type: PolyHavenType,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    pub score: u32,
}

fn str_list(v: Option<&serde_json::Value>) -> Vec<String> {
    match v {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_lowercase)).collect(),
        Some(serde_json::Value::String(s)) => s.split('/').map(|x| x.trim().to_lowercase()).collect(),
        _ => vec![],
    }
}

/// Search Poly Haven, ranking deterministically by keyword relevance then id.
pub async fn polyhaven_search(
    asset_type: PolyHavenType,
    query: &str,
    limit: usize,
) -> Result<Vec<PolyHavenHit>, SceneForgeError> {
    let client = http_client()?;
    let url = format!("{POLYHAVEN_API}/assets?t={}", asset_type.api());
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| SceneForgeError::Asset(format!("poly haven search: {e}")))?;
    if !resp.status().is_success() {
        return Err(SceneForgeError::Asset(format!("poly haven search HTTP {}", resp.status())));
    }
    let all: BTreeMap<String, serde_json::Value> = resp
        .json()
        .await
        .map_err(|e| SceneForgeError::Asset(format!("poly haven search decode: {e}")))?;

    let terms: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 1)
        .map(String::from)
        .collect();

    let mut hits: Vec<PolyHavenHit> = all
        .into_iter()
        .map(|(id, info)| {
            let name = info.get("name").and_then(|v| v.as_str()).unwrap_or(&id).to_string();
            let mut categories = str_list(info.get("categories"));
            categories.extend(str_list(info.get("category")));
            let tags = str_list(info.get("tags"));
            let hay_name = format!("{} {}", id.to_lowercase(), name.to_lowercase());
            let mut score = 0;
            for t in &terms {
                if hay_name.contains(t.as_str()) {
                    score += 5;
                }
                if tags.iter().any(|x| x.contains(t.as_str())) {
                    score += 3;
                }
                if categories.iter().any(|x| x.contains(t.as_str())) {
                    score += 2;
                }
            }
            PolyHavenHit { id, name, asset_type, categories, tags, score }
        })
        .filter(|h| terms.is_empty() || h.score > 0)
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    hits.truncate(limit.clamp(1, 100));
    Ok(hits)
}

fn file_url(v: &serde_json::Value) -> Option<String> {
    v.get("url").and_then(|u| u.as_str()).map(String::from)
}

fn pick_res<'a>(map: &'a serde_json::Value, wanted: &str) -> Option<&'a serde_json::Value> {
    let order = ["1k", "2k", "4k", "8k"];
    if let Some(v) = map.get(wanted) {
        return Some(v);
    }
    // nearest available resolution at or below the request, else smallest
    let wi = order.iter().position(|r| *r == wanted).unwrap_or(1);
    order[..=wi]
        .iter()
        .rev()
        .chain(order[wi + 1..].iter())
        .find_map(|r| map.get(*r))
}

/// Download a Poly Haven asset at `resolution` (1k/2k/4k/8k) into a bundle.
pub async fn polyhaven_import(
    db: &Database,
    storage: &StorageLayout,
    asset_type: PolyHavenType,
    id: &str,
    resolution: &str,
) -> Result<AssetRecord, SceneForgeError> {
    let id = sceneforge_storage::filesystem::sanitize_segment(id)?;
    let res = match resolution {
        "1k" | "2k" | "4k" | "8k" => resolution,
        _ => "2k",
    };
    let asset_id = format!("ph_{}_{}", id, res);
    if let Some(existing) = db.get_asset(&asset_id).await? {
        return Ok(existing);
    }

    let client = http_client()?;
    let info: serde_json::Value = client
        .get(format!("{POLYHAVEN_API}/info/{id}"))
        .send()
        .await
        .map_err(|e| SceneForgeError::Asset(format!("poly haven info: {e}")))?
        .json()
        .await
        .map_err(|e| SceneForgeError::Asset(format!("poly haven info decode: {e}")))?;
    let files: serde_json::Value = client
        .get(format!("{POLYHAVEN_API}/files/{id}"))
        .send()
        .await
        .map_err(|e| SceneForgeError::Asset(format!("poly haven files: {e}")))?
        .json()
        .await
        .map_err(|e| SceneForgeError::Asset(format!("poly haven files decode: {e}")))?;

    let mut bundle = BundleWriter::new(storage, &asset_id).await?;
    match asset_type {
        PolyHavenType::Hdris => {
            let r = files
                .get("hdri")
                .and_then(|h| pick_res(h, res))
                .ok_or_else(|| SceneForgeError::Asset(format!("{id}: no HDRI files")))?;
            let (url, ext) = match (r.get("hdr").and_then(file_url), r.get("exr").and_then(file_url)) {
                (Some(u), _) => (u, "hdr"),
                (None, Some(u)) => (u, "exr"),
                _ => return Err(SceneForgeError::Asset(format!("{id}: no hdr/exr file"))),
            };
            let entry = format!("{id}_{res}.{ext}");
            bundle.download(&client, &url, &entry).await?;
            bundle.manifest.entry = Some(entry.clone());
            bundle.manifest.roles.insert("environment".into(), entry);
        }
        PolyHavenType::Textures => {
            let maps = [
                ("Diffuse", "diffuse"),
                ("Rough", "roughness"),
                ("nor_gl", "normal"),
                ("Displacement", "displacement"),
                ("AO", "ao"),
            ];
            for (key, role) in maps {
                let Some(r) = files.get(key).and_then(|m| pick_res(m, res)) else { continue };
                let (url, ext) = match (r.get("jpg").and_then(file_url), r.get("png").and_then(file_url)) {
                    (Some(u), _) => (u, "jpg"),
                    (None, Some(u)) => (u, "png"),
                    _ => continue,
                };
                let rel = format!("{id}_{role}_{res}.{ext}");
                bundle.download(&client, &url, &rel).await?;
                bundle.manifest.roles.insert(role.into(), rel);
            }
            if !bundle.manifest.roles.contains_key("diffuse") {
                return Err(SceneForgeError::Asset(format!("{id}: texture set has no diffuse map")));
            }
        }
        PolyHavenType::Models => {
            let g = files
                .get("gltf")
                .and_then(|m| pick_res(m, res))
                .and_then(|r| r.get("gltf"))
                .ok_or_else(|| SceneForgeError::Asset(format!("{id}: no glTF model")))?;
            let url = file_url(g).ok_or_else(|| SceneForgeError::Asset(format!("{id}: glTF url missing")))?;
            let entry = url.rsplit('/').next().unwrap_or("model.gltf").to_string();
            bundle.download(&client, &url, &entry).await?;
            if let Some(includes) = g.get("include").and_then(|i| i.as_object()) {
                for (rel, meta) in includes {
                    if let Some(u) = file_url(meta) {
                        bundle.download(&client, &u, rel).await?;
                    }
                }
            }
            bundle.manifest.entry = Some(entry);
        }
    }

    let name = info.get("name").and_then(|v| v.as_str()).unwrap_or(&id).to_string();
    let mut tags = str_list(info.get("tags"));
    tags.extend(str_list(info.get("categories")));
    tags.push("polyhaven".into());
    tags.push(res.to_string());
    let authors = info
        .get("authors")
        .and_then(|a| a.as_object())
        .map(|a| a.keys().cloned().collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    let license = AssetLicense {
        spdx_id: "CC0-1.0".into(),
        commercial_use: true,
        redistribution_allowed: true,
        attribution: (!authors.is_empty()).then(|| format!("Poly Haven — {authors}")),
        source_url: Some(format!("https://polyhaven.com/a/{id}")),
        provenance_note: format!("Downloaded from the Poly Haven public API ({res})"),
    };
    bundle
        .register(
            db,
            &name,
            asset_type.kind(),
            tags,
            license,
            serde_json::json!({ "source": "polyhaven", "polyhaven_id": id, "resolution": res }),
        )
        .await
}

/// Licence declaration required for every external import.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImportLicense {
    /// SPDX id or licence name, e.g. CC0-1.0, CC-BY-4.0, "Mixamo (Adobe) EULA", "Proprietary-owned".
    pub spdx_id: String,
    pub commercial_use: bool,
    #[serde(default)]
    pub redistribution_allowed: bool,
    #[serde(default)]
    pub attribution: Option<String>,
}

fn to_license(l: ImportLicense, source: Option<String>, note: String) -> AssetLicense {
    AssetLicense {
        spdx_id: l.spdx_id,
        commercial_use: l.commercial_use,
        redistribution_allowed: l.redistribution_allowed,
        attribution: l.attribution,
        source_url: source,
        provenance_note: note,
    }
}

const ALLOWED_EXT: &[&str] = &[
    "glb", "gltf", "fbx", "blend", "obj", "usd", "usdz", "usdc", "hdr", "exr", "png", "jpg", "jpeg", "wav", "mp3",
    "ogg", "flac", "svg",
];

fn ext_of(name: &str) -> Result<String, SceneForgeError> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    if !ALLOWED_EXT.contains(&ext.as_str()) {
        return Err(SceneForgeError::Validation(format!(
            "unsupported asset file type '.{ext}' (allowed: {})",
            ALLOWED_EXT.join(", ")
        )));
    }
    Ok(ext)
}

/// Download one or more files from URLs into a new licensed bundle.
/// The first model file (or first file) becomes the bundle entry.
pub async fn import_from_urls(
    db: &Database,
    storage: &StorageLayout,
    name: &str,
    kind: AssetKind,
    urls: &[String],
    license: ImportLicense,
    tags: Vec<String>,
) -> Result<AssetRecord, SceneForgeError> {
    if urls.is_empty() {
        return Err(SceneForgeError::Validation("at least one URL is required".into()));
    }
    let asset_id = format!("ext_{}", &sha256_bytes(urls.join("\n").as_bytes())[..16]);
    let client = http_client()?;
    let mut bundle = BundleWriter::new(storage, &asset_id).await?;
    for url in urls {
        let fname = url
            .split(['?', '#'])
            .next()
            .and_then(|u| u.rsplit('/').next())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| SceneForgeError::Validation(format!("cannot derive filename from {url}")))?
            .to_string();
        ext_of(&fname)?;
        let fname = sceneforge_storage::filesystem::sanitize_segment(&fname)?;
        bundle.download(&client, url, &fname).await?;
    }
    bundle.manifest.entry = bundle
        .manifest
        .files
        .iter()
        .find(|f| is_model_file(&f.path))
        .or(bundle.manifest.files.first())
        .map(|f| f.path.clone());
    let source = urls.first().cloned();
    bundle
        .register(
            db,
            name,
            kind,
            tags,
            to_license(license, source, "Imported from URL".into()),
            serde_json::json!({ "source": "url" }),
        )
        .await
}

/// Import local files (on the coordinator host) into a licensed bundle.
pub async fn import_local_files(
    db: &Database,
    storage: &StorageLayout,
    name: &str,
    kind: AssetKind,
    paths: &[std::path::PathBuf],
    license: ImportLicense,
    tags: Vec<String>,
) -> Result<AssetRecord, SceneForgeError> {
    if paths.is_empty() {
        return Err(SceneForgeError::Validation("at least one file is required".into()));
    }
    let mut key = String::new();
    for p in paths {
        key.push_str(&sceneforge_storage::sha256_file(p).await?);
    }
    let asset_id = format!("loc_{}", &sha256_bytes(key.as_bytes())[..16]);
    let mut bundle = BundleWriter::new(storage, &asset_id).await?;
    for p in paths {
        let fname = p
            .file_name()
            .and_then(|f| f.to_str())
            .ok_or_else(|| SceneForgeError::Validation(format!("bad path {}", p.display())))?
            .to_string();
        ext_of(&fname)?;
        bundle.add_local(p, &fname).await?;
    }
    bundle.manifest.entry = bundle
        .manifest
        .files
        .iter()
        .find(|f| is_model_file(&f.path))
        .or(bundle.manifest.files.first())
        .map(|f| f.path.clone());
    bundle
        .register(
            db,
            name,
            kind,
            tags,
            to_license(license, None, "Imported from local files".into()),
            serde_json::json!({ "source": "local" }),
        )
        .await
}
