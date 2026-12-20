// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
pub mod alter;
pub mod anchor;
pub mod cache;
pub mod catalog;
pub mod cheat;
pub mod commands;
pub mod db;
pub mod error;
pub mod hdd_writer;
pub mod locator;
pub mod local_art;
pub mod logger;
pub mod metadata;
pub mod models;
pub mod ocr;
pub mod play_monitor;
pub mod plugins;
pub mod recommend;
pub mod rgss3;
pub mod runtime_env;
pub mod scanner;
pub mod state;
pub mod store;
pub mod transfer;
pub mod translation;
pub mod unity_trans;

use tauri::{Emitter, Manager};

/// 便携模式标记文件名（放在可执行文件同级）。
pub const PORTABLE_FLAG: &str = "portable.flag";
/// 便携模式数据目录名（放在可执行文件同级）。
pub const PORTABLE_DATA_DIR: &str = "SakuData";

/// 解析应用数据目录：
/// - 可执行文件同级存在 `portable.flag` 时，使用同级的 `SakuData/`；
/// - 否则沿用系统的应用数据目录。
pub fn resolve_data_dir(app: &tauri::AppHandle) -> tauri::Result<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join(PORTABLE_FLAG).is_file() {
                return Ok(dir.join(PORTABLE_DATA_DIR));
            }
        }
    }
    app.path().app_data_dir()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let app_version = app.package_info().version.to_string();
            logger::init(&app_version);

            let data_dir = resolve_data_dir(app.handle())?;
            std::fs::create_dir_all(&data_dir)?;
            logger::info("app", &format!("data_dir={}", data_dir.display()));
            let db = match db::Db::open(&data_dir.join("sakugame.db")) {
                Ok(db) => db,
                Err(e) => {
                    logger::error("db", &format!("打开数据库失败：{e}"));
                    return Err(Box::new(e));
                }
            };
            // v2：启动对账（缓存记录 vs 池内目录）+ 未完成任务转暂停
            if let Err(e) = cache::reconcile(&db) {
                logger::warn("startup", &format!("cache::reconcile 失败：{e}"));
            }
            // v2.1：先恢复回写包（writeback 的 running 收尾为 error），再走 v2 的 running → paused
            if let Ok(pool) = cache::pool_root(&db) {
                if let Err(e) = alter::recover_on_startup(&db, &pool) {
                    logger::warn("startup", &format!("alter::recover_on_startup 失败：{e}"));
                }
            }
            if let Err(e) = transfer::recover_on_startup(&db) {
                logger::warn("startup", &format!("transfer::recover_on_startup 失败：{e}"));
            }
            // v0.4.0：扫描 SakuPlugin/ 并重建激活词表 / 数据源注册表（失败不阻断启动）
            if let Err(e) = plugins::scan(&db) {
                logger::warn("startup", &format!("plugins::scan 失败：{e}"));
            }
            let state = state::AppState::new(db);
            // Unity 本地翻译网关随应用常驻（失败不阻断启动）
            let _ = state.unity_gateway.ensure_started(state.db.clone());
            // v0.5.0：注入 play://state 事件出口并启动游玩监控 supervisor（无会话时休眠）
            // 游戏启动运行后自动最小化 SakuGame 主窗口（独立修改器子窗口保持可见），全部游戏关闭后自动还原显示。
            let play_app = app.handle().clone();
            let auto_minimized = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            state.play.attach(std::sync::Arc::new(move |ev| {
                let status = ev.play_status.clone();
                let _ = play_app.emit(play_monitor::EVENT_STATE, ev);
                if status == play_monitor::STATUS_PLAYING {
                    let cfg = cheat::load_config(&play_app.state::<state::AppState>().db)
                        .unwrap_or_default();
                    if cfg.auto_minimize_main {
                        if let Some(win) = play_app.get_webview_window("main") {
                            if !win.is_minimized().unwrap_or(false) {
                                let _ = win.minimize();
                                auto_minimized.store(true, std::sync::atomic::Ordering::SeqCst);
                            }
                        }
                    }
                } else if status == play_monitor::STATUS_IDLE {
                    let st = play_app.state::<state::AppState>();
                    let remaining = st.play.active_count();
                    if remaining == 0 {
                        if auto_minimized.swap(false, std::sync::atomic::Ordering::SeqCst) {
                            if let Some(win) = play_app.get_webview_window("main") {
                                let _ = win.unminimize();
                                let _ = win.show();
                                let _ = win.set_focus();
                            }
                        }
                        let cfg = cheat::load_config(&st.db).unwrap_or_default();
                        if cfg.auto_close_cheat_on_exit {
                            cheat::close_overlay_window(&play_app);
                        }
                    }
                }
            }));
            let engine = state.transfer.clone();
            app.manage(state);
            transfer::spawn_scheduler(engine, app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_repositories,
            commands::check_repository,
            commands::add_repository,
            commands::update_repository,
            commands::delete_repository,
            commands::list_games,
            commands::get_game,
            commands::update_game,
            commands::update_version,
            commands::update_version_play_stats,
            commands::get_custom_languages,
            commands::add_custom_language,
            commands::count_versions_using_language,
            commands::delete_custom_language,
            commands::set_selected_version,
            commands::set_selected_executable,
            commands::list_executable_candidates,
            commands::create_manual_version,
            commands::add_manual_executable,
            commands::delete_manual_executable,
            commands::delete_version,
            commands::delete_game,
            commands::list_missing_games,
            commands::set_missing_game_resolved,
            commands::delete_missing_game,
            commands::list_blocklist,
            commands::unblock,
            commands::start_scan,
            commands::scan_single_game,
            commands::pause_scan,
            commands::resume_scan,
            commands::cancel_scan,
            commands::scan_status,
            commands::quick_scan_new_games,
            commands::get_cache_config,
            commands::set_cache_config,
            commands::get_cache_usage,
            commands::get_eviction_plan,
            commands::get_eviction_plan_for_bytes,
            commands::submit_eviction_feedback,
            commands::draw_recommendations,
            commands::count_recommend_pool,
            commands::record_recommend_feedback,
            commands::clear_recommend_cooldown,
            commands::preflight_transfer,
            commands::start_transfer,
            commands::list_transfers,
            commands::get_version_transfer,
            commands::pause_transfer,
            commands::resume_transfer,
            commands::cancel_transfer,
            commands::retry_transfer,
            // v0.8.0：SSD → HDD 入库（archive）
            commands::preflight_archive_game,
            commands::start_archive_game,
            commands::retry_archive_failed_files,
            commands::remove_cache,
            commands::start_writeback,
            commands::get_writeback_plan,
            commands::detect_cache_changes,
            commands::confirm_writeback,
            commands::abort_writeback,
            commands::set_version_user_path,
            commands::get_alter_summary,
            commands::get_version_states,
            commands::launch_game,
            commands::get_repository_delete_preview,
            commands::get_game_delete_preview,
            commands::get_version_delete_preview,
            commands::get_network_config,
            commands::set_network_config,
            commands::get_markdown_default_enabled,
            commands::set_markdown_default_enabled,
            commands::search_metadata,
            commands::fetch_metadata,
            commands::detect_game_search_hint,
            commands::cancel_metadata_fetch,
            commands::resolve_metadata_conflict,
            commands::cancel_metadata_conflict,
            commands::check_game_videos,
            commands::update_game_metadata,
            commands::import_game_meta_image,
            commands::import_game_meta_image_bytes,
            commands::import_game_meta_image_from_clipboard,
            commands::update_game_user_notes,
            commands::import_user_note_image,
            commands::open_plugin_dir,
            commands::get_app_paths,
            commands::log_frontend_error,
            // v0.7.0 v2：Git 版本更新检测
            commands::check_app_update,
            commands::open_in_explorer,
            commands::open_repository_path,
            commands::open_version_path,
            commands::scan_plugins,
            commands::list_plugins,
            commands::set_plugin_enabled,
            commands::set_plugin_config,
            commands::plugin_python_status,
            commands::set_plugin_python_path,
            commands::get_active_catalog,
            commands::list_custom_tags,
            commands::get_active_providers,
            commands::get_plugin_logs,
            // v0.7.0 v2：启动器插件（协议 §2 / §5）
            commands::list_active_launchers,
            commands::set_version_launch_config,
            commands::list_collections,
            commands::create_collection,
            commands::rename_collection,
            commands::delete_collection,
            commands::reorder_collections,
            commands::add_games_to_collection,
            commands::remove_games_from_collection,
            commands::set_game_collections,
            commands::set_collection_pinned,
            commands::set_collection_cover,
            commands::clear_collection_cover,
            commands::translation_get_config,
            commands::translation_set_config,
            commands::translation_status,
            commands::translation_extract,
            commands::translation_translate_batch,
            commands::translation_apply,
            commands::translation_restore,
            commands::translation_import_mtool,
            commands::translation_export_mtool,
            commands::translation_test,
            commands::translation_list_local_models,
            commands::translation_start_job,
            commands::translation_job_status,
            commands::translation_stop_job,
            commands::translation_search_entries,
            commands::translation_update_entry,
            commands::vxace_archive_status,
            commands::vxace_unpack_archive,
            commands::vxace_restore_archive,
            commands::unity_plugins_status,
            commands::unity_download_plugin_pack,
            commands::unity_import_plugin_zip,
            commands::unity_inspect_game,
            commands::unity_install_translator,
            commands::unity_update_config,
            commands::unity_uninstall_translator,
            commands::runtime_env_status,
            commands::runtime_preflight_game,
            commands::runtime_register_rtp,
            commands::runtime_unregister_rtp,
            commands::runtime_bundle_rtp_to_portable,
            commands::cheat_get_config,
            commands::cheat_status,
            commands::cheat_install,
            commands::cheat_uninstall,
            commands::cheat_save_config,
            commands::cheat_open_window,
            commands::cheat_set_window_compact,
            commands::cheat_live_state,
            commands::cheat_send_command,
            commands::cheat_backup_saves,
            commands::cheat_open_save_dir,
            // 游戏库优化：本地素材提取 / 个人偏好 / 智能视图
            commands::extract_game_local_art,
            commands::list_game_local_art_candidates,
            commands::apply_local_art_candidate,
            commands::batch_extract_local_art,
            commands::set_game_user_pref,
            commands::quick_toggle_game_tag,
            commands::quick_paste_game_cover,
            commands::get_smart_views,
            commands::save_smart_views,
            // 便携离线 OCR 悬浮翻译
            commands::ocr_engine_status,
            commands::ocr_get_state,
            commands::ocr_open_overlay,
            commands::ocr_close_overlay,
            commands::ocr_start_snip,
            commands::ocr_cancel_snip,
            commands::ocr_submit_region,
            commands::ocr_run_once,
            commands::ocr_set_watching,
            commands::ocr_set_config,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        // v0.5.0：退出钩子 —— 游玩中会话的剩余增量必须在退出前 flush 落库
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<state::AppState>() {
                state.translation.request_stop();
                state.play.flush_all_on_exit();
            }
            cheat::close_overlay_window(app_handle);
            logger::info("app", "SakuGame 退出");
        }
    });
}
