//! Portable asset resolution for Pocket TTS.
//!
//! This deliberately replaces `hf-hub`: the component needs a predictable cache that can be
//! relocated with `--cache-dir`, a hard offline mode, pinned revisions and a token that never
//! appears in argv or JSON. Paths stay compatible with the upstream Rust tool's URL cache.
//!
//! Layouts:
//! - `hf://owner/repo/file[@revision]` -> `<cache>/huggingface/<owner>/<repo>/<revision>/<file>`
//! - `http(s)://...` -> `<cache>/http/<sha256-of-url><extension>`
//!
//! Revisions in the shipped configs are immutable commits. A caller that omits `@revision` gets
//! `main`, cached under that name; it should pin a revision when reproducibility matters.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static OFFLINE: AtomicBool = AtomicBool::new(false);

pub fn set_offline(value: bool) {
    OFFLINE.store(value, Ordering::SeqCst);
}

pub fn offline() -> bool {
    OFFLINE.load(Ordering::SeqCst)
}

pub fn cache_root() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("POCKET_TTS_CACHE") {
        if !path.is_empty() {
            return Ok(PathBuf::from(path));
        }
    }
    let home = std::env::home_dir().context("cannot locate the home directory")?;
    Ok(home.join(".cache").join("PocketTTS"))
}

pub fn cache_directory() -> Result<PathBuf> {
    let dir = cache_root()?;
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

fn endpoint() -> String {
    std::env::var("HF_ENDPOINT")
        .unwrap_or_else(|_| "https://huggingface.co".to_string())
        .trim_end_matches('/')
        .to_string()
}

/// `owner/name` and the path in the repository. Revision is separate.
pub fn parse_hf_path(path: &str) -> Result<(String, String, String)> {
    let (without_rev, revision) = match path.rsplit_once('@') {
        Some((rest, revision)) => (rest, revision),
        None => (path, "main"),
    };
    if revision.is_empty() || !safe_component(revision) {
        bail!("invalid Hugging Face revision in `hf://{path}`");
    }
    let (repo_id, filename) = without_rev
        .split_once('/')
        .and_then(|(owner, rest)| {
            rest.split_once('/')
                .map(|(name, file)| (format!("{owner}/{name}"), file))
        })
        .ok_or_else(|| {
            anyhow::anyhow!("`hf://{path}` should look like hf://<owner>/<repo>/<file>[@revision]")
        })?;
    let (owner, name) = repo_id
        .split_once('/')
        .expect("split_once produced two parts");
    if !safe_component(owner) || !safe_component(name) {
        bail!("invalid Hugging Face repository in `hf://{path}`");
    }
    if filename.is_empty() || filename.split('/').any(|part| !safe_component(part)) {
        bail!("invalid Hugging Face file path in `hf://{path}`");
    }
    Ok((repo_id, filename.to_string(), revision.to_string()))
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

fn safe_relative(path: &str) -> bool {
    !path.is_empty() && !path.starts_with('/') && path.split('/').all(|part| safe_component(part))
}

/// The cache path for an `hf://` asset, whether or not it exists.
pub fn hf_cache_path(repo_id: &str, filename: &str, revision: &str) -> Result<PathBuf> {
    let (owner, name) = repo_id
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("Hugging Face repository must be owner/name"))?;
    if !safe_component(owner)
        || !safe_component(name)
        || !safe_component(revision)
        || !safe_relative(filename)
    {
        bail!("unsafe Hugging Face cache path");
    }
    Ok(cache_root()?
        .join("huggingface")
        .join(owner)
        .join(name)
        .join(revision)
        .join(filename))
}

fn url_cache_path(url: &str) -> Result<PathBuf> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let url_path = path.splitn(4, '/').nth(3).unwrap_or("");
    let suffix = Path::new(url_path)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let digest = Sha256::digest(url.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Ok(cache_root()?.join("http").join(format!("{hex}{suffix}")))
}

pub fn download_if_necessary(file_path: &str) -> Result<PathBuf> {
    if file_path.starts_with("http://") || file_path.starts_with("https://") {
        download_url(file_path)
    } else if let Some(rest) = file_path.strip_prefix("hf://") {
        let (repo_id, filename, revision) = parse_hf_path(rest)?;
        let cached = hf_cache_path(&repo_id, &filename, &revision)?;
        if cached.is_file() {
            return Ok(cached);
        }
        if offline() {
            bail!("cannot download {file_path}: offline mode and the asset is not cached");
        }
        download_hf(&repo_id, &filename, &revision)
            .with_context(|| format!("cannot download {file_path}"))
    } else {
        Ok(PathBuf::from(file_path))
    }
}

/// True when a remote reference is already present in this directory's cache.
pub fn is_cached(file_path: &str) -> Result<bool> {
    if file_path.starts_with("http://") || file_path.starts_with("https://") {
        Ok(url_cache_path(file_path)?.is_file())
    } else if let Some(rest) = file_path.strip_prefix("hf://") {
        let (repo_id, filename, revision) = parse_hf_path(rest)?;
        Ok(hf_cache_path(&repo_id, &filename, &revision)?.is_file())
    } else {
        Ok(Path::new(file_path).is_file())
    }
}

/// True for references that may touch the network when not cached.
pub fn is_remote(file_path: &str) -> bool {
    file_path.starts_with("http://")
        || file_path.starts_with("https://")
        || file_path.starts_with("hf://")
}

fn token() -> Result<Option<String>> {
    for name in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"] {
        if let Ok(value) = std::env::var(name) {
            let value = value.trim();
            if !value.is_empty() {
                return Ok(Some(value.to_string()));
            }
        }
    }
    let path = if let Ok(path) = std::env::var("HF_TOKEN_PATH") {
        Some(PathBuf::from(path))
    } else if let Ok(home) = std::env::var("HF_HOME") {
        Some(PathBuf::from(home).join("token"))
    } else {
        std::env::home_dir().map(|home| home.join(".cache").join("huggingface").join("token"))
    };
    if let Some(path) = path {
        if path.is_file() {
            let value = std::fs::read_to_string(&path).with_context(|| {
                format!("cannot read Hugging Face token file {}", path.display())
            })?;
            let value = value.trim();
            if !value.is_empty() {
                return Ok(Some(value.to_string()));
            }
        }
    }
    Ok(None)
}

fn client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("Pocket-TTS-CLI/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(900))
        .build()
        .context("cannot create the HTTP client")
}

fn download_hf(repo_id: &str, filename: &str, revision: &str) -> Result<PathBuf> {
    let target = hf_cache_path(repo_id, filename, revision)?;
    ensure_parent(&target)?;
    let url = format!(
        "{}/{}/resolve/{}/{}",
        endpoint(),
        repo_id,
        revision,
        filename
    );
    let mut request = client()?.get(&url);
    if let Some(token) = token()? {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .map_err(|e| anyhow::anyhow!("cannot download {url}: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            bail!(
                "cannot download {url}: HTTP {status}; sign in to Hugging Face and accept the repository license (authentication is read from HF_TOKEN, HF_TOKEN_PATH or the Hugging Face token file)"
            );
        }
        bail!("cannot download {url}: HTTP {status}");
    }
    write_response(response, &target, &url)
}

fn download_url(url: &str) -> Result<PathBuf> {
    let target = url_cache_path(url)?;
    if target.is_file() {
        return Ok(target);
    }
    if offline() {
        bail!("cannot download {url}: offline mode and the asset is not cached");
    }
    ensure_parent(&target)?;
    let request = client()?.get(url);
    let response = request
        .send()
        .map_err(|e| anyhow::anyhow!("cannot download {url}: {e}"))?;
    if !response.status().is_success() {
        bail!("cannot download {url}: HTTP {}", response.status());
    }
    write_response(response, &target, url)
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    Ok(())
}

fn write_response(
    mut response: reqwest::blocking::Response,
    target: &Path,
    url: &str,
) -> Result<PathBuf> {
    let parent = target
        .parent()
        .context("cache target has no parent directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut response, &mut temporary)
        .map_err(|e| anyhow::anyhow!("cannot download {url}: {e}"))?;
    temporary.as_file().sync_all().ok();
    temporary
        .persist(target)
        .map_err(|e| anyhow::anyhow!("cannot store {}: {}", target.display(), e.error))?;
    Ok(target.to_path_buf())
}

/// Normalize a local path only; remote references are not treated as filesystem paths.
pub fn local_absolute(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    std::env::current_dir().ok().map(|cwd| cwd.join(path))
}

/// True for paths that do not escape upward when joined to the cache root.
pub fn safe_path(path: &Path) -> bool {
    path.components().all(|component| {
        matches!(
            component,
            Component::Normal(_) | Component::RootDir | Component::Prefix(_) | Component::CurDir
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hf_paths_are_strict_and_split_like_python() {
        assert_eq!(
            parse_hf_path("kyutai/pocket-tts/languages/english/model.safetensors@abc").unwrap(),
            (
                "kyutai/pocket-tts".to_string(),
                "languages/english/model.safetensors".to_string(),
                "abc".to_string()
            )
        );
        assert_eq!(
            parse_hf_path("user/repo/config.yaml").unwrap(),
            (
                "user/repo".to_string(),
                "config.yaml".to_string(),
                "main".to_string()
            )
        );
        for bad in [
            "user/repo",
            "../repo/x",
            "user/../x",
            "user/repo/../x",
            "user/repo/x@..",
            "user/repo/x@",
        ] {
            assert!(parse_hf_path(bad).is_err(), "{bad}");
        }
    }
}
