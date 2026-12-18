//! Read the persistent worker's state folder without contacting the worker.

use crate::protocol::{Code, Failure, PROTOCOL};
use crate::request;
use serde_json::{Value, json};
use std::path::Path;

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn server(state_dir: &Path) -> Option<Value> {
    read_json(&state_dir.join("server.json"))
}

/// `status --state-dir DIR [--job-id ID]`. A named job that does not exist is an error; the
/// aggregate form reports whatever job files are readable.
pub fn read(state_dir: &Path, job_id: Option<&str>) -> Result<Value, Failure> {
    if let Some(id) = job_id {
        if !request::valid_job_id(id) {
            return Err(Failure::new(Code::InvalidArgument, "invalid job id")
                .with("field", "job_id")
                .with("value", id));
        }
        let path = state_dir.join("jobs").join(format!("{id}.json"));
        let job = read_json(&path).ok_or_else(|| {
            Failure::new(
                Code::InvalidArgument,
                format!("no job with id '{id}' in {}", state_dir.display()),
            )
            .with("field", "job_id")
            .with("value", id)
        })?;
        return Ok(json!({
            "protocol": PROTOCOL,
            "state_dir": state_dir.to_string_lossy(),
            "server": server(state_dir),
            "job": job,
        }));
    }
    let mut jobs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(state_dir.join("jobs")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) == Some("json") {
                if let Some(job) = read_json(&path) {
                    jobs.push(job);
                }
            }
        }
    }
    jobs.sort_by_key(|job| job["created_at"].as_u64());
    Ok(json!({
        "protocol": PROTOCOL,
        "state_dir": state_dir.to_string_lossy(),
        "server": server(state_dir),
        "jobs": jobs,
    }))
}
