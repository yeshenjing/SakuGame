//! RPG Maker MV/MZ 文本翻译支持。
//!
//! 翻译工程保存在游戏目录的 `.saku/translations/<target_lang>.json`，
//! 应用翻译前会自动把游戏原始数据备份到 `.saku/backups/<target_lang>/`。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::metadata;

const CONFIG_KEY: &str = "translation_config";
const PROJECT_VERSION: u32 = 1;
const DEFAULT_BATCH_SIZE: usize = 20;
const CLIENT_TIMEOUT_SECS: u64 = 300;

const DATABASE_FILES: &[&str] = &[
    "Actors.json",
    "Classes.json",
    "Skills.json",
    "Items.json",
    "Weapons.json",
    "Armors.json",
    "Enemies.json",
    "States.json",
    "CommonEvents.json",
    "Troops.json",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslationConfig {
    pub provider: String,
    pub target_lang: String,
    pub source_lang: String,
    pub batch_size: usize,
    pub local_base_url: String,
    pub local_model: String,
    pub local_api_key: String,
    pub online_base_url: String,
    pub online_model: String,
    pub online_api_key: String,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            provider: "local".to_string(),
            target_lang: "zh-CN".to_string(),
            source_lang: "auto".to_string(),
            batch_size: DEFAULT_BATCH_SIZE,
            local_base_url: "http://127.0.0.1:11434/v1".to_string(),
            local_model: "qwen2.5vl:7b".to_string(),
            local_api_key: String::new(),
            online_base_url: "https://api.deepseek.com/v1".to_string(),
            online_model: "deepseek-chat".to_string(),
            online_api_key: String::new(),
        }
    }
}

impl TranslationConfig {
    pub fn normalize(&mut self) {
        self.provider = match self.provider.trim().to_ascii_lowercase().as_str() {
            "online" => "online".to_string(),
            "bing" | "microsoft" => "bing".to_string(),
            _ => "local".to_string(),
        };
        self.target_lang = self.target_lang.trim().to_string();
        if self.target_lang.is_empty() {
            self.target_lang = "zh-CN".to_string();
        }
        self.source_lang = self.source_lang.trim().to_string();
        if self.source_lang.is_empty() {
            self.source_lang = "auto".to_string();
        }
        if self.batch_size == 0 {
            self.batch_size = DEFAULT_BATCH_SIZE;
        }
        self.batch_size = self.batch_size.clamp(1, 100);
        self.local_base_url = normalize_url(&self.local_base_url, "http://127.0.0.1:11434/v1");
        self.online_base_url = normalize_url(&self.online_base_url, "https://api.deepseek.com/v1");
        self.local_model = normalize_text(&self.local_model, "qwen2.5vl:7b");
        self.online_model = normalize_text(&self.online_model, "deepseek-chat");
        self.local_api_key = self.local_api_key.trim().to_string();
        self.online_api_key = self.online_api_key.trim().to_string();
    }

    fn active(&self) -> (&str, &str, &str) {
        if self.provider == "online" {
            (
                &self.online_base_url,
                &self.online_model,
                &self.online_api_key,
            )
        } else {
            (
                &self.local_base_url,
                &self.local_model,
                &self.local_api_key,
            )
        }
    }
}

fn normalize_text(value: &str, default: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        default.to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_url(value: &str, default: &str) -> String {
    let trimmed = value.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        default.to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationEntry {
    pub file: String,
    pub pointer: String,
    pub source: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationProject {
    #[serde(default = "project_version")]
    pub version: u32,
    pub engine: String,
    pub target_lang: String,
    pub data_dir: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub applied_at: Option<String>,
    #[serde(default)]
    pub entries: Vec<TranslationEntry>,
}

fn project_version() -> u32 {
    PROJECT_VERSION
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationStatus {
    pub supported: bool,
    pub engine: String,
    pub data_dir: String,
    pub target_lang: String,
    pub project_path: String,
    pub total: usize,
    pub translated: usize,
    pub pending: usize,
    pub applied: bool,
    pub applied_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationBatchResult {
    pub batch: usize,
    pub translated: usize,
    pub remaining: usize,
    pub total: usize,
    pub status: TranslationStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationImportResult {
    pub file: String,
    pub total_mtool: usize,
    pub usable: usize,
    pub matched: usize,
    pub updated: usize,
    pub skipped: usize,
    pub status: TranslationStatus,
}

#[derive(Debug, Clone)]
struct EngineInfo {
    engine: &'static str,
    data_dir_rel: &'static str,
    data_dir: PathBuf,
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

fn validate_language(lang: &str) -> AppResult<()> {
    if lang.len() < 2
        || lang.len() > 20
        || !lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::InvalidInput(format!("语言代码不合法：{lang}")));
    }
    Ok(())
}

fn validate_config(cfg: &TranslationConfig) -> AppResult<()> {
    if !matches!(cfg.provider.as_str(), "local" | "online" | "bing") {
        return Err(AppError::InvalidInput("翻译接口类型必须是 local、online 或 bing".into()));
    }
    validate_language(&cfg.target_lang)?;
    if cfg.batch_size == 0 || cfg.batch_size > 100 {
        return Err(AppError::InvalidInput("每批条数必须在 1 到 100 之间".into()));
    }
    if cfg.provider != "bing" {
        let (base, model, _) = cfg.active();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(AppError::InvalidInput("翻译接口地址必须以 http:// 或 https:// 开头".into()));
        }
        if model.trim().is_empty() {
            return Err(AppError::InvalidInput("翻译模型不能为空".into()));
        }
    }
    Ok(())
}

pub fn load_config(db: &Db) -> AppResult<TranslationConfig> {
    let raw = db.get_setting(CONFIG_KEY)?;
    let mut cfg = raw
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str::<TranslationConfig>(s).ok())
        .unwrap_or_default();
    cfg.normalize();
    Ok(cfg)
}

pub fn save_config(db: &Db, mut cfg: TranslationConfig) -> AppResult<TranslationConfig> {
    cfg.normalize();
    validate_config(&cfg)?;
    let raw = serde_json::to_string(&cfg)
        .map_err(|e| AppError::Internal(format!("保存翻译配置失败: {e}")))?;
    db.set_setting(CONFIG_KEY, &raw)?;
    Ok(cfg)
}

fn detect_engine(root: &Path) -> Option<EngineInfo> {
    let mz_data = root.join("data");
    let mv_data = root.join("www").join("data");
    let mz_has = mz_data.join("System.json").is_file();
    let mv_has = mv_data.join("System.json").is_file();
    let mz_marker = root.join("js").join("rmmz_core.js").is_file();
    let mv_marker = root.join("www").join("js").join("rpg_core.js").is_file();

    if mz_has && mz_marker {
        Some(EngineInfo {
            engine: "mz",
            data_dir_rel: "data",
            data_dir: mz_data,
        })
    } else if mv_has && mv_marker {
        Some(EngineInfo {
            engine: "mv",
            data_dir_rel: "www/data",
            data_dir: mv_data,
        })
    } else if mz_has {
        Some(EngineInfo {
            engine: "mz",
            data_dir_rel: "data",
            data_dir: mz_data,
        })
    } else if mv_has {
        Some(EngineInfo {
            engine: "mv",
            data_dir_rel: "www/data",
            data_dir: mv_data,
        })
    } else {
        None
    }
}

fn saku_dir(root: &Path) -> PathBuf {
    root.join(".saku")
}

fn project_path(root: &Path, target_lang: &str) -> AppResult<PathBuf> {
    validate_language(target_lang)?;
    Ok(saku_dir(root)
        .join("translations")
        .join(format!("{target_lang}.json")))
}

fn backup_dir(root: &Path, target_lang: &str) -> AppResult<PathBuf> {
    validate_language(target_lang)?;
    Ok(saku_dir(root).join("backups").join(target_lang))
}

fn load_project_optional(root: &Path, target_lang: &str) -> AppResult<Option<TranslationProject>> {
    let path = project_path(root, target_lang)?;
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)?;
    let project: TranslationProject = serde_json::from_str(&text).map_err(|e| {
        AppError::InvalidInput(format!("翻译工程文件损坏 {}: {e}", path.display()))
    })?;
    Ok(Some(project))
}

fn load_project(root: &Path, target_lang: &str) -> AppResult<TranslationProject> {
    load_project_optional(root, target_lang)?
        .ok_or_else(|| AppError::InvalidInput("尚未提取文本，请先点击“提取文本”".to_string()))
}

fn save_project(root: &Path, project: &TranslationProject) -> AppResult<()> {
    let path = project_path(root, &project.target_lang)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(project)
        .map_err(|e| AppError::Internal(format!("保存翻译工程失败: {e}")))?;
    fs::write(&path, text)?;
    Ok(())
}

fn make_status(
    root: &Path,
    target_lang: &str,
    engine: Option<&EngineInfo>,
    project: Option<&TranslationProject>,
) -> AppResult<TranslationStatus> {
    let path = project_path(root, target_lang)?;
    let total = project.map(|p| p.entries.len()).unwrap_or(0);
    let translated = project
        .map(|p| {
            p.entries
                .iter()
                .filter(|e| !e.target.trim().is_empty())
                .count()
        })
        .unwrap_or(0);
    let engine_name = engine
        .map(|e| e.engine.to_string())
        .or_else(|| project.map(|p| p.engine.clone()))
        .unwrap_or_default();
    let data_dir = engine
        .map(|e| e.data_dir_rel.to_string())
        .or_else(|| project.map(|p| p.data_dir.clone()))
        .unwrap_or_default();
    Ok(TranslationStatus {
        supported: engine.is_some(),
        engine: engine_name,
        data_dir,
        target_lang: target_lang.to_string(),
        project_path: path.to_string_lossy().to_string(),
        total,
        translated,
        pending: total.saturating_sub(translated),
        applied: project.and_then(|p| p.applied_at.as_ref()).is_some(),
        applied_at: project.and_then(|p| p.applied_at.clone()),
    })
}

pub fn status(db: &Db, root: &Path) -> AppResult<TranslationStatus> {
    let cfg = load_config(db)?;
    let engine = detect_engine(root);
    let project = load_project_optional(root, &cfg.target_lang)?;
    make_status(root, &cfg.target_lang, engine.as_ref(), project.as_ref())
}

fn read_json_file(path: &Path) -> AppResult<(Value, bool)> {
    let bytes = fs::read(path)?;
    let (bom, data) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (true, &bytes[3..])
    } else {
        (false, &bytes[..])
    };
    let value: Value = serde_json::from_slice(data).map_err(|e| {
        AppError::InvalidInput(format!("解析 JSON 失败 {}: {e}", path.display()))
    })?;
    Ok((value, bom))
}

fn serialize_json_bytes(value: &Value, bom: bool) -> AppResult<Vec<u8>> {
    let mut bytes = Vec::new();
    if bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    serde_json::to_writer(&mut bytes, value)
        .map_err(|e| AppError::Internal(format!("序列化 JSON 失败: {e}")))?;
    Ok(bytes)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.json");
    let temp = path.with_file_name(format!(".{name}.saku-tmp"));
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)?;
    Ok(())
}

fn escape_segment(value: &str) -> String {
    value.replace('~', "~0").replace('/', "~1")
}

fn unescape_segment(value: &str) -> String {
    value.replace("~1", "/").replace("~0", "~")
}

fn pointer(base: &str, segment: &str) -> String {
    format!("{base}/{}", escape_segment(segment))
}

fn pointer_segments(pointer: &str) -> Option<Vec<String>> {
    let rest = pointer.strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    Some(rest.split('/').map(unescape_segment).collect())
}

fn set_pointer(root: &mut Value, path: &str, value: Value) -> bool {
    let Some(segments) = pointer_segments(path) else {
        return false;
    };
    if segments.is_empty() {
        return false;
    }
    let mut current = root;
    for segment in &segments[..segments.len() - 1] {
        current = match current {
            Value::Object(map) => match map.get_mut(segment) {
                Some(next) => next,
                None => return false,
            },
            Value::Array(items) => {
                let Ok(index) = segment.parse::<usize>() else {
                    return false;
                };
                match items.get_mut(index) {
                    Some(next) => next,
                    None => return false,
                }
            }
            _ => return false,
        };
    }
    let last = &segments[segments.len() - 1];
    match current {
        Value::Object(map) => {
            if !map.contains_key(last) {
                return false;
            }
            map.insert(last.clone(), value);
            true
        }
        Value::Array(items) => {
            let Ok(index) = last.parse::<usize>() else {
                return false;
            };
            match items.get_mut(index) {
                Some(slot) => {
                    *slot = value;
                    true
                }
                None => false,
            }
        }
        _ => false,
    }
}

fn is_translatable_text(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty() && trimmed.chars().any(|c| c.is_alphanumeric())
}

fn push_entry(
    out: &mut Vec<TranslationEntry>,
    file: &str,
    pointer_path: String,
    value: &Value,
    kind: &str,
) {
    if let Some(text) = value.as_str() {
        if is_translatable_text(text) {
            out.push(TranslationEntry {
                file: file.to_string(),
                pointer: pointer_path,
                source: text.to_string(),
                target: String::new(),
                kind: kind.to_string(),
            });
        }
    }
}

fn collect_string_values(
    out: &mut Vec<TranslationEntry>,
    file: &str,
    base: &str,
    value: &Value,
    kind: &str,
) {
    match value {
        Value::String(_) => push_entry(out, file, base.to_string(), value, kind),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                collect_string_values(out, file, &format!("{base}/{index}"), item, kind);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                collect_string_values(out, file, &pointer(base, key), item, kind);
            }
        }
        _ => {}
    }
}

fn is_map_file(file_name: &str) -> bool {
    let Some(rest) = file_name
        .strip_prefix("Map")
        .and_then(|name| name.strip_suffix(".json"))
    else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

fn is_data_file(file_name: &str) -> bool {
    DATABASE_FILES.contains(&file_name)
        || file_name == "System.json"
        || file_name == "MapInfos.json"
        || is_map_file(file_name)
}

fn add_command_param(
    out: &mut Vec<TranslationEntry>,
    file: &str,
    command_base: &str,
    params: &[Value],
    index: usize,
    kind: &str,
) {
    if let Some(value) = params.get(index) {
        push_entry(
            out,
            file,
            format!("{command_base}/parameters/{index}"),
            value,
            kind,
        );
    }
}

fn extract_commands(
    out: &mut Vec<TranslationEntry>,
    file: &str,
    list_base: &str,
    list: &Value,
) {
    let Some(commands) = list.as_array() else {
        return;
    };
    for (index, command) in commands.iter().enumerate() {
        let code = command
            .get("code")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        let Some(parameters) = command.get("parameters").and_then(Value::as_array) else {
            continue;
        };
        let command_base = format!("{list_base}/{index}");
        match code {
            101 => add_command_param(out, file, &command_base, parameters, 0, "speaker"),
            401 | 405 => add_command_param(out, file, &command_base, parameters, 0, "dialogue"),
            102 => {
                if let Some(choices) = parameters.get(0).and_then(Value::as_array) {
                    for (choice_index, choice) in choices.iter().enumerate() {
                        push_entry(
                            out,
                            file,
                            format!("{command_base}/parameters/0/{choice_index}"),
                            choice,
                            "choice",
                        );
                    }
                }
            }
            320 | 324 | 325 => {
                add_command_param(out, file, &command_base, parameters, 1, "name")
            }
            _ => {}
        }
    }
}

fn database_fields(file_name: &str) -> Option<&'static [&'static str]> {
    match file_name {
        "Actors.json" => Some(&["name", "nickname", "profile"]),
        "Classes.json" => Some(&["name"]),
        "Skills.json" => Some(&["name", "description", "message1", "message2"]),
        "Items.json" | "Weapons.json" | "Armors.json" => Some(&["name", "description"]),
        "Enemies.json" => Some(&["name"]),
        "States.json" => Some(&["name", "message1", "message2", "message3", "message4"]),
        _ => None,
    }
}

fn extract_file(out: &mut Vec<TranslationEntry>, file: &str, data: &Value) {
    if file == "System.json" {
        if let Some(value) = data.get("gameTitle") {
            push_entry(out, file, "/gameTitle".to_string(), value, "system");
        }
        if let Some(value) = data.get("currencyUnit") {
            push_entry(out, file, "/currencyUnit".to_string(), value, "system");
        }
        if let Some(terms) = data.get("terms") {
            collect_string_values(out, file, "/terms", terms, "system");
        }
        return;
    }
    if file == "MapInfos.json" {
        if let Some(items) = data.as_array() {
            for (index, item) in items.iter().enumerate() {
                if let Some(value) = item.get("name") {
                    push_entry(
                        out,
                        file,
                        format!("/{index}/name"),
                        value,
                        "map",
                    );
                }
            }
        }
        return;
    }
    if file == "CommonEvents.json" {
        if let Some(items) = data.as_array() {
            for (index, item) in items.iter().enumerate() {
                if let Some(value) = item.get("name") {
                    push_entry(out, file, format!("/{index}/name"), value, "name");
                }
                if let Some(list) = item.get("list") {
                    extract_commands(out, file, &format!("/{index}/list"), list);
                }
            }
        }
        return;
    }
    if file == "Troops.json" {
        if let Some(items) = data.as_array() {
            for (index, item) in items.iter().enumerate() {
                if let Some(value) = item.get("name") {
                    push_entry(out, file, format!("/{index}/name"), value, "name");
                }
                if let Some(pages) = item.get("pages").and_then(Value::as_array) {
                    for (page_index, page) in pages.iter().enumerate() {
                        if let Some(list) = page.get("list") {
                            extract_commands(
                                out,
                                file,
                                &format!("/{index}/pages/{page_index}/list"),
                                list,
                            );
                        }
                    }
                }
            }
        }
        return;
    }
    if is_map_file(file) {
        if let Some(value) = data.get("displayName") {
            push_entry(out, file, "/displayName".to_string(), value, "map");
        }
        if let Some(events) = data.get("events").and_then(Value::as_array) {
            for (event_index, event) in events.iter().enumerate() {
                if let Some(pages) = event.get("pages").and_then(Value::as_array) {
                    for (page_index, page) in pages.iter().enumerate() {
                        if let Some(list) = page.get("list") {
                            extract_commands(
                                out,
                                file,
                                &format!("/events/{event_index}/pages/{page_index}/list"),
                                list,
                            );
                        }
                    }
                }
            }
        }
        return;
    }
    let Some(fields) = database_fields(file) else {
        return;
    };
    let Some(items) = data.as_array() else {
        return;
    };
    for (index, item) in items.iter().enumerate() {
        let base = format!("/{index}");
        for field in fields {
            if let Some(value) = item.get(*field) {
                push_entry(out, file, pointer(&base, field), value, "field");
            }
        }
        if file == "CommonEvents.json" {
            if let Some(list) = item.get("list") {
                extract_commands(out, file, &format!("{base}/list"), list);
            }
        }
    }
}

fn dedup_entries(entries: Vec<TranslationEntry>) -> Vec<TranslationEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        if seen.insert((entry.file.clone(), entry.pointer.clone())) {
            out.push(entry);
        }
    }
    out
}

fn extract_entries(engine: &EngineInfo, backup: &Path) -> AppResult<Vec<TranslationEntry>> {
    let mut files = Vec::new();
    for item in fs::read_dir(&engine.data_dir)? {
        let item = item?;
        if !item.file_type()?.is_file() {
            continue;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if is_data_file(&name) {
            files.push(name);
        }
    }
    files.sort();

    let mut entries = Vec::new();
    for name in files {
        let backup_file = backup.join(&name);
        let source = if backup_file.is_file() {
            backup_file
        } else {
            engine.data_dir.join(&name)
        };
        let (value, _) = read_json_file(&source)?;
        extract_file(&mut entries, &name, &value);
    }
    Ok(dedup_entries(entries))
}

pub fn extract(db: &Db, root: &Path) -> AppResult<TranslationStatus> {
    let cfg = load_config(db)?;
    validate_language(&cfg.target_lang)?;
    let engine = detect_engine(root)
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV/MZ）".into()))?;
    let backup = backup_dir(root, &cfg.target_lang)?;
    let mut entries = extract_entries(&engine, &backup)?;
    if entries.is_empty() {
        return Err(AppError::InvalidInput(
            "没有找到可翻译文本；游戏可能使用了加密数据。".into(),
        ));
    }
    let existing = load_project_optional(root, &cfg.target_lang)?;
    let mut project = TranslationProject {
        version: PROJECT_VERSION,
        engine: engine.engine.to_string(),
        target_lang: cfg.target_lang.clone(),
        data_dir: engine.data_dir_rel.to_string(),
        created_at: now(),
        updated_at: now(),
        applied_at: None,
        entries: Vec::new(),
    };
    if let Some(old) = existing {
        let mut old_entries: HashMap<(String, String), TranslationEntry> = HashMap::new();
        for entry in old.entries {
            old_entries.insert((entry.file.clone(), entry.pointer.clone()), entry);
        }
        for entry in &mut entries {
            if let Some(prev) = old_entries.get(&(entry.file.clone(), entry.pointer.clone())) {
                if prev.source == entry.source {
                    entry.target = prev.target.clone();
                }
            }
        }
        project.created_at = old.created_at;
        project.applied_at = old.applied_at;
    }
    project.entries = entries;
    project.updated_at = now();
    save_project(root, &project)?;
    make_status(root, &cfg.target_lang, Some(&engine), Some(&project))
}

pub fn apply(db: &Db, root: &Path) -> AppResult<TranslationStatus> {
    let cfg = load_config(db)?;
    validate_language(&cfg.target_lang)?;
    let engine = detect_engine(root)
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本修改（目前支持 RPG Maker MV/MZ）".into()))?;
    let mut project = load_project(root, &cfg.target_lang)?;
    if project.engine != engine.engine {
        return Err(AppError::InvalidInput(
            "翻译工程与当前游戏的引擎不一致，请重新提取文本".into(),
        ));
    }
    let mut grouped: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut count = 0usize;
    for entry in &project.entries {
        if entry.target.trim().is_empty() {
            continue;
        }
        grouped
            .entry(entry.file.clone())
            .or_default()
            .push((entry.pointer.clone(), entry.target.clone()));
        count += 1;
    }
    if count == 0 {
        return Err(AppError::InvalidInput("没有可应用的译文，请先完成翻译".into()));
    }

    let backup = backup_dir(root, &cfg.target_lang)?;
    fs::create_dir_all(&backup)?;
    let mut writes: Vec<(PathBuf, PathBuf, Vec<u8>)> = Vec::new();
    for (file, translations) in grouped {
        let file_path = engine.data_dir.join(&file);
        if !file_path.is_file() {
            return Err(AppError::InvalidInput(format!(
                "游戏数据文件不存在：{}",
                file_path.display()
            )));
        }
        let (mut value, bom) = read_json_file(&file_path)?;
        for (pointer_path, target) in translations {
            if !set_pointer(&mut value, &pointer_path, Value::String(target)) {
                return Err(AppError::InvalidInput(format!(
                    "翻译工程中的文本位置已失效：{file} {pointer_path}；请重新提取文本"
                )));
            }
        }
        let bytes = serialize_json_bytes(&value, bom)?;
        writes.push((file_path, backup.join(&file), bytes));
    }

    for (file_path, backup_path, _) in &writes {
        if !backup_path.is_file() {
            fs::copy(file_path, backup_path)?;
        }
    }
    for (file_path, _backup_path, bytes) in &writes {
        write_atomic(file_path, bytes)?;
    }

    project.applied_at = Some(now());
    project.updated_at = now();
    save_project(root, &project)?;
    make_status(root, &cfg.target_lang, Some(&engine), Some(&project))
}

pub fn restore(db: &Db, root: &Path) -> AppResult<TranslationStatus> {
    let cfg = load_config(db)?;
    validate_language(&cfg.target_lang)?;
    let engine = detect_engine(root)
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本修改（目前支持 RPG Maker MV/MZ）".into()))?;
    let mut project = load_project(root, &cfg.target_lang)?;
    let backup = backup_dir(root, &cfg.target_lang)?;
    if !backup.is_dir() {
        return Err(AppError::InvalidInput("没有可还原的原始数据备份".into()));
    }
    let mut files = 0usize;
    for item in fs::read_dir(&backup)? {
        let item = item?;
        if !item.file_type()?.is_file() {
            continue;
        }
        let destination = engine.data_dir.join(item.file_name());
        fs::copy(item.path(), destination)?;
        files += 1;
    }
    if files == 0 {
        return Err(AppError::InvalidInput("没有可还原的原始数据备份".into()));
    }
    project.applied_at = None;
    project.updated_at = now();
    save_project(root, &project)?;
    make_status(root, &cfg.target_lang, Some(&engine), Some(&project))
}

fn mtool_is_usable(key: &str, value: &str) -> bool {
    let target = value.trim();
    !target.is_empty() && target != key.trim()
}

fn mtool_target(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    let object = value.as_object()?;
    ["translation", "target", "text"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .map(|text| text.to_string())
}

fn parse_mtool_map(raw: &str) -> AppResult<HashMap<String, String>> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let value: Value = serde_json::from_str(text)
        .map_err(|e| AppError::InvalidInput(format!("MTool 翻译文件不是有效 JSON: {e}")))?;
    let object = value.as_object().ok_or_else(|| {
        AppError::InvalidInput("MTool 翻译文件顶层必须是 { 原文: 译文 } 对象".into())
    })?;
    let source = object
        .get("translations")
        .and_then(Value::as_object)
        .unwrap_or(object);
    let mut map = HashMap::new();
    for (key, value) in source {
        if let Some(target) = mtool_target(value) {
            map.insert(key.clone(), target);
        }
    }
    if map.is_empty() {
        return Err(AppError::InvalidInput(
            "MTool 翻译文件为空，或格式不是 { 原文: 译文 }".into(),
        ));
    }
    Ok(map)
}

fn normalize_mtool_key(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\r', "\n")
}

fn apply_mtool_map(
    project: &mut TranslationProject,
    map: &HashMap<String, String>,
    overwrite: bool,
) -> (usize, usize, usize) {
    let mut exact: HashMap<&str, &str> = HashMap::new();
    let mut normalized: HashMap<String, &str> = HashMap::new();
    for (key, value) in map {
        if !mtool_is_usable(key, value) {
            continue;
        }
        exact.insert(key.as_str(), value.as_str());
        normalized.insert(normalize_mtool_key(key), value.as_str());
    }

    let mut matched = 0usize;
    let mut updated = 0usize;
    let mut skipped = 0usize;
    for entry in &mut project.entries {
        let target = exact
            .get(entry.source.as_str())
            .copied()
            .or_else(|| normalized.get(&normalize_mtool_key(&entry.source)).copied());
        let Some(target) = target else {
            continue;
        };
        matched += 1;
        if !overwrite && !entry.target.trim().is_empty() {
            skipped += 1;
            continue;
        }
        if entry.target == target {
            skipped += 1;
            continue;
        }
        entry.target = target.to_string();
        updated += 1;
    }
    (matched, updated, skipped)
}

pub fn import_mtool(
    db: &Db,
    root: &Path,
    file: &Path,
    overwrite: bool,
) -> AppResult<TranslationImportResult> {
    let cfg = load_config(db)?;
    validate_language(&cfg.target_lang)?;
    if !file.is_file() {
        return Err(AppError::InvalidInput(format!(
            "找不到 MTool 翻译文件：{}",
            file.display()
        )));
    }
    let raw = fs::read_to_string(file).map_err(|e| {
        AppError::InvalidInput(format!("读取 MTool 翻译文件失败 {}: {e}", file.display()))
    })?;
    let map = parse_mtool_map(&raw)?;
    let total_mtool = map.len();
    let usable = map
        .iter()
        .filter(|(key, value)| mtool_is_usable(key, value))
        .count();
    if usable == 0 {
        return Err(AppError::InvalidInput(
            "MTool 文件中没有可导入的译文（译文为空或与原文相同）".into(),
        ));
    }

    let engine = detect_engine(root)
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV/MZ）".into()))?;
    if load_project_optional(root, &cfg.target_lang)?.is_none() {
        extract(db, root)?;
    }
    let mut project = load_project(root, &cfg.target_lang)?;
    if project.engine != engine.engine {
        return Err(AppError::InvalidInput(
            "翻译工程与当前游戏的引擎不一致，请重新提取文本".into(),
        ));
    }
    let (matched, updated, skipped) = apply_mtool_map(&mut project, &map, overwrite);
    if updated > 0 {
        project.applied_at = None;
        project.updated_at = now();
        save_project(root, &project)?;
    }
    let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
    Ok(TranslationImportResult {
        file: file.to_string_lossy().to_string(),
        total_mtool,
        usable,
        matched,
        updated,
        skipped,
        status,
    })
}

fn client_for(db: &Db, cfg: &TranslationConfig) -> AppResult<Client> {
    if cfg.provider == "online" || cfg.provider == "bing" {
        let network = metadata::get_network_config(db)?;
        metadata::build_client(&network, CLIENT_TIMEOUT_SECS)
    } else {
        Client::builder()
            .user_agent("SakuGame/0.9.0")
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(CLIENT_TIMEOUT_SECS))
            .build()
            .map_err(|e| AppError::Network(format!("创建本地翻译客户端失败: {e}")))
    }
}

fn chat_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

fn language_label(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh-hans" => "Simplified Chinese".to_string(),
        "zh-tw" | "zh-hant" => "Traditional Chinese".to_string(),
        "zh" => "Chinese".to_string(),
        "ja" | "jp" => "Japanese".to_string(),
        "ko" | "kr" => "Korean".to_string(),
        "en" => "English".to_string(),
        "ru" => "Russian".to_string(),
        other => other.to_string(),
    }
}

fn snippet(text: &str) -> String {
    let cleaned = text.replace('\r', " ").replace('\n', " ");
    cleaned.chars().take(240).collect()
}

fn repair_json_escapes(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch != '\\' {
            out.push(ch);
            index += 1;
            continue;
        }
        if let Some(&next) = chars.get(index + 1) {
            if matches!(next, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u') {
                out.push('\\');
                out.push(next);
                index += 2;
                continue;
            }
        }
        // Models often copy RPG Maker control codes such as \N[1] into JSON
        // strings without doubling the backslash. Escape the backslash so it
        // decodes back to the original control code instead of failing JSON.
        out.push('\\');
        out.push('\\');
        index += 1;
    }
    out
}

fn parse_translation_map(raw: &str) -> Option<HashMap<String, String>> {
    let repaired = repair_json_escapes(raw);
    let value: Value = if let Some(start) = repaired.find('{') {
        let end = repaired.rfind('}').filter(|end| *end >= start);
        let candidate = match end {
            Some(end) => &repaired[start..=end],
            // Some local models return the complete object but forget the final
            // closing brace (and may append a markdown fence).
            None => repaired[start..].trim_end_matches("```").trim_end(),
        };
        serde_json::from_str(candidate)
            .ok()
            .or_else(|| serde_json::from_str(&format!("{candidate}}}")).ok())?
    } else {
        // Tolerate a model that omitted only the outer braces.
        serde_json::from_str(&format!("{{{repaired}}}")).ok()?
    };
    let object = value.as_object()?;
    let entries = object
        .get("translations")
        .and_then(Value::as_object)
        .unwrap_or(object);
    let mut out = HashMap::new();
    for (key, item) in entries {
        if let Some(text) = value_to_string(item) {
            out.insert(key.clone(), text);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn value_to_string(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(text) = value.get("translation").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    None
}

fn microsoft_lang_code(code: &str, source: bool) -> String {
    let lower = code.trim().to_ascii_lowercase();
    if lower.is_empty() || (source && lower == "auto") {
        return String::new();
    }
    match lower.as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-sg" => "zh-Hans".to_string(),
        "zh-tw" | "zh-hant" | "zh-hk" | "zh-mo" => "zh-Hant".to_string(),
        "ja" | "jp" => "ja".to_string(),
        "ko" | "kr" => "ko".to_string(),
        _ => code.trim().to_string(),
    }
}

fn escape_microsoft_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn decode_microsoft_text(text: &str) -> String {
    text.replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#X27;", "'")
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn request_bing_translations(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    const MAX_ATTEMPTS: usize = 5;

    let from = microsoft_lang_code(&cfg.source_lang, true);
    let to = microsoft_lang_code(&cfg.target_lang, false);
    let url = format!(
        "https://edge.microsoft.com/translate/translatetext?from={}&to={}&isEnterpriseClient=false",
        urlencoding::encode(&from),
        urlencoding::encode(&to)
    );
    let payload: Vec<String> = texts.iter().map(|text| escape_microsoft_text(text)).collect();
    let payload = serde_json::to_string(&payload)
        .map_err(|e| AppError::Internal(format!("序列化微软翻译输入失败: {e}")))?;
    let mut last_error = String::new();
    for attempt in 0..MAX_ATTEMPTS {
        let response = match client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(payload.clone())
            .send()
        {
            Ok(response) => response,
            Err(error) => {
                last_error = format!("微软翻译请求失败: {error}");
                if attempt + 1 >= MAX_ATTEMPTS {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1u64 << attempt.min(3)));
                continue;
            }
        };
        let status = response.status();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok());
        let text = response
            .text()
            .map_err(|e| AppError::Network(format!("读取微软翻译响应失败: {e}")))?;
        if !status.is_success() {
            let retryable = status.as_u16() == 429 || status.is_server_error();
            if retryable && attempt + 1 < MAX_ATTEMPTS {
                let backoff = 1u64 << attempt.min(3);
                let seconds = retry_after.unwrap_or(backoff).clamp(1, 30);
                std::thread::sleep(Duration::from_secs(seconds));
                continue;
            }
            if retryable {
                return Err(AppError::Network(format!(
                    "微软翻译接口 HTTP {}（可能被限流或风控），已重试 {} 次；请稍后重试，或把每批条数调小/减少同时翻译的游戏",
                    status.as_u16(),
                    MAX_ATTEMPTS
                )));
            }
            return Err(AppError::Network(format!(
                "微软翻译接口 HTTP {}: {}",
                status.as_u16(),
                snippet(&text)
            )));
        }
        return parse_bing_response(&text, texts.len());
    }
    Err(AppError::Network(format!(
        "{last_error}（已重试 {MAX_ATTEMPTS} 次）"
    )))
}

fn parse_bing_response(text: &str, expected_len: usize) -> AppResult<HashMap<String, String>> {
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| AppError::Network(format!("微软翻译接口返回的不是 JSON: {}", snippet(&text))))?;
    let items = value
        .as_array()
        .ok_or_else(|| AppError::Network(format!("微软翻译返回格式异常: {}", snippet(&text))))?;
    if items.len() != expected_len {
        return Err(AppError::Network(format!(
            "微软翻译返回条数不一致：期望 {}，实际 {}",
            expected_len,
            items.len()
        )));
    }
    let mut output = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        let translated = item
            .pointer("/translations/0/text")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                AppError::Network(format!("微软翻译响应缺少译文: {}", snippet(&text)))
            })?;
        output.insert(index.to_string(), decode_microsoft_text(translated));
    }
    Ok(output)
}

fn request_translations(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    let (base, model, api_key) = cfg.active();
    let source_label = if cfg.source_lang.eq_ignore_ascii_case("auto") {
        "the detected source language".to_string()
    } else {
        language_label(&cfg.source_lang)
    };
    let target_label = language_label(&cfg.target_lang);
    let system = format!(
        "You are a professional game localization translator. Translate the values of the JSON object from {source_label} to {target_label}. Return ONLY a valid JSON object with exactly the same keys and string values. Preserve placeholders such as %1, \\N[1], \\C[2], line breaks, and markup exactly. Do not add explanations or markdown."
    );
    let mut payload = BTreeMap::new();
    for (index, text) in texts.iter().enumerate() {
        payload.insert(index.to_string(), text.clone());
    }
    let user_prompt = serde_json::to_string(&payload)
        .map_err(|e| AppError::Internal(format!("序列化翻译输入失败: {e}")))?;
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user_prompt}
        ],
        "temperature": 0.2,
        "stream": false
    });
    if cfg.provider == "local" {
        // Ollama supports JSON-mode output and request-level keep_alive. Keep
        // these Ollama-specific fields out of generic OpenAI-compatible servers.
        let is_ollama = base.contains("11434") || base.to_ascii_lowercase().contains("ollama");
        if is_ollama {
            if let Some(object) = body.as_object_mut() {
                object.insert("response_format".into(), json!({"type": "json_object"}));
                object.insert("keep_alive".into(), json!("5m"));
            }
        }
    }
    let url = chat_url(base);
    let mut request = client.post(&url).json(&body);
    if !api_key.trim().is_empty() {
        request = request.bearer_auth(api_key.trim());
    }
    let response = request
        .send()
        .map_err(|e| AppError::Network(format!("翻译请求失败: {e}")))?;
    let status = response.status();
    let text = response
        .text()
        .map_err(|e| AppError::Network(format!("读取翻译响应失败: {e}")))?;
    if !status.is_success() {
        return Err(AppError::Network(format!(
            "翻译接口 HTTP {}: {}",
            status.as_u16(),
            snippet(&text)
        )));
    }
    let body: Value = serde_json::from_str(&text).map_err(|_| {
        AppError::Network(format!("翻译接口返回的不是 JSON: {}", snippet(&text)))
    })?;
    let content = body
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .or_else(|| body.pointer("/choices/0/text").and_then(Value::as_str))
        .ok_or_else(|| {
            AppError::Network(format!(
                "翻译接口返回格式异常: {}",
                snippet(&text)
            ))
        })?;
    parse_translation_map(content).ok_or_else(|| {
        AppError::Network(format!(
            "模型没有返回有效的 JSON 译文: {}",
            snippet(content)
        ))
    })
}

fn is_json_parse_failure(error: &AppError) -> bool {
    matches!(error, AppError::Network(message) if message.contains("模型没有返回有效的 JSON 译文"))
}

/// 参考 GalTransl 的 smartRetry / AiNiee 的拆分重试：本地模型偶尔会返回
/// 截断或损坏的 JSON。解析失败时把同一批文本减半重试，而不是让整批失败。
fn request_translations_adaptive(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    match request_translations(client, cfg, texts) {
        Ok(response) => Ok(response),
        Err(error) if is_json_parse_failure(&error) && texts.len() > 1 => {
            let middle = texts.len() / 2;
            let mut response = request_translations_adaptive(client, cfg, &texts[..middle])?;
            let right = request_translations_adaptive(client, cfg, &texts[middle..])?;
            for (key, value) in right {
                let index = key.parse::<usize>().map_err(|_| {
                    AppError::Internal(format!("翻译响应索引无效: {key}"))
                })?;
                response.insert((index + middle).to_string(), value);
            }
            Ok(response)
        }
        Err(error) => Err(error),
    }
}

pub fn translate_batch(db: &Db, root: &Path) -> AppResult<TranslationBatchResult> {
    let cfg = load_config(db)?;
    validate_config(&cfg)?;
    let engine = detect_engine(root)
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV/MZ）".into()))?;
    let mut project = load_project(root, &cfg.target_lang)?;
    let mut seen = HashSet::new();
    let batch: Vec<String> = project
        .entries
        .iter()
        .filter(|entry| entry.target.trim().is_empty())
        .filter_map(|entry| {
            if seen.insert(entry.source.clone()) {
                Some(entry.source.clone())
            } else {
                None
            }
        })
        .take(cfg.batch_size)
        .collect();
    if batch.is_empty() {
        let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
        return Ok(TranslationBatchResult {
            batch: 0,
            translated: 0,
            remaining: status.pending,
            total: status.total,
            status,
        });
    }

    let client = client_for(db, &cfg)?;
    let response = if cfg.provider == "bing" {
        request_bing_translations(&client, &cfg, &batch)?
    } else {
        request_translations_adaptive(&client, &cfg, &batch)?
    };
    let mut by_source = HashMap::new();
    for (index, source) in batch.iter().enumerate() {
        if let Some(translation) = response.get(&index.to_string()) {
            if !translation.trim().is_empty() {
                by_source.insert(source.clone(), translation.clone());
            }
        }
    }
    let mut translated = 0usize;
    for entry in &mut project.entries {
        if !entry.target.trim().is_empty() {
            continue;
        }
        if let Some(translation) = by_source.get(&entry.source) {
            entry.target = translation.clone();
            translated += 1;
        }
    }
    if translated == 0 {
        return Err(AppError::Network(
            "翻译接口没有返回任何可用译文，请检查模型/接口设置".into(),
        ));
    }
    project.updated_at = now();
    save_project(root, &project)?;
    let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
    Ok(TranslationBatchResult {
        batch: batch.len(),
        translated,
        remaining: status.pending,
        total: status.total,
        status,
    })
}

pub fn test_config(db: &Db, mut cfg: TranslationConfig) -> AppResult<String> {
    cfg.normalize();
    validate_config(&cfg)?;
    let client = client_for(db, &cfg)?;
    let texts = vec!["Hello world!".to_string()];
    let result = if cfg.provider == "bing" {
        request_bing_translations(&client, &cfg, &texts)?
    } else {
        request_translations(&client, &cfg, &texts)?
    };
    result
        .get("0")
        .cloned()
        .ok_or_else(|| AppError::Network("翻译接口没有返回测试译文".into()))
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
            "sakugame-translation-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn detects_mz_and_extracts_texts() {
        let root = temp_root("mz");
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(root.join("js")).unwrap();
        fs::write(root.join("js").join("rmmz_core.js"), "// marker").unwrap();
        fs::write(
            data.join("System.json"),
            r#"{"gameTitle":"Test Game","currencyUnit":"Gold","terms":{"basic":["New Game","Continue"],"messages":{"alwaysDash":"Always Dash"}}}"#,
        )
        .unwrap();
        fs::write(
            data.join("MapInfos.json"),
            r#"[null,{"id":1,"name":"First Map"}]"#,
        )
        .unwrap();
        fs::write(
            data.join("Map001.json"),
            r#"{"displayName":"Map Display","events":[null,{"id":1,"pages":[{"list":[
                {"code":101,"indent":0,"parameters":["Alice",0,0,2]},
                {"code":401,"indent":0,"parameters":["Hello world!"]},
                {"code":102,"indent":0,"parameters":[["Yes","No"],1,0,2,0]}
            ]}]}]}"#,
        )
        .unwrap();
        let engine = detect_engine(&root).unwrap();
        assert_eq!(engine.engine, "mz");
        assert_eq!(engine.data_dir_rel, "data");
        let backup = root.join(".saku").join("backups").join("zh-CN");
        let entries = extract_entries(&engine, &backup).unwrap();
        assert!(entries.iter().any(|entry| {
            entry.file == "System.json" && entry.pointer == "/gameTitle" && entry.source == "Test Game"
        }));
        assert!(entries.iter().any(|entry| {
            entry.file == "Map001.json"
                && entry.pointer == "/events/1/pages/0/list/1/parameters/0"
                && entry.source == "Hello world!"
        }));
        assert!(entries.iter().any(|entry| {
            entry.file == "Map001.json"
                && entry.pointer == "/events/1/pages/0/list/2/parameters/0/1"
                && entry.source == "No"
        }));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_mv_data_dir() {
        let root = temp_root("mv");
        let data = root.join("www").join("data");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(root.join("www").join("js")).unwrap();
        fs::write(root.join("www").join("js").join("rpg_core.js"), "// marker").unwrap();
        fs::write(data.join("System.json"), r#"{"gameTitle":"MV Game"}"#).unwrap();
        let engine = detect_engine(&root).unwrap();
        assert_eq!(engine.engine, "mv");
        assert_eq!(engine.data_dir_rel, "www/data");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_fenced_and_wrapped_json() {
        let map = parse_translation_map("```json\n{\"0\":\"你好\",\"1\":\"世界\"}\n```").unwrap();
        assert_eq!(map.get("0").unwrap(), "你好");
        let map = parse_translation_map("{\"translations\":{\"0\":{\"translation\":\"好\"}}}").unwrap();
        assert_eq!(map.get("0").unwrap(), "好");
        let map = parse_translation_map(r#""0":"你好","1":"世界""#).unwrap();
        assert_eq!(map.get("1").unwrap(), "世界");
        let map = parse_translation_map(r#"{"0":"你好","1":"世界""#).unwrap();
        assert_eq!(map.get("0").unwrap(), "你好");
        let map = parse_translation_map(r#"{"0":"还给你\N[172]","1":"\C[8]你好"}"#).unwrap();
        assert_eq!(map.get("0").unwrap(), "还给你\\N[172]");
        assert_eq!(map.get("1").unwrap(), "\\C[8]你好");
        assert!(parse_translation_map("not json").is_none());
    }

    #[test]
    fn parses_and_applies_mtool_map() {
        let raw = format!(
            "\u{feff}{}",
            r#"{"translations":{"こんにちは":"你好","Hello":"你好世界","Same":"Same","Empty":"","line1\r\nline2":"换行"}}"#
        );
        let map = parse_mtool_map(&raw).unwrap();
        assert_eq!(map.get("こんにちは").unwrap(), "你好");
        let mut project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mv".into(),
            target_lang: "zh-CN".into(),
            data_dir: "www/data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![
                TranslationEntry {
                    file: "Map001.json".into(),
                    pointer: "/0".into(),
                    source: "こんにちは".into(),
                    target: String::new(),
                    kind: "dialogue".into(),
                },
                TranslationEntry {
                    file: "Map001.json".into(),
                    pointer: "/1".into(),
                    source: "Hello".into(),
                    target: "旧译".into(),
                    kind: "dialogue".into(),
                },
                TranslationEntry {
                    file: "Map001.json".into(),
                    pointer: "/2".into(),
                    source: "Same".into(),
                    target: String::new(),
                    kind: "dialogue".into(),
                },
                TranslationEntry {
                    file: "Map001.json".into(),
                    pointer: "/3".into(),
                    source: "line1\nline2".into(),
                    target: String::new(),
                    kind: "dialogue".into(),
                },
            ],
        };
        assert_eq!(apply_mtool_map(&mut project, &map, false), (3, 2, 1));
        assert_eq!(project.entries[0].target, "你好");
        assert_eq!(project.entries[1].target, "旧译");
        assert_eq!(project.entries[2].target, "");
        assert_eq!(project.entries[3].target, "换行");
        assert_eq!(apply_mtool_map(&mut project, &map, true), (3, 1, 2));
        assert_eq!(project.entries[1].target, "你好世界");
    }

    #[test]
    fn maps_microsoft_codes_and_escapes_text() {
        assert_eq!(microsoft_lang_code("zh-CN", false), "zh-Hans");
        assert_eq!(microsoft_lang_code("zh-TW", false), "zh-Hant");
        assert_eq!(microsoft_lang_code("auto", true), "");
        assert_eq!(microsoft_lang_code("en", true), "en");
        assert_eq!(escape_microsoft_text("A&B <x>"), "A&amp;B &lt;x&gt;");
        assert_eq!(decode_microsoft_text("A&amp;B &lt;x&gt;"), "A&B <x>");
    }

    #[test]
    fn sets_pointer_and_preserves_bom() {
        let root = temp_root("pointer");
        let file = root.join("Map001.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"events":[{"pages":[{"list":[{"parameters":["old"]}]}]}]}"#);
        fs::write(&file, &bytes).unwrap();
        let (mut value, bom) = read_json_file(&file).unwrap();
        assert!(bom);
        assert!(set_pointer(
            &mut value,
            "/events/0/pages/0/list/0/parameters/0",
            Value::String("new".into())
        ));
        let output = serialize_json_bytes(&value, bom).unwrap();
        assert_eq!(&output[..3], &[0xEF, 0xBB, 0xBF]);
        let parsed: Value = serde_json::from_slice(&output[3..]).unwrap();
        assert_eq!(
            parsed.pointer("/events/0/pages/0/list/0/parameters/0").unwrap(),
            "new"
        );
        assert!(!set_pointer(&mut value, "/missing", Value::Null));
        let _ = fs::remove_dir_all(&root);
    }
}
