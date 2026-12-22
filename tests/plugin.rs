//! The Claude Code plugin in `plugin/`, offered by the marketplace in
//! `.claude-plugin/marketplace.json`, ships what this build of wirebug
//! ships: its skill, stamped with its version, and its language server.

use std::path::{Path, PathBuf};

use serde_json::Value;

const MARKETPLACE: &str = ".claude-plugin/marketplace.json";
const PLUGIN_DIR: &str = "plugin";
const PLUGIN_MANIFEST: &str = "plugin/.claude-plugin/plugin.json";
const PLUGIN_SKILL: &str = "plugin/skills/wirebug-dsl";
const PLUGIN_LSP: &str = "plugin/.lsp.json";

fn repo_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read_json(relative: &str) -> Value {
    let text =
        std::fs::read_to_string(repo_path(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{relative}: {e}"))
}

#[test]
fn the_plugin_skill_is_what_this_build_emits() {
    for (name, text) in wirebug::skill::Skill::current().files() {
        let shipped = std::fs::read_to_string(repo_path(PLUGIN_SKILL).join(name));
        assert!(
            shipped.is_ok_and(|shipped| shipped == text),
            "{PLUGIN_SKILL}/{name} differs from what `wirebug skill` emits: run \
             `cargo run -- skill --out {PLUGIN_SKILL}`"
        );
    }
}

#[test]
fn the_plugin_version_is_the_crate_version() {
    let manifest = read_json(PLUGIN_MANIFEST);
    assert_eq!(
        manifest["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "bump `version` in {PLUGIN_MANIFEST} with Cargo.toml"
    );
}

#[test]
fn the_marketplace_offers_the_plugin_from_its_directory() {
    let marketplace = read_json(MARKETPLACE);
    let manifest = read_json(PLUGIN_MANIFEST);
    let plugins = marketplace["plugins"].as_array().expect("a plugins array");
    let entry = plugins
        .iter()
        .find(|entry| entry["name"] == manifest["name"])
        .expect("the marketplace lists the plugin by its manifest name");
    assert_eq!(
        entry["source"].as_str(),
        Some(format!("./{PLUGIN_DIR}").as_str())
    );
    assert!(
        entry.get("version").is_none(),
        "the plugin's version lives in {PLUGIN_MANIFEST} alone"
    );
}

#[test]
fn the_plugin_language_server_runs_wirebug_lsp_for_wb_files() {
    let lsp = read_json(PLUGIN_LSP);
    let server = &lsp["wirebug"];
    assert_eq!(server["command"].as_str(), Some("wirebug"));
    assert_eq!(server["args"], serde_json::json!(["lsp"]));
    assert_eq!(
        server["extensionToLanguage"][".wb"].as_str(),
        Some("wirebug")
    );
}
