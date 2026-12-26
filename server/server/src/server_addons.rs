//! Which add-ons this server has, for the players to install them by themselves.
//!
//! A new add-on goes in `/server-addons/<name>/manifest.json`, a place that the players already
//! know as one of the server's, and in [`PATHS`]. It then needs no new version of the players. The
//! first three are from before that. An add-on that is not ready to be used answers 404 to its
//! manifest, and the players leave it out.

use axum::Json;
use serde_json::{Value, json};

const PATHS: [&str; 3] = [
    "myplaylist/manifest.json",
    "central-subtitles/manifest.json",
    "iptv/manifest.json",
];

pub async fn list() -> Json<Value> {
    Json(json!({ "paths": PATHS }))
}
