//! RPG Maker MV/MZ/VX Ace 独立修改器窗口 + 本地桥接服务 + 自动安全注入/卸载。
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
const SAKU_CHEAT_RB: &str = include_str!("saku_cheat.rb");
const VXACE_SAKU_SCRIPT_ID: i32 = 990_002;
const VXACE_SAKU_SCRIPT_NAME: &str = "SakuCheat";
const VXACE_SCRIPTS_INI_VALUE: &str = ".saku\\SakuScripts.rvdata2";
const VXACE_DEFAULT_SCRIPTS_INI_VALUE: &str = "Data\\Scripts.rvdata2";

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

        let ipc_inner = self.inner.clone();
        std::thread::spawn(move || {
            run_vxace_file_ipc_loop(ipc_inner);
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

/// 将一次状态上报写入 `BridgeInner`（不触碰 `pending_commands`），token 不匹配返回 `false`。
fn apply_poll_state(parsed: &Value, inner: &Arc<Mutex<BridgeInner>>) -> bool {
    let Ok(mut guard) = inner.lock() else {
        return false;
    };
    let incoming_token = parsed.get("token").and_then(Value::as_str).unwrap_or("");
    if !guard.token.is_empty() && incoming_token != guard.token {
        return false;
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
    true
}

fn drain_pending_commands(inner: &Arc<Mutex<BridgeInner>>) -> Vec<Value> {
    match inner.lock() {
        Ok(mut guard) => guard.pending_commands.drain(..).collect(),
        Err(_) => Vec::new(),
    }
}

fn process_poll_payload(body: &[u8], inner: &Arc<Mutex<BridgeInner>>) -> String {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return "{\"commands\":[]}".to_string(),
    };
    if !apply_poll_state(&parsed, inner) {
        return "{\"commands\":[]}".to_string();
    }
    let commands = drain_pending_commands(inner);
    serde_json::to_string(&json!({ "commands": commands }))
        .unwrap_or_else(|_| "{\"commands\":[]}".to_string())
}

fn escape_tsv_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

/// 将当前实时译文映射转成 `translations.tsv`（每行 `escaped_src\tescaped_dst\n`）。
fn write_vxace_translations_tsv(root: &Path) -> AppResult<()> {
    let payload = build_live_translation_payload(root);
    let mut out = String::new();
    if let Some(map) = payload.get("map").and_then(Value::as_object) {
        for (src, dst) in map {
            let Some(dst) = dst.as_str() else {
                continue;
            };
            out.push_str(&escape_tsv_field(src));
            out.push('\t');
            out.push_str(&escape_tsv_field(dst));
            out.push('\n');
        }
    }
    write_atomic(
        &root
            .join(".saku")
            .join("cheat_ipc")
            .join("translations.tsv"),
        out.as_bytes(),
    )
}

/// VX Ace 文件 IPC 守护线程：轮询 `.saku/cheat_ipc/state.json` 并把 `pending_commands`
/// 原子写入 `.saku/cheat_ipc/cmd.json` 供游戏内 Ruby 脚本消费。
fn run_vxace_file_ipc_loop(inner: Arc<Mutex<BridgeInner>>) {
    let mut last_state: Option<(PathBuf, std::time::SystemTime, u64)> = None;
    let mut cmd_seq: u64 = 0;
    loop {
        let active_root = match inner.lock() {
            Ok(guard) if guard.engine == "vxace" => guard.game_root.clone(),
            _ => None,
        };
        let Some(root) = active_root else {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        };

        let ipc_dir = root.join(".saku").join("cheat_ipc");
        let state_path = ipc_dir.join("state.json");
        if let Ok(meta) = fs::metadata(&state_path) {
            let fingerprint = (
                state_path.clone(),
                meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
                meta.len(),
            );
            if last_state.as_ref() != Some(&fingerprint) {
                if let Ok(bytes) = fs::read(&state_path) {
                    if let Ok(parsed) = serde_json::from_slice::<Value>(&bytes) {
                        apply_poll_state(&parsed, &inner);
                        last_state = Some(fingerprint);
                    }
                }
            }
        } else {
            last_state = None;
        }

        let commands = drain_pending_commands(&inner);
        if !commands.is_empty() {
            let needs_translations = commands.iter().any(|cmd| {
                cmd.get("type").and_then(Value::as_str) == Some("reloadTranslations")
            });
            if needs_translations {
                let _ = write_vxace_translations_tsv(&root);
            }
            cmd_seq = cmd_seq.wrapping_add(1);
            let payload = json!({ "seq": cmd_seq, "commands": commands });
            if let Ok(bytes) = serde_json::to_vec(&payload) {
                let _ = write_atomic(&ipc_dir.join("cmd.json"), &bytes);
            }
        }

        std::thread::sleep(Duration::from_millis(120));
    }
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
    } else if crate::rgss3::is_vxace_root(root) {
        Some(root.to_path_buf())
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
    let root_as_save_dir = save_dir == root;
    let mut count = 0usize;
    for entry in fs::read_dir(&save_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        if root_as_save_dir {
            let lower = name.to_string_lossy().to_ascii_lowercase();
            if !lower.starts_with("save") || !lower.ends_with(".rvdata2") {
                continue;
            }
        }
        fs::copy(&path, dst_dir.join(name))?;
        count += 1;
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
// RPG Maker MV/MZ plugins.js + VX Ace Game.ini Injection & Byte-Exact Restore
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CheatEngineInfo {
    engine: &'static str,
    js_dir_rel: &'static str,
    js_dir: PathBuf,
}

fn detect_rpgm_js(root: &Path) -> Option<CheatEngineInfo> {
    let mz_js = root.join("js");
    let mv_js = root.join("www").join("js");
    let mz_plugins = mz_js.join("plugins.js").is_file();
    let mv_plugins = mv_js.join("plugins.js").is_file();
    let mz_marker = mz_js.join("rmmz_core.js").is_file();
    let mv_marker = mv_js.join("rpg_core.js").is_file();

    if mz_plugins && mz_marker {
        Some(CheatEngineInfo {
            engine: "mz",
            js_dir_rel: "js",
            js_dir: mz_js,
        })
    } else if mv_plugins && mv_marker {
        Some(CheatEngineInfo {
            engine: "mv",
            js_dir_rel: "www/js",
            js_dir: mv_js,
        })
    } else if mz_plugins {
        Some(CheatEngineInfo {
            engine: "mz",
            js_dir_rel: "js",
            js_dir: mz_js,
        })
    } else if mv_plugins {
        Some(CheatEngineInfo {
            engine: "mv",
            js_dir_rel: "www/js",
            js_dir: mv_js,
        })
    } else if crate::rgss3::is_vxace_root(root)
        && root.join("Game.ini").is_file()
        && !root.join("Game.rgss3a").is_file()
    {
        // RGSS301.dll 在存在 Game.rgss3a 时会强制从加密包内加载 Scripts，
        // 仅对已解包（无 Game.rgss3a）的 VX Ace 游戏启用零侵入脚本注入，避免误改 Game.ini 导致无法启动。
        Some(CheatEngineInfo {
            engine: "vxace",
            js_dir_rel: "Data",
            js_dir: root.join("Data"),
        })
    } else {
        None
    }
}

fn backup_plugins_path(root: &Path) -> PathBuf {
    root.join(".saku").join("cheat_backup").join("plugins.js")
}

fn backup_game_ini_path(root: &Path) -> PathBuf {
    root.join(".saku").join("cheat_backup").join("Game.ini")
}

fn vxace_scripts_path(root: &Path) -> PathBuf {
    root.join(".saku").join("SakuScripts.rvdata2")
}

fn vxace_ipc_dir(root: &Path) -> PathBuf {
    root.join(".saku").join("cheat_ipc")
}

struct IniLine {
    start: usize,
    content_end: usize,
    end: usize,
}

fn ini_lines(raw: &[u8]) -> Vec<IniLine> {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    while offset < raw.len() {
        let start = offset;
        let mut line_end = offset;
        while line_end < raw.len() && raw[line_end] != b'\n' {
            line_end += 1;
        }
        let mut content_end = line_end;
        if content_end > start && raw[content_end - 1] == b'\r' {
            content_end -= 1;
        }
        let end = if line_end < raw.len() {
            line_end + 1
        } else {
            line_end
        };
        lines.push(IniLine {
            start,
            content_end,
            end,
        });
        offset = end;
    }
    lines
}

fn ini_line_content<'a>(raw: &'a [u8], line: &IniLine) -> &'a [u8] {
    let content = &raw[line.start..line.content_end];
    if line.start == 0 && content.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &content[3..]
    } else {
        content
    }
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let mut start = 0usize;
    let mut end = bytes.len();
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    &bytes[start..end]
}

/// 纯字节级改写 `Game.ini`：只替换（忽略大小写）以 `scripts=` 开头的行，完整保留其它行原始字节
/// （例如 Shift-JIS 编码的 `Title=`）与行尾；若不存在 `Scripts=` 行，则在 `[Game]` 段末尾或文件末尾追加。
fn rewrite_game_ini_scripts(raw: &[u8], new_scripts: &str) -> Vec<u8> {
    let lines = ini_lines(raw);
    let mut out = Vec::with_capacity(raw.len() + new_scripts.len() + 32);
    let mut replaced = false;
    for line in &lines {
        let content = ini_line_content(raw, line);
        if content.len() >= 8 && content[..8].eq_ignore_ascii_case(b"scripts=") {
            if line.start == 0 && raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
                out.extend_from_slice(&raw[..3]);
            }
            out.extend_from_slice(b"Scripts=");
            out.extend_from_slice(new_scripts.as_bytes());
            out.extend_from_slice(&raw[line.content_end..line.end]);
            replaced = true;
        } else {
            out.extend_from_slice(&raw[line.start..line.end]);
        }
    }
    if replaced {
        return out;
    }

    let eol: &[u8] = if raw.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut insert_at = raw.len();
    let mut in_game_section = false;
    for line in &lines {
        let trimmed = trim_ascii(ini_line_content(raw, line));
        let is_section = trimmed.len() >= 2 && trimmed[0] == b'[' && trimmed[trimmed.len() - 1] == b']';
        if is_section {
            if in_game_section {
                insert_at = line.start;
                break;
            }
            if trimmed.eq_ignore_ascii_case(b"[Game]") {
                in_game_section = true;
            }
        }
    }

    let mut out = Vec::with_capacity(raw.len() + new_scripts.len() + 32);
    out.extend_from_slice(&raw[..insert_at]);
    if insert_at > 0 && raw[insert_at - 1] != b'\n' {
        out.extend_from_slice(eol);
    }
    out.extend_from_slice(b"Scripts=");
    out.extend_from_slice(new_scripts.as_bytes());
    out.extend_from_slice(eol);
    out.extend_from_slice(&raw[insert_at..]);
    out
}

fn game_ini_points_to_saku(raw: &[u8]) -> bool {
    ini_lines(raw).iter().any(|line| {
        let content = ini_line_content(raw, line);
        content.len() >= 8
            && content[..8].eq_ignore_ascii_case(b"scripts=")
            && trim_ascii(&content[8..]).eq_ignore_ascii_case(VXACE_SCRIPTS_INI_VALUE.as_bytes())
    })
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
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
    engine: &CheatEngineInfo,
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

/// 将 `SakuCheat` Ruby 脚本注入 `.saku/SakuScripts.rvdata2`，把 `Game.ini` 的 `Scripts=`
/// 指向它（字节级保留其它行），并准备文件 IPC 目录与初始译文。
fn inject_vxace_files(root: &Path, cfg: &CheatConfig, session_token: &str) -> AppResult<()> {
    let game_ini = root.join("Game.ini");
    let orig_bytes = fs::read(&game_ini)?;

    let backup = backup_game_ini_path(root);
    if !backup.is_file() && !game_ini_points_to_saku(&orig_bytes) {
        write_atomic(&backup, &orig_bytes)?;
    }

    let rendered_rb = SAKU_CHEAT_RB
        .replace("__SAKU_TOKEN__", session_token)
        .replace(
            "__SAKU_CTRL_SPEEDUP__",
            if cfg.ctrl_speedup { "true" } else { "false" },
        )
        .replace("__SAKU_SPEED_RATE__", &cfg.speed_rate.to_string());
    let scripts_bytes = crate::rgss3::build_injected_scripts_rvdata2(
        root,
        &[(VXACE_SAKU_SCRIPT_ID, VXACE_SAKU_SCRIPT_NAME, &rendered_rb)],
    )?;
    write_atomic(&vxace_scripts_path(root), &scripts_bytes)?;

    let rewritten = rewrite_game_ini_scripts(&orig_bytes, VXACE_SCRIPTS_INI_VALUE);
    write_atomic(&game_ini, &rewritten)?;

    let ipc_dir = vxace_ipc_dir(root);
    fs::create_dir_all(&ipc_dir)?;
    for name in ["state.json", "cmd.json"] {
        let path = ipc_dir.join(name);
        if path.is_file() {
            fs::remove_file(&path)?;
        }
    }
    write_vxace_translations_tsv(root)?;
    Ok(())
}

/// 启动游戏前自动调用：若目标游戏是 RPG Maker MV/MZ/VX Ace 且已开启「启动自动弹出修改器」，
/// 自动启动本地桥接服务、静默注入零 UI 桥接脚本，并弹出 SakuGame 独立置顶修改器窗口。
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
    let inject_result = if engine.engine == "vxace" {
        inject_vxace_files(root, &cfg, &token)
    } else {
        inject_plugin_files(root, &engine, &cfg, port, &token)
    };
    if let Err(err) = inject_result {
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

    if engine.engine == "vxace" {
        let scripts_installed = vxace_scripts_path(root).is_file();
        let ini_points_to_saku = fs::read(root.join("Game.ini"))
            .map(|bytes| game_ini_points_to_saku(&bytes))
            .unwrap_or(false);
        return Ok(CheatStatus {
            supported: true,
            engine: engine.engine.to_string(),
            js_dir: engine.js_dir_rel.to_string(),
            installed: scripts_installed && ini_points_to_saku,
            has_backup: backup_game_ini_path(root).is_file(),
            plugin_version: PLUGIN_VERSION.to_string(),
            config: default_cfg,
        });
    }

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
        AppError::InvalidInput("当前游戏引擎暂不支持实时修改器（目前支持 RPG Maker MV / MZ / VX Ace）".into())
    })?;
    let (port, token) = bridge.ensure_started()?;
    if engine.engine == "vxace" {
        inject_vxace_files(root, &cfg, &token)?;
    } else {
        inject_plugin_files(root, &engine, &cfg, port, &token)?;
    }
    status(db, root)
}

pub fn uninstall(db: &Db, root: &Path) -> AppResult<CheatStatus> {
    let engine = detect_rpgm_js(root).ok_or_else(|| {
        AppError::InvalidInput(
            "当前游戏引擎不支持修改器卸载（仅支持 RPG Maker MV / MZ / VX Ace）".into(),
        )
    })?;

    if engine.engine == "vxace" {
        let scripts_path = vxace_scripts_path(root);
        if scripts_path.is_file() {
            fs::remove_file(&scripts_path)?;
        }
        let ipc_dir = vxace_ipc_dir(root);
        if ipc_dir.is_dir() {
            fs::remove_dir_all(&ipc_dir)?;
        }
        let game_ini = root.join("Game.ini");
        let backup = backup_game_ini_path(root);
        if backup.is_file() {
            let orig_bytes = fs::read(&backup)?;
            write_atomic(&game_ini, &orig_bytes)?;
            let _ = fs::remove_file(&backup);
        } else if game_ini.is_file() {
            let bytes = fs::read(&game_ini)?;
            let restored = rewrite_game_ini_scripts(&bytes, VXACE_DEFAULT_SCRIPTS_INI_VALUE);
            write_atomic(&game_ini, &restored)?;
        }
        return status(db, root);
    }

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
    use crate::rgss3::{MarshalDoc, MarshalObj, MarshalValue};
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

    fn minimal_scripts_rvdata2() -> Vec<u8> {
        let mut doc = MarshalDoc {
            symbols: Vec::new(),
            objects: Vec::new(),
            root: MarshalValue::Nil,
        };
        let name_id = doc.objects.len();
        doc.objects.push(MarshalObj::String {
            bytes: b"Main".to_vec(),
            ivars: Vec::new(),
        });
        let code_id = doc.objects.len();
        doc.objects.push(MarshalObj::String {
            bytes: b"Main".to_vec(),
            ivars: Vec::new(),
        });
        let item_id = doc.objects.len();
        doc.objects.push(MarshalObj::Array {
            items: vec![
                MarshalValue::Fixnum(1),
                MarshalValue::ObjRef(name_id),
                MarshalValue::ObjRef(code_id),
            ],
            ivars: Vec::new(),
        });
        let root_id = doc.objects.len();
        doc.objects.push(MarshalObj::Array {
            items: vec![MarshalValue::ObjRef(item_id)],
            ivars: Vec::new(),
        });
        doc.root = MarshalValue::ObjRef(root_id);
        doc.serialize().unwrap()
    }

    fn script_id_name_pairs(doc: &MarshalDoc) -> Vec<(i32, String)> {
        let MarshalValue::ObjRef(root_id) = doc.root else {
            return Vec::new();
        };
        let MarshalObj::Array { items, .. } = &doc.objects[root_id] else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| {
                let MarshalValue::ObjRef(item_id) = item else {
                    return None;
                };
                let MarshalObj::Array { items, .. } = &doc.objects[*item_id] else {
                    return None;
                };
                let id = match items.first() {
                    Some(MarshalValue::Fixnum(id)) => *id,
                    _ => -1,
                };
                let name = match items.get(1) {
                    Some(MarshalValue::ObjRef(name_id)) => match &doc.objects[*name_id] {
                        MarshalObj::String { bytes, .. } => {
                            String::from_utf8_lossy(bytes).to_string()
                        }
                        _ => String::new(),
                    },
                    _ => String::new(),
                };
                Some((id, name))
            })
            .collect()
    }

    #[test]
    fn vxace_injects_game_ini_preserving_shift_jis_and_restores_byte_exact() {
        let root = temp_root("vxace-ini");
        let db = Db::open(&root.join("test.db")).unwrap();
        let data_dir = root.join("Data");
        fs::create_dir_all(&data_dir).unwrap();
        // Shift-JIS 编码的日文 Title=（0x83 0x52 ...），必须逐字节保留。
        let original_ini = b"[Game]\r\nTitle=\x83\x52\x83\x50\x83\x63\x83\x42\x81\x5b\x83\x8bVX Ace\r\nScripts=Data\\Scripts.rvdata2\r\nRTP=RPGVXAce\r\n".to_vec();
        fs::write(root.join("Game.ini"), &original_ini).unwrap();
        fs::write(data_dir.join("System.rvdata2"), b"dummy").unwrap();
        fs::write(data_dir.join("Scripts.rvdata2"), minimal_scripts_rvdata2()).unwrap();
        fs::create_dir_all(root.join(".saku").join("translations")).unwrap();
        fs::write(
            root.join(".saku").join("translations").join("zh-CN.json"),
            br#"{"entries":[{"source":"a\tb","target":"x\\y"}]}"#,
        )
        .unwrap();

        let cfg = CheatConfig {
            ctrl_speedup: true,
            speed_rate: 5,
            ..CheatConfig::default()
        };
        inject_vxace_files(&root, &cfg, "token-abc").unwrap();

        let backup = backup_game_ini_path(&root);
        assert_eq!(fs::read(&backup).unwrap(), original_ini);
        let injected_ini = fs::read(root.join("Game.ini")).unwrap();
        assert!(injected_ini
            .windows(b"Title=\x83\x52\x83\x50\x83\x63\x83\x42\x81\x5b\x83\x8bVX Ace".len())
            .any(|w| w == b"Title=\x83\x52\x83\x50\x83\x63\x83\x42\x81\x5b\x83\x8bVX Ace"));
        assert!(injected_ini
            .windows(b"Scripts=.saku\\SakuScripts.rvdata2\r\n".len())
            .any(|w| w == b"Scripts=.saku\\SakuScripts.rvdata2\r\n"));

        let scripts = fs::read(vxace_scripts_path(&root)).unwrap();
        let doc = MarshalDoc::parse(&scripts).unwrap();
        assert_eq!(
            script_id_name_pairs(&doc),
            vec![
                (VXACE_SAKU_SCRIPT_ID, VXACE_SAKU_SCRIPT_NAME.to_string()),
                (1, "Main".to_string()),
            ]
        );

        let ipc_dir = vxace_ipc_dir(&root);
        assert!(!ipc_dir.join("state.json").exists());
        assert!(!ipc_dir.join("cmd.json").exists());
        assert_eq!(
            fs::read(ipc_dir.join("translations.tsv")).unwrap(),
            b"a\\tb\tx\\\\y\n".to_vec()
        );

        let st = uninstall(&db, &root).unwrap();
        assert!(!st.installed);
        assert!(!st.has_backup);
        assert_eq!(st.engine, "vxace");
        assert_eq!(fs::read(root.join("Game.ini")).unwrap(), original_ini);
        assert!(!backup.exists());
        assert!(!vxace_scripts_path(&root).exists());
        assert!(!ipc_dir.exists());

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn vxace_backs_up_only_save_rvdata2_files() {
        let root = temp_root("vxace-save");
        fs::create_dir_all(root.join("Data")).unwrap();
        fs::write(root.join("Data").join("System.rvdata2"), b"dummy").unwrap();
        fs::write(root.join("Save01.rvdata2"), b"save-1").unwrap();
        fs::write(root.join("save99.RVDATA2"), b"save-2").unwrap();
        fs::write(root.join("other.rvdata2"), b"other").unwrap();
        fs::write(root.join("Game.exe"), b"exe").unwrap();
        fs::write(root.join("Game.rgss3a"), b"archive").unwrap();

        let res = backup_saves(&root).unwrap();
        assert_eq!(res.file_count, 2);
        let bak = PathBuf::from(&res.backup_dir);
        assert!(bak.join("Save01.rvdata2").is_file());
        assert!(bak.join("save99.RVDATA2").is_file());
        assert!(!bak.join("Game.exe").exists());
        assert!(!bak.join("Game.rgss3a").exists());
        assert!(!bak.join("other.rvdata2").exists());

        let _ = fs::remove_dir_all(&root);
    }
}
