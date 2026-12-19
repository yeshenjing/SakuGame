//! RPG Maker MV/MZ 独立修改器窗口 + 本地 HTTP 桥接服务 + 自动安全注入/卸载。
//!
//! 架构说明：
//! - 游戏内只注入极简无 UI 的 `SakuCheat.js`（0 DOM，不遮挡游戏画面，负责左 Ctrl 加速与实时钩子）；
//! - 修改器界面作为 SakuGame 进程下的独立置顶 Tauri 窗口（`cheat-overlay`），可拖到游戏窗口外任意位置并一键化小；
//! - 双方通过 `127.0.0.1:<随机空闲端口>` 的轻量本地 HTTP `/poll` 桥接双向通信；
//! - 启动 MV/MZ 游戏时默认自动注入并弹出独立修改器窗口，首次注入前自动备份原始 `plugins.js`。

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, LogicalSize, Manager, WebviewUrl, WebviewWindowBuilder};
use uuid::Uuid;

use crate::db::Db;
use crate::error::{AppError, AppResult};

const CONFIG_KEY: &str = "cheat_config";
const PLUGIN_NAME: &str = "SakuCheat";
const PLUGIN_VERSION: &str = "3.0.0";
pub const OVERLAY_WINDOW_LABEL: &str = "cheat-overlay";
const SAKU_CHEAT_JS: &str = include_str!("saku_cheat.js");

const EXPANDED_W: f64 = 900.0;
const EXPANDED_H: f64 = 560.0;
const MIN_W: f64 = 760.0;
const MIN_H: f64 = 460.0;
const COMPACT_W: f64 = 196.0;
const COMPACT_H: f64 = 40.0;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CheatConfig {
    pub auto_open_on_launch: bool,
    pub ctrl_speedup: bool,
    pub speed_rate: u32,
    pub start_collapsed: bool,
    #[serde(default = "default_true")]
    pub auto_minimize_main: bool,
    #[serde(default)]
    pub auto_close_cheat_on_exit: bool,
}

impl Default for CheatConfig {
    fn default() -> Self {
        Self {
            auto_open_on_launch: true,
            ctrl_speedup: true,
            speed_rate: 3,
            start_collapsed: false,
            auto_minimize_main: true,
            auto_close_cheat_on_exit: false,
        }
    }
}

impl CheatConfig {
    pub fn normalize(&mut self) {
        if !matches!(self.speed_rate, 2 | 3 | 5 | 10) {
            self.speed_rate = self.speed_rate.clamp(2, 10);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CheatStatus {
    pub supported: bool,
    pub engine: String,
    pub js_dir: String,
    pub installed: bool,
    pub has_backup: bool,
    pub plugin_version: String,
    pub config: CheatConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveToggles {
    #[serde(rename = "ctrlSpeedup")]
    pub ctrl_speedup: bool,
    #[serde(rename = "speedRate")]
    pub speed_rate: u32,
    #[serde(rename = "alwaysSpeed")]
    pub always_speed: bool,
    #[serde(rename = "moveSpeedAdd")]
    pub move_speed_add: f64,
    #[serde(rename = "expRate")]
    pub exp_rate: f64,
    #[serde(rename = "fontSizeOffset")]
    pub font_size_offset: i32,
    #[serde(rename = "godMode")]
    pub god_mode: bool,
    #[serde(rename = "oneHitKill")]
    pub one_hit_kill: bool,
    #[serde(rename = "noEncounter")]
    pub no_encounter: bool,
    #[serde(rename = "encounterEnabled")]
    pub encounter_enabled: bool,
    #[serde(rename = "noClip")]
    pub no_clip: bool,
    #[serde(rename = "fastMove")]
    pub fast_move: bool,
    #[serde(rename = "clickTeleport")]
    pub click_teleport: bool,
    #[serde(rename = "menuEnabled")]
    pub menu_enabled: bool,
    #[serde(rename = "saveEnabled")]
    pub save_enabled: bool,
    #[serde(rename = "formationEnabled")]
    pub formation_enabled: bool,
    #[serde(rename = "showFollowers")]
    pub show_followers: bool,
    #[serde(rename = "alwaysDash")]
    pub always_dash: bool,
    #[serde(rename = "unlockEquip")]
    pub unlock_equip: bool,
    #[serde(rename = "unlockChoices")]
    pub unlock_choices: bool,
    #[serde(rename = "touchMove")]
    pub touch_move: bool,
    #[serde(rename = "hpLock")]
    pub hp_lock: bool,
    #[serde(rename = "hpLockVal")]
    pub hp_lock_val: i64,
    #[serde(rename = "hpLockMax")]
    pub hp_lock_max: bool,
    #[serde(rename = "mpLock")]
    pub mp_lock: bool,
    #[serde(rename = "mpLockVal")]
    pub mp_lock_val: i64,
    #[serde(rename = "mpLockMax")]
    pub mp_lock_max: bool,
    #[serde(rename = "tpLock")]
    pub tp_lock: bool,
    #[serde(rename = "tpLockVal")]
    pub tp_lock_val: i64,
    #[serde(rename = "tpLockMax")]
    pub tp_lock_max: bool,
}

impl Default for LiveToggles {
    fn default() -> Self {
        Self {
            ctrl_speedup: true,
            speed_rate: 3,
            always_speed: false,
            move_speed_add: 0.0,
            exp_rate: 1.0,
            font_size_offset: 0,
            god_mode: false,
            one_hit_kill: false,
            no_encounter: false,
            encounter_enabled: true,
            no_clip: false,
            fast_move: false,
            click_teleport: false,
            menu_enabled: true,
            save_enabled: true,
            formation_enabled: true,
            show_followers: true,
            always_dash: false,
            unlock_equip: false,
            unlock_choices: false,
            touch_move: true,
            hp_lock: false,
            hp_lock_val: 9999,
            hp_lock_max: true,
            mp_lock: false,
            mp_lock_val: 9999,
            mp_lock_max: true,
            tp_lock: false,
            tp_lock_val: 100,
            tp_lock_max: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveCheatSnapshot {
    pub bridge_port: u16,
    pub game_id: Option<i64>,
    pub game_title: String,
    pub game_root: String,
    pub engine: String,
    pub connected: bool,
    pub ready: bool,
    pub left_ctrl_held: bool,
    pub active_speed: u32,
    pub in_battle: bool,
    pub gold: i64,
    pub map_id: u32,
    pub map_name: String,
    pub player_x: i32,
    pub player_y: i32,
    pub scene_name: String,
    pub actors: Vec<Value>,
    pub locks: Value,
    pub toggles: LiveToggles,
    pub trans_enabled: bool,
    pub trans_count: u32,
    pub query_result: Option<Value>,
    pub last_toast: Option<String>,
    pub toast_seq: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheatBackupResult {
    pub backup_dir: String,
    pub file_count: usize,
}

#[derive(Default)]
struct BridgeInner {
    port: u16,
    token: String,
    started: bool,
    game_id: Option<i64>,
    game_title: String,
    game_root: Option<PathBuf>,
    engine: String,
    last_seen: Option<Instant>,
    ready: bool,
    left_ctrl_held: bool,
    active_speed: u32,
    in_battle: bool,
    gold: i64,
    map_id: u32,
    map_name: String,
    player_x: i32,
    player_y: i32,
    scene_name: String,
    actors: Vec<Value>,
    locks: Value,
    toggles: LiveToggles,
    trans_enabled: bool,
    trans_count: u32,
    query_result: Option<Value>,
    last_toast: Option<String>,
    toast_seq: u64,
    pending_commands: VecDeque<Value>,
}

pub struct CheatBridge {
    inner: Arc<Mutex<BridgeInner>>,
}

impl Default for CheatBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl CheatBridge {
    pub fn new() -> Self {
        let mut init = BridgeInner::default();
        init.token = Uuid::new_v4().simple().to_string();
        init.active_speed = 1;
        init.locks = json!({ "gold": null, "switches": [], "variables": [] });
        init.toggles = LiveToggles::default();
        init.trans_enabled = true;
        init.trans_count = 0;
        Self {
            inner: Arc::new(Mutex::new(init)),
        }
    }

    pub fn ensure_started(&self) -> AppResult<(u16, String)> {
        {
            let guard = self
                .inner
                .lock()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            if guard.started && guard.port > 0 {
                return Ok((guard.port, guard.token.clone()));
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| AppError::Internal(format!("启动修改器本地桥接服务失败: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| AppError::Internal(format!("获取桥接端口失败: {e}")))?
            .port();

        let token = {
            let mut guard = self
                .inner
                .lock()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            if guard.started && guard.port > 0 {
                return Ok((guard.port, guard.token.clone()));
            }
            guard.port = port;
            guard.started = true;
            guard.token.clone()
        };

        let inner = self.inner.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                let inner_ref = inner.clone();
                std::thread::spawn(move || {
                    handle_http_client(stream, inner_ref);
                });
            }
        });

        Ok((port, token))
    }

    pub fn set_active_game(
        &self,
        game_id: i64,
        game_title: String,
        game_root: PathBuf,
        engine: String,
        cfg: &CheatConfig,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.game_id = Some(game_id);
            guard.game_title = game_title;
            guard.game_root = Some(game_root);
            guard.engine = engine;
            guard.last_seen = None;
            guard.ready = false;
            guard.left_ctrl_held = false;
            guard.active_speed = 1;
            guard.in_battle = false;
            guard.gold = 0;
            guard.map_id = 0;
            guard.map_name.clear();
            guard.player_x = 0;
            guard.player_y = 0;
            guard.scene_name.clear();
            guard.actors.clear();
            guard.locks = json!({ "gold": null, "switches": [], "variables": [] });
            guard.trans_enabled = true;
            guard.trans_count = 0;
            guard.query_result = None;
            guard.pending_commands.clear();
            guard.toggles = LiveToggles {
                ctrl_speedup: cfg.ctrl_speedup,
                speed_rate: cfg.speed_rate,
                ..LiveToggles::default()
            };
        }
    }

    pub fn active_game_root(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|g| g.game_root.clone())
    }

    pub fn enqueue_command(&self, cmd: Value) -> AppResult<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        if guard.pending_commands.len() > 64 {
            guard.pending_commands.pop_front();
        }
        guard.pending_commands.push_back(cmd);
        Ok(())
    }

    pub fn live_snapshot(&self) -> AppResult<LiveCheatSnapshot> {
        let guard = self
            .inner
            .lock()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        let connected = guard
            .last_seen
            .map(|t| t.elapsed() < Duration::from_secs(3))
            .unwrap_or(false);
        Ok(LiveCheatSnapshot {
            bridge_port: guard.port,
            game_id: guard.game_id,
            game_title: guard.game_title.clone(),
            game_root: guard
                .game_root
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            engine: guard.engine.clone(),
            connected,
            ready: connected && guard.ready,
            left_ctrl_held: connected && guard.left_ctrl_held,
            active_speed: if connected { guard.active_speed.max(1) } else { 1 },
            in_battle: connected && guard.in_battle,
            gold: guard.gold,
            map_id: guard.map_id,
            map_name: guard.map_name.clone(),
            player_x: guard.player_x,
            player_y: guard.player_y,
            scene_name: guard.scene_name.clone(),
            actors: guard.actors.clone(),
            locks: guard.locks.clone(),
            toggles: guard.toggles.clone(),
            trans_enabled: guard.trans_enabled,
            trans_count: guard.trans_count,
            query_result: guard.query_result.clone(),
            last_toast: guard.last_toast.clone(),
            toast_seq: guard.toast_seq,
        })
    }
}

fn handle_http_client(mut stream: TcpStream, inner: Arc<Mutex<BridgeInner>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_len: usize = 0;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if buf.len() >= end + content_len {
                        break;
                    }
                }
                if buf.len() > 2 * 1024 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let Some(end) = header_end else {
        return;
    };
    let head = String::from_utf8_lossy(&buf[..end]);
    let first_line = head.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    if method == "OPTIONS" {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, GET, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "POST" && path == "/poll" {
        let body_slice = &buf[end..buf.len().min(end + content_len)];
        let response_json = process_poll_payload(body_slice, &inner);
        let body_bytes = response_json.as_bytes();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_bytes.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body_bytes);
        return;
    }

    if method == "GET" && (path == "/translations" || path.starts_with("/translations?")) {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
        let response_json = process_translations_request(path, &inner);
        let body_bytes = response_json.as_bytes();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_bytes.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body_bytes);
        return;
    }

    let resp = "HTTP/1.1 404 Not Found\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let _ = stream.write_all(resp.as_bytes());
}

fn process_poll_payload(body: &[u8], inner: &Arc<Mutex<BridgeInner>>) -> String {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return "{\"commands\":[]}".to_string(),
    };
    let Ok(mut guard) = inner.lock() else {
        return "{\"commands\":[]}".to_string();
    };
    let incoming_token = parsed.get("token").and_then(Value::as_str).unwrap_or("");
    if !guard.token.is_empty() && incoming_token != guard.token {
        return "{\"commands\":[]}".to_string();
    }

    guard.last_seen = Some(Instant::now());
    guard.ready = parsed.get("ready").and_then(Value::as_bool).unwrap_or(false);
    guard.left_ctrl_held = parsed
        .get("left_ctrl_held")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    guard.active_speed = parsed
        .get("active_speed")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;
    guard.in_battle = parsed
        .get("in_battle")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    guard.gold = parsed.get("gold").and_then(Value::as_i64).unwrap_or(0);
    guard.map_id = parsed.get("map_id").and_then(Value::as_u64).unwrap_or(0) as u32;
    guard.map_name = parsed
        .get("map_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    guard.player_x = parsed.get("player_x").and_then(Value::as_i64).unwrap_or(0) as i32;
    guard.player_y = parsed.get("player_y").and_then(Value::as_i64).unwrap_or(0) as i32;
    guard.scene_name = parsed
        .get("scene_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(actors) = parsed.get("actors").and_then(Value::as_array) {
        guard.actors = actors.clone();
    }
    if let Some(locks_val) = parsed.get("locks") {
        if !locks_val.is_null() {
            guard.locks = locks_val.clone();
        }
    }
    if let Some(toggles_val) = parsed.get("toggles") {
        if let Ok(t) = serde_json::from_value::<LiveToggles>(toggles_val.clone()) {
            guard.toggles = t;
        }
    }
    if let Some(te) = parsed.get("trans_enabled").and_then(Value::as_bool) {
        guard.trans_enabled = te;
    }
    if let Some(tc) = parsed.get("trans_count").and_then(Value::as_u64) {
        guard.trans_count = tc as u32;
    }
    if let Some(qres) = parsed.get("query_result") {
        if !qres.is_null() {
            guard.query_result = Some(qres.clone());
        }
    }
    if let Some(msg) = parsed.get("ack_toast").and_then(Value::as_str) {
        if !msg.trim().is_empty() {
            guard.last_toast = Some(msg.to_string());
            guard.toast_seq += 1;
        }
    }

    let commands: Vec<Value> = guard.pending_commands.drain(..).collect();
    serde_json::to_string(&json!({ "commands": commands }))
        .unwrap_or_else(|_| "{\"commands\":[]}".to_string())
}

fn extract_query_param<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let (_, qs) = path.split_once('?')?;
    for pair in qs.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

pub fn build_live_translation_payload(root: &Path) -> Value {
    let tr_dir = root.join(".saku").join("translations");
    let primary = tr_dir.join("zh-CN.json");
    let chosen = if primary.is_file() {
        Some(primary)
    } else if let Ok(rd) = fs::read_dir(&tr_dir) {
        rd.filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
    } else {
        None
    };

    let Some(file_path) = chosen else {
        return json!({ "ok": true, "count": 0, "map": {} });
    };
    let Ok(bytes) = fs::read(&file_path) else {
        return json!({ "ok": false, "count": 0, "map": {} });
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return json!({ "ok": false, "count": 0, "map": {} });
    };

    let mut dict = serde_json::Map::new();
    if let Some(entries) = val.get("entries").and_then(Value::as_array) {
        for entry in entries {
            let src = entry.get("source").and_then(Value::as_str).unwrap_or("");
            let dst = entry.get("target").and_then(Value::as_str).unwrap_or("");
            if !src.is_empty() && !dst.trim().is_empty() && src != dst {
                dict.entry(src.to_string())
                    .or_insert_with(|| Value::String(dst.to_string()));
            }
        }
    }
    let count = dict.len();
    json!({ "ok": true, "count": count, "map": Value::Object(dict) })
}

fn process_translations_request(path: &str, inner: &Arc<Mutex<BridgeInner>>) -> String {
    let (expected_token, root_opt) = match inner.lock() {
        Ok(guard) => (guard.token.clone(), guard.game_root.clone()),
        Err(_) => return "{\"ok\":false,\"count\":0,\"map\":{}}".to_string(),
    };
    let incoming_token = extract_query_param(path, "token").unwrap_or("");
    if !expected_token.is_empty() && incoming_token != expected_token {
        return "{\"ok\":false,\"count\":0,\"map\":{}}".to_string();
    }
    let Some(root) = root_opt else {
        return "{\"ok\":true,\"count\":0,\"map\":{}}".to_string();
    };
    let payload = build_live_translation_payload(&root);
    serde_json::to_string(&payload)
        .unwrap_or_else(|_| "{\"ok\":false,\"count\":0,\"map\":{}}".to_string())
}

// ---------------------------------------------------------------------------
// Standalone Tauri Overlay Window Management (Owned by SakuGame Process)
// ---------------------------------------------------------------------------

pub fn open_overlay_window(app: &AppHandle, start_collapsed: bool) -> AppResult<()> {
    let (w, h) = if start_collapsed {
        (COMPACT_W, COMPACT_H)
    } else {
        (EXPANDED_W, EXPANDED_H)
    };
    if let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) {
        let _ = win.unminimize();
        let _ = win.show();
        return Ok(());
    }
    let mut builder = WebviewWindowBuilder::new(
        app,
        OVERLAY_WINDOW_LABEL,
        WebviewUrl::App("index.html?window=cheat".into()),
    )
    .title("Saku 实时修改器")
    .decorations(false)
    .always_on_top(false)
    .resizable(!start_collapsed)
    .inner_size(w, h)
    .position(36.0, 48.0)
    .focused(false);
    if !start_collapsed {
        builder = builder.min_inner_size(MIN_W, MIN_H);
    }
    builder
        .build()
        .map_err(|e| AppError::Internal(format!("打开独立修改器窗口失败: {e}")))?;
    Ok(())
}

pub fn set_overlay_compact(app: &AppHandle, compact: bool) -> AppResult<()> {
    let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) else {
        return Ok(());
    };
    if compact {
        let _ = win.set_min_size(None::<LogicalSize<f64>>);
        let _ = win.set_resizable(false);
        win.set_size(LogicalSize::new(COMPACT_W, COMPACT_H))
            .map_err(|e| AppError::Internal(format!("调整修改器窗口大小失败: {e}")))?;
    } else {
        let _ = win.set_resizable(true);
        let _ = win.set_min_size(Some(LogicalSize::new(MIN_W, MIN_H)));
        win.set_size(LogicalSize::new(EXPANDED_W, EXPANDED_H))
            .map_err(|e| AppError::Internal(format!("调整修改器窗口大小失败: {e}")))?;
    }
    Ok(())
}

pub fn detect_save_dir(root: &Path) -> Option<PathBuf> {
    let mz_save = root.join("save");
    let mv_save = root.join("www").join("save");
    if mz_save.is_dir() {
        Some(mz_save)
    } else if mv_save.is_dir() {
        Some(mv_save)
    } else if root.join("www").is_dir() {
        Some(mv_save)
    } else {
        Some(mz_save)
    }
}

pub fn save_backup_root(root: &Path) -> PathBuf {
    root.join(".saku").join("save_backups")
}

pub fn backup_saves(root: &Path) -> AppResult<CheatBackupResult> {
    let save_dir = detect_save_dir(root)
        .ok_or_else(|| AppError::InvalidInput("未检测到当前游戏的存档目录".into()))?;
    if !save_dir.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "当前游戏尚未生成存档目录：{}",
            save_dir.display()
        )));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dst_dir = save_backup_root(root).join(format!("backup-{stamp}"));
    fs::create_dir_all(&dst_dir)?;
    let mut count = 0usize;
    for entry in fs::read_dir(&save_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            let name = entry.file_name();
            fs::copy(&path, dst_dir.join(name))?;
            count += 1;
        }
    }
    if count == 0 {
        let _ = fs::remove_dir_all(&dst_dir);
        return Err(AppError::InvalidInput("存档目录内暂无可备份的存档文件".into()));
    }
    Ok(CheatBackupResult {
        backup_dir: dst_dir.to_string_lossy().to_string(),
        file_count: count,
    })
}

pub fn close_overlay_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) {
        let _ = win.close();
    }
}

// ---------------------------------------------------------------------------
// RPG Maker MV/MZ plugins.js Injection & Byte-Exact Restore
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct JsEngineInfo {
    engine: &'static str,
    js_dir_rel: &'static str,
    js_dir: PathBuf,
}

fn detect_rpgm_js(root: &Path) -> Option<JsEngineInfo> {
    let mz_js = root.join("js");
    let mv_js = root.join("www").join("js");
    let mz_plugins = mz_js.join("plugins.js").is_file();
    let mv_plugins = mv_js.join("plugins.js").is_file();
    let mz_marker = mz_js.join("rmmz_core.js").is_file();
    let mv_marker = mv_js.join("rpg_core.js").is_file();

    if mz_plugins && mz_marker {
        Some(JsEngineInfo {
            engine: "mz",
            js_dir_rel: "js",
            js_dir: mz_js,
        })
    } else if mv_plugins && mv_marker {
        Some(JsEngineInfo {
            engine: "mv",
            js_dir_rel: "www/js",
            js_dir: mv_js,
        })
    } else if mz_plugins {
        Some(JsEngineInfo {
            engine: "mz",
            js_dir_rel: "js",
            js_dir: mz_js,
        })
    } else if mv_plugins {
        Some(JsEngineInfo {
            engine: "mv",
            js_dir_rel: "www/js",
            js_dir: mv_js,
        })
    } else {
        None
    }
}

fn backup_plugins_path(root: &Path) -> PathBuf {
    root.join(".saku").join("cheat_backup").join("plugins.js")
}

pub fn load_config(db: &Db) -> AppResult<CheatConfig> {
    let raw = db.get_setting(CONFIG_KEY)?;
    let mut cfg = raw
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str::<CheatConfig>(s).ok())
        .unwrap_or_default();
    cfg.normalize();
    Ok(cfg)
}

pub fn save_config(db: &Db, mut cfg: CheatConfig) -> AppResult<CheatConfig> {
    cfg.normalize();
    let raw = serde_json::to_string(&cfg)
        .map_err(|e| AppError::Internal(format!("保存修改器默认配置失败: {e}")))?;
    db.set_setting(CONFIG_KEY, &raw)?;
    Ok(cfg)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let tmp = path.with_extension("saku_cheat_tmp");
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn parse_plugins_js(bytes: &[u8]) -> AppResult<(bool, String, Vec<Value>, String)> {
    let (bom, body) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (true, &bytes[3..])
    } else {
        (false, bytes)
    };
    let text = String::from_utf8_lossy(body);
    let array_start = text
        .find('[')
        .ok_or_else(|| AppError::InvalidInput("plugins.js 格式异常：未找到插件数组 '['".into()))?;
    let array_end = text
        .rfind(']')
        .filter(|end| *end >= array_start)
        .ok_or_else(|| AppError::InvalidInput("plugins.js 格式异常：未找到插件数组 ']'".into()))?;

    let prefix = text[..array_start].to_string();
    let suffix = text[array_end + 1..].to_string();
    let json_slice = &text[array_start..=array_end];

    let parsed: Value = serde_json::from_str(json_slice)
        .map_err(|e| AppError::InvalidInput(format!("解析 plugins.js 插件列表失败: {e}")))?;
    let items = parsed
        .as_array()
        .cloned()
        .ok_or_else(|| AppError::InvalidInput("plugins.js 顶层插件列表不是数组".into()))?;

    Ok((bom, prefix, items, suffix))
}

fn serialize_plugins_js(bom: bool, prefix: &str, items: &[Value], suffix: &str) -> AppResult<Vec<u8>> {
    let array_json = serde_json::to_string_pretty(items)
        .map_err(|e| AppError::Internal(format!("序列化 plugins.js 失败: {e}")))?;
    let mut out = Vec::new();
    if bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(array_json.as_bytes());
    out.extend_from_slice(suffix.as_bytes());
    Ok(out)
}

fn has_cheat_entry(items: &[Value]) -> bool {
    items
        .iter()
        .any(|item| item.get("name").and_then(Value::as_str) == Some(PLUGIN_NAME))
}

fn inject_plugin_files(
    root: &Path,
    engine: &JsEngineInfo,
    cfg: &CheatConfig,
    bridge_port: u16,
    session_token: &str,
) -> AppResult<()> {
    let plugins_dir = engine.js_dir.join("plugins");
    fs::create_dir_all(&plugins_dir)?;
    let plugins_js = engine.js_dir.join("plugins.js");
    let orig_bytes = fs::read(&plugins_js)?;
    let (bom, prefix, mut items, suffix) = parse_plugins_js(&orig_bytes)?;

    let backup = backup_plugins_path(root);
    if !backup.is_file() && !has_cheat_entry(&items) {
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&backup, &orig_bytes)?;
    }

    let plugin_file = plugins_dir.join(format!("{PLUGIN_NAME}.js"));
    write_atomic(&plugin_file, SAKU_CHEAT_JS.as_bytes())?;

    items.retain(|item| item.get("name").and_then(Value::as_str) != Some(PLUGIN_NAME));
    items.push(json!({
        "name": PLUGIN_NAME,
        "status": true,
        "description": format!("SakuGame 实时修改器桥接插件 v{PLUGIN_VERSION}"),
        "parameters": {
            "bridgePort": bridge_port.to_string(),
            "sessionToken": session_token,
            "ctrlSpeedup": if cfg.ctrl_speedup { "true" } else { "false" },
            "speedRate": cfg.speed_rate.to_string(),
        }
    }));

    let updated = serialize_plugins_js(bom, &prefix, &items, &suffix)?;
    write_atomic(&plugins_js, &updated)?;
    Ok(())
}

/// 启动游戏前自动调用：若目标游戏是 RPG Maker MV/MZ 且已开启「启动自动弹出修改器」，
/// 自动启动本地桥接服务、静默注入零 UI 桥接插件，并弹出 SakuGame 独立置顶修改器窗口。
pub fn prepare_for_launch(
    app: &AppHandle,
    db: &Db,
    bridge: &CheatBridge,
    game_id: i64,
    game_title: &str,
    root: &Path,
) {
    let Ok(cfg) = load_config(db) else {
        return;
    };
    if !cfg.auto_open_on_launch {
        return;
    }
    let Some(engine) = detect_rpgm_js(root) else {
        return;
    };
    let Ok((port, token)) = bridge.ensure_started() else {
        crate::logger::warn("cheat", "启动本地修改器桥接服务失败，跳过自动弹出");
        return;
    };
    if let Err(err) = inject_plugin_files(root, &engine, &cfg, port, &token) {
        crate::logger::warn(
            "cheat",
            &format!("自动注入桥接插件失败 game_id={game_id}: {err}"),
        );
        return;
    }
    bridge.set_active_game(
        game_id,
        game_title.to_string(),
        root.to_path_buf(),
        engine.engine.to_string(),
        &cfg,
    );
    // On Windows WebView2, WebviewWindowBuilder::build() must NOT run synchronously inside a
    // sync Tauri command handler or it deadlocks the UI message loop. Spawn off-thread.
    let app_clone = app.clone();
    let start_collapsed = cfg.start_collapsed;
    std::thread::spawn(move || {
        if let Err(err) = open_overlay_window(&app_clone, start_collapsed) {
            crate::logger::warn("cheat", &format!("弹出独立修改器窗口失败: {err}"));
        }
    });
}

pub fn status(db: &Db, root: &Path) -> AppResult<CheatStatus> {
    let default_cfg = load_config(db)?;
    let Some(engine) = detect_rpgm_js(root) else {
        return Ok(CheatStatus {
            supported: false,
            engine: String::new(),
            js_dir: String::new(),
            installed: false,
            has_backup: false,
            plugin_version: PLUGIN_VERSION.to_string(),
            config: default_cfg,
        });
    };

    let plugin_file = engine.js_dir.join("plugins").join(format!("{PLUGIN_NAME}.js"));
    let plugins_js = engine.js_dir.join("plugins.js");
    let mut registered = false;
    if let Ok(bytes) = fs::read(&plugins_js) {
        if let Ok((_, _, items, _)) = parse_plugins_js(&bytes) {
            registered = has_cheat_entry(&items);
        }
    }

    Ok(CheatStatus {
        supported: true,
        engine: engine.engine.to_string(),
        js_dir: engine.js_dir_rel.to_string(),
        installed: plugin_file.is_file() && registered,
        has_backup: backup_plugins_path(root).is_file(),
        plugin_version: PLUGIN_VERSION.to_string(),
        config: default_cfg,
    })
}

pub fn install(db: &Db, bridge: &CheatBridge, root: &Path, config: CheatConfig) -> AppResult<CheatStatus> {
    let cfg = save_config(db, config)?;
    let engine = detect_rpgm_js(root).ok_or_else(|| {
        AppError::InvalidInput("当前游戏引擎暂不支持实时修改器（目前支持 RPG Maker MV / MZ）".into())
    })?;
    let (port, token) = bridge.ensure_started()?;
    inject_plugin_files(root, &engine, &cfg, port, &token)?;
    status(db, root)
}

pub fn uninstall(db: &Db, root: &Path) -> AppResult<CheatStatus> {
    let engine = detect_rpgm_js(root).ok_or_else(|| {
        AppError::InvalidInput("当前游戏引擎不支持修改器卸载（仅支持 RPG Maker MV / MZ）".into())
    })?;

    let plugin_file = engine.js_dir.join("plugins").join(format!("{PLUGIN_NAME}.js"));
    if plugin_file.is_file() {
        fs::remove_file(&plugin_file)?;
    }

    let plugins_js = engine.js_dir.join("plugins.js");
    let backup = backup_plugins_path(root);
    if backup.is_file() {
        let orig_bytes = fs::read(&backup)?;
        write_atomic(&plugins_js, &orig_bytes)?;
        let _ = fs::remove_file(&backup);
    } else if plugins_js.is_file() {
        let bytes = fs::read(&plugins_js)?;
        if let Ok((bom, prefix, mut items, suffix)) = parse_plugins_js(&bytes) {
            let before = items.len();
            items.retain(|item| item.get("name").and_then(Value::as_str) != Some(PLUGIN_NAME));
            if items.len() != before {
                let cleaned = serialize_plugins_js(bom, &prefix, &items, &suffix)?;
                write_atomic(&plugins_js, &cleaned)?;
            }
        }
    }

    status(db, root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "sakugame-cheat-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn installs_updates_and_restores_mz_plugins_js_byte_exact() {
        let root = temp_root("mz");
        let db = Db::open(&root.join("test.db")).unwrap();
        let bridge = CheatBridge::new();
        let js_dir = root.join("js");
        fs::create_dir_all(js_dir.join("plugins")).unwrap();
        fs::write(js_dir.join("rmmz_core.js"), "// mz").unwrap();

        let original = b"\xEF\xBB\xBF// Generated by RPG Maker.\r\nvar $plugins =\r\n[\r\n  {\"name\":\"Existing\",\"status\":true,\"description\":\"\",\"parameters\":{}}\r\n];\r\n";
        fs::write(js_dir.join("plugins.js"), original).unwrap();

        let st0 = status(&db, &root).unwrap();
        assert!(st0.supported);
        assert_eq!(st0.engine, "mz");
        assert!(!st0.installed);

        let st1 = install(
            &db,
            &bridge,
            &root,
            CheatConfig {
                auto_open_on_launch: true,
                ctrl_speedup: true,
                speed_rate: 5,
                start_collapsed: false,
                auto_minimize_main: true,
                auto_close_cheat_on_exit: false,
            },
        )
        .unwrap();
        assert!(st1.installed);
        assert!(st1.has_backup);
        assert!(js_dir.join("plugins").join("SakuCheat.js").is_file());

        let (_, _, items, _) = parse_plugins_js(&fs::read(js_dir.join("plugins.js")).unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        let injected = items.iter().find(|i| i["name"] == PLUGIN_NAME).unwrap();
        assert!(injected["parameters"]["bridgePort"].as_str().unwrap().parse::<u16>().unwrap() > 0);

        let st3 = uninstall(&db, &root).unwrap();
        assert!(!st3.installed);
        assert!(!st3.has_backup);
        assert!(!js_dir.join("plugins").join("SakuCheat.js").is_file());
        assert_eq!(fs::read(js_dir.join("plugins.js")).unwrap(), original);

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bridge_polls_live_state_and_dispatches_commands() {
        let bridge = CheatBridge::new();
        let (port, token) = bridge.ensure_started().unwrap();
        assert!(port > 0);
        bridge.set_active_game(
            7,
            "Test RPG".into(),
            PathBuf::from("Z:\\GameLibrary\\Test"),
            "mz".into(),
            &CheatConfig::default(),
        );
        bridge
            .enqueue_command(json!({ "type": "setGold", "value": 9999 }))
            .unwrap();

        let payload = serde_json::to_vec(&json!({
            "token": token,
            "ready": true,
            "left_ctrl_held": true,
            "active_speed": 3,
            "gold": 500,
            "map_id": 12,
            "map_name": "王都广场",
            "player_x": 8,
            "player_y": 14,
            "scene_name": "Scene_Map",
            "actors": [{"id": 1, "name": "Hero"}],
            "locks": {"gold": 500, "switches": [{"id": 5, "name": "Flag", "value": true}], "variables": []},
            "toggles": { "ctrlSpeedup": true, "speedRate": 3, "godMode": true, "hpLock": true, "clickTeleport": true },
            "ack_toast": "OK"
        }))
        .unwrap();

        let resp_str = process_poll_payload(&payload, &bridge.inner);
        let resp: Value = serde_json::from_str(&resp_str).unwrap();
        assert_eq!(resp["commands"].as_array().unwrap().len(), 1);
        assert_eq!(resp["commands"][0]["type"], "setGold");

        let snap = bridge.live_snapshot().unwrap();
        assert!(snap.connected);
        assert!(snap.ready);
        assert!(snap.left_ctrl_held);
        assert_eq!(snap.active_speed, 3);
        assert_eq!(snap.gold, 500);
        assert_eq!(snap.map_id, 12);
        assert_eq!(snap.map_name, "王都广场");
        assert_eq!(snap.player_x, 8);
        assert_eq!(snap.player_y, 14);
        assert!(snap.toggles.god_mode);
        assert!(snap.toggles.hp_lock);
        assert!(snap.toggles.click_teleport);
        assert_eq!(snap.locks["gold"], 500);
        assert_eq!(snap.last_toast.as_deref(), Some("OK"));
    }

    #[test]
    fn backs_up_save_files_to_saku_save_backups() {
        let root = temp_root("savebak");
        let save_dir = root.join("save");
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("file1.rmmzsave"), b"save-data-1").unwrap();
        fs::write(save_dir.join("global.rmmzsave"), b"global-data").unwrap();

        let res = backup_saves(&root).unwrap();
        assert_eq!(res.file_count, 2);
        let bak_path = PathBuf::from(&res.backup_dir);
        assert!(bak_path.join("file1.rmmzsave").is_file());
        assert_eq!(fs::read(bak_path.join("file1.rmmzsave")).unwrap(), b"save-data-1");

        let _ = fs::remove_dir_all(&root);
    }
}
