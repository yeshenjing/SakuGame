//! RPG Maker MV/MZ 游戏内实时修改器（可拖动折叠悬浮面板 + 左 Ctrl 加速）注入与卸载管理。
//!
//! 注入前自动备份原始 `plugins.js` 到 `.saku/cheat_backup/plugins.js`，
//! 卸载时 100% 还原并移除 `SakuCheat.js`，对原游戏零残留。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::Db;
use crate::error::{AppError, AppResult};

const CONFIG_KEY: &str = "cheat_config";
const PLUGIN_NAME: &str = "SakuCheat";
const PLUGIN_VERSION: &str = "1.0.0";
const SAKU_CHEAT_JS: &str = include_str!("saku_cheat.js");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CheatConfig {
    pub ctrl_speedup: bool,
    pub speed_rate: u32,
    pub start_collapsed: bool,
}

impl Default for CheatConfig {
    fn default() -> Self {
        Self {
            ctrl_speedup: true,
            speed_rate: 3,
            start_collapsed: false,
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

fn load_config(db: &Db) -> AppResult<CheatConfig> {
    let raw = db.get_setting(CONFIG_KEY)?;
    let mut cfg = raw
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str::<CheatConfig>(s).ok())
        .unwrap_or_default();
    cfg.normalize();
    Ok(cfg)
}

fn save_config(db: &Db, mut cfg: CheatConfig) -> AppResult<CheatConfig> {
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

/// 解析 RPG Maker 的 `plugins.js`，返回 `(bom, prefix, plugins_array, suffix)`。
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

    let parsed: Value = serde_json::from_str(json_slice).map_err(|e| {
        AppError::InvalidInput(format!("解析 plugins.js 插件列表失败: {e}"))
    })?;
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

fn read_installed_config(items: &[Value]) -> Option<CheatConfig> {
    let entry = items
        .iter()
        .find(|item| item.get("name").and_then(Value::as_str) == Some(PLUGIN_NAME))?;
    let params = entry.get("parameters")?.as_object()?;
    let mut cfg = CheatConfig::default();
    if let Some(v) = params.get("ctrlSpeedup").and_then(Value::as_str) {
        cfg.ctrl_speedup = v != "false";
    }
    if let Some(v) = params.get("speedRate").and_then(Value::as_str) {
        if let Ok(n) = v.parse::<u32>() {
            cfg.speed_rate = n;
        }
    }
    if let Some(v) = params.get("startCollapsed").and_then(Value::as_str) {
        cfg.start_collapsed = v == "true";
    }
    cfg.normalize();
    Some(cfg)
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
    let mut active_cfg = default_cfg;
    if let Ok(bytes) = fs::read(&plugins_js) {
        if let Ok((_, _, items, _)) = parse_plugins_js(&bytes) {
            registered = has_cheat_entry(&items);
            if let Some(found) = read_installed_config(&items) {
                active_cfg = found;
            }
        }
    }

    Ok(CheatStatus {
        supported: true,
        engine: engine.engine.to_string(),
        js_dir: engine.js_dir_rel.to_string(),
        installed: plugin_file.is_file() && registered,
        has_backup: backup_plugins_path(root).is_file(),
        plugin_version: PLUGIN_VERSION.to_string(),
        config: active_cfg,
    })
}

pub fn install(db: &Db, root: &Path, config: CheatConfig) -> AppResult<CheatStatus> {
    let cfg = save_config(db, config)?;
    let engine = detect_rpgm_js(root).ok_or_else(|| {
        AppError::InvalidInput("当前游戏引擎暂不支持实时修改器（目前支持 RPG Maker MV / MZ）".into())
    })?;

    let plugins_dir = engine.js_dir.join("plugins");
    fs::create_dir_all(&plugins_dir)?;
    let plugins_js = engine.js_dir.join("plugins.js");
    let orig_bytes = fs::read(&plugins_js)?;
    let (bom, prefix, mut items, suffix) = parse_plugins_js(&orig_bytes)?;

    // Backup pristine plugins.js only once before first injection.
    let backup = backup_plugins_path(root);
    if !backup.is_file() && !has_cheat_entry(&items) {
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&backup, &orig_bytes)?;
    }

    // Write plugin script file atomically.
    let plugin_file = plugins_dir.join(format!("{PLUGIN_NAME}.js"));
    write_atomic(&plugin_file, SAKU_CHEAT_JS.as_bytes())?;

    // Idempotently replace or append SakuCheat entry.
    items.retain(|item| item.get("name").and_then(Value::as_str) != Some(PLUGIN_NAME));
    items.push(json!({
        "name": PLUGIN_NAME,
        "status": true,
        "description": format!("SakuGame 实时修改器 v{PLUGIN_VERSION}"),
        "parameters": {
            "ctrlSpeedup": if cfg.ctrl_speedup { "true" } else { "false" },
            "speedRate": cfg.speed_rate.to_string(),
            "startCollapsed": if cfg.start_collapsed { "true" } else { "false" },
        }
    }));

    let updated = serialize_plugins_js(bom, &prefix, &items, &suffix)?;
    write_atomic(&plugins_js, &updated)?;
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
            &root,
            CheatConfig {
                ctrl_speedup: true,
                speed_rate: 5,
                start_collapsed: false,
            },
        )
        .unwrap();
        assert!(st1.installed);
        assert!(st1.has_backup);
        assert_eq!(st1.config.speed_rate, 5);
        assert!(js_dir.join("plugins").join("SakuCheat.js").is_file());

        // Re-install with different speed should update idempotently without duplicating entry.
        let st2 = install(
            &db,
            &root,
            CheatConfig {
                ctrl_speedup: true,
                speed_rate: 10,
                start_collapsed: true,
            },
        )
        .unwrap();
        assert!(st2.installed);
        assert_eq!(st2.config.speed_rate, 10);
        assert!(st2.config.start_collapsed);
        let (_, _, items, _) = parse_plugins_js(&fs::read(js_dir.join("plugins.js")).unwrap()).unwrap();
        assert_eq!(items.len(), 2);

        // Uninstall must restore plugins.js byte-for-byte and remove SakuCheat.js.
        let st3 = uninstall(&db, &root).unwrap();
        assert!(!st3.installed);
        assert!(!st3.has_backup);
        assert!(!js_dir.join("plugins").join("SakuCheat.js").is_file());
        assert_eq!(fs::read(js_dir.join("plugins.js")).unwrap(), original);

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_mv_plugins_dir() {
        let root = temp_root("mv");
        let db = Db::open(&root.join("test.db")).unwrap();
        let js_dir = root.join("www").join("js");
        fs::create_dir_all(&js_dir).unwrap();
        fs::write(js_dir.join("rpg_core.js"), "// mv").unwrap();
        fs::write(js_dir.join("plugins.js"), "var $plugins = [];").unwrap();

        let st = status(&db, &root).unwrap();
        assert!(st.supported);
        assert_eq!(st.engine, "mv");
        assert_eq!(st.js_dir, "www/js");

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }
}
