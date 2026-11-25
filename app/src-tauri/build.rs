#[cfg(feature = "native")]
fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "workspace_state",
            "choose_folder",
            "choose_example",
            "scan_selected",
            "picture_list",
            "picture_open",
            "picture_analyze",
            "picture_preview",
            "picture_save",
            "world_scan",
            "world_translate",
            "world_copy",
            "save_settings",
            "set_provider_key",
            "model_catalog",
            "start_job",
            "resume_job",
            "pause_job",
            "cancel_job",
            "review_rows",
            "review_replace",
            "review_edit",
            "review_retranslate",
            "review_commit",
            "review_batches",
            "review_undo",
            "export_job",
            "publish_job",
            "login_web",
            "logout_web",
            "join_community",
            "open_pack",
            "chat",
        ]),
    ))
    .expect("building the moru desktop manifest");
}

#[cfg(not(feature = "native"))]
fn main() {}
