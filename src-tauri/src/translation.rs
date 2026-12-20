//! RPG Maker MV / MZ / VX Ace 文本翻译支持。
//!
//! 翻译工程保存在游戏目录的 `.saku/translations/<target_lang>.json`，
//! 应用翻译前会自动把游戏原始数据备份到 `.saku/backups/<target_lang>/`。

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use regex::Regex;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::metadata;

const CONFIG_KEY: &str = "translation_config";
const PROJECT_VERSION: u32 = 1;
const DEFAULT_BATCH_SIZE: usize = 50;
const DEFAULT_FREE_CONCURRENCY: usize = 6;
const DEFAULT_ONLINE_CONCURRENCY: usize = 4;
const CLIENT_TIMEOUT_SECS: u64 = 300;
const FREE_MAX_BATCH_CHARS: usize = 4500;
const LLM_MAX_BATCH_CHARS: usize = 2000;
const LOCAL_MAX_BATCH_CHARS: usize = 1200;
const FREE_ROUNDS_PER_CALL: usize = 4;
const FREE_ROUND_BUDGET_SECS: u64 = 12;
const CHECKPOINT_INTERVAL_SECS: u64 = 10;
const CHECKPOINT_ENTRIES_THRESHOLD: usize = 1500;
const GOOGLE_BATCH_SEP: &str = "XSAKUSEPX";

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
    pub free_engine: String,
    pub target_lang: String,
    pub source_lang: String,
    pub batch_size: usize,
    pub free_concurrency: usize,
    pub online_concurrency: usize,
    pub use_tm: bool,
    pub custom_prompt: String,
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
            provider: "free".to_string(),
            free_engine: "auto".to_string(),
            target_lang: "zh-CN".to_string(),
            source_lang: "auto".to_string(),
            batch_size: DEFAULT_BATCH_SIZE,
            free_concurrency: DEFAULT_FREE_CONCURRENCY,
            online_concurrency: DEFAULT_ONLINE_CONCURRENCY,
            use_tm: true,
            custom_prompt: String::new(),
            local_base_url: "http://127.0.0.1:11434/v1".to_string(),
            local_model: "qwen2.5:7b".to_string(),
            local_api_key: String::new(),
            online_base_url: "https://api.deepseek.com/v1".to_string(),
            online_model: "deepseek-chat".to_string(),
            online_api_key: String::new(),
        }
    }
}

impl TranslationConfig {
    pub fn normalize(&mut self) {
        let raw_provider = self.provider.trim().to_ascii_lowercase();
        let raw_free = self.free_engine.trim().to_ascii_lowercase();
        self.provider = match raw_provider.as_str() {
            "online" => "online".to_string(),
            "free" | "bing" | "microsoft" | "google" => "free".to_string(),
            _ => "local".to_string(),
        };
        self.free_engine = match raw_free.as_str() {
            "google" => "google".to_string(),
            "bing" | "microsoft" => "bing".to_string(),
            "auto" => "auto".to_string(),
            _ => {
                if raw_provider == "google" {
                    "google".to_string()
                } else {
                    "auto".to_string()
                }
            }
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
        if self.free_concurrency == 0 {
            self.free_concurrency = DEFAULT_FREE_CONCURRENCY;
        }
        self.free_concurrency = self.free_concurrency.clamp(1, 12);
        if self.online_concurrency == 0 {
            self.online_concurrency = DEFAULT_ONLINE_CONCURRENCY;
        }
        self.online_concurrency = self.online_concurrency.clamp(1, 10);
        self.custom_prompt = self.custom_prompt.trim().to_string();
        self.local_base_url = normalize_url(&self.local_base_url, "http://127.0.0.1:11434/v1");
        self.online_base_url = normalize_url(&self.online_base_url, "https://api.deepseek.com/v1");
        self.local_model = normalize_text(&self.local_model, "qwen2.5:7b");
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
pub struct TranslationEntryView {
    pub index: usize,
    pub file: String,
    pub kind: String,
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationSearchResult {
    pub total: usize,
    pub rows: Vec<TranslationEntryView>,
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
    pub tm_total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationJobSnapshot {
    pub running: bool,
    pub game_id: Option<i64>,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    pub total: usize,
    pub translated: usize,
    pub pending: usize,
    pub session_translated: usize,
    pub tm_hits: usize,
    pub tm_total: usize,
    pub elapsed_ms: u64,
    pub speed_per_sec: f64,
    pub active_engine: String,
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

#[derive(Debug, Clone, Serialize)]
pub struct TranslationExportResult {
    pub file: String,
    pub exported: usize,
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
    if !matches!(cfg.provider.as_str(), "free" | "local" | "online") {
        return Err(AppError::InvalidInput("翻译接口类型必须是 free、online 或 local".into()));
    }
    if !matches!(cfg.free_engine.as_str(), "auto" | "google" | "bing") {
        return Err(AppError::InvalidInput("免费翻译通道必须是 auto、google 或 bing".into()));
    }
    validate_language(&cfg.target_lang)?;
    if cfg.batch_size == 0 || cfg.batch_size > 100 {
        return Err(AppError::InvalidInput("每批条数必须在 1 到 100 之间".into()));
    }
    if cfg.provider != "free" {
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
    } else if crate::rgss3::is_vxace_root(root) {
        Some(EngineInfo {
            engine: "vxace",
            data_dir_rel: "Data",
            data_dir: root.join("Data"),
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
    let bytes = serde_json::to_vec(project)
        .map_err(|e| AppError::Internal(format!("保存翻译工程失败: {e}")))?;
    write_atomic(&path, &bytes)?;
    Ok(())
}

const TM_LOOKUP_CHUNK: usize = 400;

fn normalize_lang_hint(hint: &str) -> Option<&'static str> {
    let lower = hint.trim().to_ascii_lowercase().replace('_', "-");
    let base = lower.split('-').next().unwrap_or("");
    match base {
        "ja" | "jp" => Some("ja"),
        "ko" | "kr" => Some("ko"),
        "en" => Some("en"),
        "ru" => Some("ru"),
        _ => None,
    }
}

/// 单句语种自动检测。返回静态语言码（ja / ko / ru / en / zh-CN / auto）。
pub fn detect_text_lang(text: &str, hint: &str) -> &'static str {
    let mut has_kana = false;
    let mut has_hangul = false;
    let mut has_cyrillic = false;
    let mut has_latin = false;
    let mut has_cjk = false;
    for ch in text.chars() {
        let code = ch as u32;
        if (0x3040..=0x30FF).contains(&code) || (0xFF66..=0xFF9F).contains(&code) {
            has_kana = true;
        } else if (0xAC00..=0xD7AF).contains(&code) || (0x1100..=0x11FF).contains(&code) {
            has_hangul = true;
        } else if (0x0400..=0x04FF).contains(&code) {
            has_cyrillic = true;
        } else if ch.is_ascii_alphabetic() {
            has_latin = true;
        } else if (0x4E00..=0x9FFF).contains(&code) {
            has_cjk = true;
        }
    }
    if has_kana {
        return "ja";
    }
    if has_hangul {
        return "ko";
    }
    if has_cyrillic {
        return "ru";
    }
    if has_latin && !has_cjk {
        return "en";
    }
    if has_cjk {
        if let Some(lang) = normalize_lang_hint(hint) {
            return lang;
        }
        return "zh-CN";
    }
    "auto"
}

fn version_like_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^v?\d+(?:\.\d+)+(?:[-_][A-Za-z0-9.]+)?$")
            .expect("valid version regex")
    })
}

fn numeric_status_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:hp|mp|sp|exp|ap|lv|lvl|level|fps|atk|def|str|agi|vit|int|luk|gold|coin|coins|score|max|min|time|count)\s*[.:：=]?\s*\d+(?:\s*[/:：x×]\s*\d+)?\s*%?$",
        )
        .expect("valid numeric status regex")
    })
}

fn has_significant_latin(text: &str) -> bool {
    let mut words = 0usize;
    let mut letters = 0usize;
    let mut run = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_alphabetic() {
            run += 1;
            letters += 1;
        } else {
            if run >= 2 {
                words += 1;
            }
            run = 0;
        }
    }
    if run >= 2 {
        words += 1;
    }
    words >= 3 || letters >= 12
}

fn looks_like_chinese(text: &str) -> bool {
    let mut has_cjk = false;
    for ch in text.chars() {
        let code = ch as u32;
        if (0x3040..=0x30FF).contains(&code)
            || (0xFF66..=0xFF9F).contains(&code)
            || (0xAC00..=0xD7AF).contains(&code)
            || (0x1100..=0x11FF).contains(&code)
            || (0x0400..=0x04FF).contains(&code)
        {
            return false;
        }
        if (0x4E00..=0x9FFF).contains(&code) {
            has_cjk = true;
        }
    }
    has_cjk && !has_significant_latin(text)
}

/// 简体中文专用字（日文新字体、繁体与韩文汉字中均不使用的写法）。
/// 用于在源语言已明确为日/韩时，区分「已是中文」与「纯汉字的日文词」（如 `設定`、`体験版`）。
const SIMPLIFIED_ONLY_CHARS: &str = "们这么吗呢吧啊哪谁怎样你她很啦嗯哦谢\
    时对为个还进过让给门问间东车长见现电页题义书买卖认识请读语误讲记论边达运选\
    处备复头实层岁带帮广应开张强归总战户护报择换击无极欢气汉灭热爱环确离种积称\
    笔类级纪约线练组织终经结络统续绝编罗习获档设说话产亲仅从仓优伤传债关兴养军\
    农决况净减则刚创删别剧剑劝办务动势华协单卫厅历压发变听员园围图圆圣场坏块坚\
    执扩扫扬继载帧显质乐键标屏难简钱银铁锁轮输转软连迟递适遗邮释针钟错阵阴陆\
    险随隐韩顺须顿领频额风飞馆马驱验鱼鸟鸡麦龙齐";

fn has_simplified_only_char(text: &str) -> bool {
    text.chars().any(|ch| SIMPLIFIED_ONLY_CHARS.contains(ch))
}

/// 判断实时翻译请求是否可以原样透传（无需机翻）。
pub fn should_passthrough_live_text(text: &str, target_lang: &str) -> bool {
    should_passthrough_live_text_hinted(text, target_lang, "auto")
}

/// 带源语言提示的透传判断：源语言明确为日/韩时，纯汉字文本仅在含简体专用字时才视为中文。
pub fn should_passthrough_live_text_hinted(text: &str, target_lang: &str, from_hint: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    // 纯数字 / 标点 / 符号（不含任何字母类字符）。
    if !trimmed.chars().any(|ch| ch.is_alphabetic()) {
        return true;
    }
    if version_like_regex().is_match(trimmed) || numeric_status_regex().is_match(trimmed) {
        return true;
    }
    let target = target_lang.trim().to_ascii_lowercase().replace('_', "-");
    if matches!(target.as_str(), "zh-cn" | "zh-hans") && looks_like_chinese(trimmed) {
        let cjk_source = matches!(normalize_lang_hint(from_hint), Some("ja" | "ko"));
        return !cjk_source || has_simplified_only_char(trimmed);
    }
    false
}

fn ensure_tm_table(db: &Db) -> AppResult<()> {
    db.with_mut(|conn| {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'translation_memory'",
            [],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "CREATE TABLE IF NOT EXISTS translation_memory (
                    target_lang TEXT NOT NULL,
                    source_lang TEXT NOT NULL DEFAULT 'auto',
                    source      TEXT NOT NULL,
                    target      TEXT NOT NULL,
                    updated_at  TEXT NOT NULL,
                    PRIMARY KEY (target_lang, source_lang, source)
                )",
                [],
            )?;
            return Ok(());
        }
        let has_source_lang = {
            let mut stmt = conn.prepare("PRAGMA table_info(translation_memory)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for name in rows {
                if name? == "source_lang" {
                    found = true;
                    break;
                }
            }
            found
        };
        if has_source_lang {
            return Ok(());
        }
        // 旧表（仅 (target_lang, source) 主键）在事务内平滑迁移到复合主键。
        let tx = conn.transaction()?;
        tx.execute_batch(
            "DROP TABLE IF EXISTS translation_memory_v2;
             CREATE TABLE translation_memory_v2 (
                target_lang TEXT NOT NULL,
                source_lang TEXT NOT NULL DEFAULT 'auto',
                source      TEXT NOT NULL,
                target      TEXT NOT NULL,
                updated_at  TEXT NOT NULL,
                PRIMARY KEY (target_lang, source_lang, source)
            );",
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO translation_memory_v2 (target_lang, source_lang, source, target, updated_at)
             SELECT target_lang, 'auto', source, target, updated_at FROM translation_memory",
            [],
        )?;
        tx.execute("DROP TABLE translation_memory", [])?;
        tx.execute(
            "ALTER TABLE translation_memory_v2 RENAME TO translation_memory",
            [],
        )?;
        tx.commit()?;
        Ok(())
    })
}

fn tm_count(db: &Db, target_lang: &str) -> AppResult<usize> {
    ensure_tm_table(db)?;
    db.with(|conn| {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM translation_memory WHERE target_lang = ?1",
            [target_lang],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as usize)
    })
}

fn tm_lookup_project(db: &Db, project: &mut TranslationProject) -> AppResult<usize> {
    ensure_tm_table(db)?;
    let lang = project.target_lang.clone();
    // 只收集待译的去重 source，按批（最多 400 条）点查，避免全表拉进内存。
    let mut seen: HashSet<String> = HashSet::new();
    let mut sources: Vec<String> = Vec::new();
    for entry in &project.entries {
        if !entry.target.trim().is_empty() || entry.source.trim().is_empty() {
            continue;
        }
        if seen.insert(entry.source.clone()) {
            sources.push(entry.source.clone());
        }
    }
    if sources.is_empty() {
        return Ok(0);
    }
    let mut cached: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for chunk in sources.chunks(TM_LOOKUP_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT source_lang, source, target FROM translation_memory WHERE target_lang = ? AND source IN ({placeholders})"
        );
        db.with(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let params_iter = std::iter::once(&lang).chain(chunk.iter());
            let rows = stmt.query_map(rusqlite::params_from_iter(params_iter), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (row_lang, source, target) = row?;
                if target.trim().is_empty() {
                    continue;
                }
                cached.entry(source).or_default().push((row_lang, target));
            }
            Ok(())
        })?;
    }
    if cached.is_empty() {
        return Ok(0);
    }
    let mut hits = 0usize;
    for entry in &mut project.entries {
        if !entry.target.trim().is_empty() {
            continue;
        }
        let Some(candidates) = cached.get(&entry.source) else {
            continue;
        };
        let detected = detect_text_lang(&entry.source, "auto");
        let chosen = candidates
            .iter()
            .find(|(lang, _)| lang == detected)
            .or_else(|| candidates.iter().find(|(lang, _)| lang == "auto"))
            .or_else(|| candidates.first());
        if let Some((_, target)) = chosen {
            entry.target = target.clone();
            hits += 1;
        }
    }
    Ok(hits)
}

/// 单条 TM 点查：先按检测语种精确命中，未命中再兜底 `auto`。
pub fn tm_lookup_one(
    db: &Db,
    target_lang: &str,
    source_hint: &str,
    source: &str,
) -> AppResult<Option<String>> {
    ensure_tm_table(db)?;
    let detected = detect_text_lang(source, source_hint);
    let target_lang = target_lang.trim();
    let mut langs: Vec<&str> = vec![detected];
    if detected != "auto" {
        langs.push("auto");
    }
    for lang in langs {
        let found: Option<String> = db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT target FROM translation_memory WHERE target_lang = ?1 AND source_lang = ?2 AND source = ?3 LIMIT 1",
            )?;
            let mut rows = stmt.query(rusqlite::params![target_lang, lang, source])?;
            let mut out = None;
            if let Some(row) = rows.next()? {
                let value: String = row.get(0)?;
                if !value.trim().is_empty() {
                    out = Some(value);
                }
            }
            Ok(out)
        })?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

pub fn tm_store_pairs_with_hint(
    db: &Db,
    target_lang: &str,
    source_hint: &str,
    pairs: &[(String, String)],
) -> AppResult<usize> {
    if pairs.is_empty() {
        return Ok(0);
    }
    ensure_tm_table(db)?;
    let ts = now();
    let lang = target_lang.to_string();
    db.with_mut(|conn| {
        let tx = conn.transaction()?;
        let mut written = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO translation_memory (target_lang, source_lang, source, target, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for (src, dst) in pairs {
                if src.trim().is_empty() || dst.trim().is_empty() || src.trim() == dst.trim() {
                    continue;
                }
                let source_lang = detect_text_lang(src, source_hint);
                stmt.execute(rusqlite::params![&lang, source_lang, src, dst, &ts])?;
                written += 1;
            }
        }
        tx.commit()?;
        Ok(written)
    })
}

fn tm_store_pairs(db: &Db, target_lang: &str, pairs: &[(String, String)]) -> AppResult<usize> {
    tm_store_pairs_with_hint(db, target_lang, "auto", pairs)
}

/// 实时单句翻译入口（供 Unity 本地 HTTP 网关调用）。
pub fn translate_live_text(
    db: &Db,
    text: &str,
    from_hint: &str,
    to_lang: &str,
) -> AppResult<String> {
    let cfg = load_config(db)?;
    let target = if to_lang.trim().is_empty() {
        cfg.target_lang.clone()
    } else {
        to_lang.trim().to_string()
    };
    if should_passthrough_live_text_hinted(text, &target, from_hint) {
        return Ok(text.to_string());
    }
    if text.contains('\n') {
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let raw_lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
        let mut out_lines: Vec<Option<String>> = vec![None; raw_lines.len()];
        let mut pending_indices: Vec<usize> = Vec::new();
        let mut pending_texts: Vec<String> = Vec::new();

        for (i, line) in raw_lines.iter().enumerate() {
            if line.trim().is_empty() || should_passthrough_live_text_hinted(line, &target, from_hint) {
                out_lines[i] = Some((*line).to_string());
                continue;
            }
            if let Some(hit) = tm_lookup_one(db, &target, from_hint, line)? {
                if !hit.trim().is_empty() && hit.trim() != line.trim() {
                    out_lines[i] = Some(hit);
                    continue;
                }
            }
            pending_indices.push(i);
            pending_texts.push((*line).to_string());
        }

        if !pending_texts.is_empty() {
            let mut live_cfg = cfg.clone();
            live_cfg.target_lang = target.clone();
            live_cfg.batch_size = pending_texts.len().max(1);
            let detected = detect_text_lang(text, from_hint);
            live_cfg.source_lang = if detected != "auto" {
                detected.to_string()
            } else {
                normalize_lang_hint(from_hint).unwrap_or("auto").to_string()
            };
            let client = client_for(db, &live_cfg)?;
            let response = if live_cfg.provider == "free" {
                request_free_translations(&client, &live_cfg, &pending_texts)?
            } else {
                request_translations_adaptive(&client, &live_cfg, &pending_texts)?
            };
            let mut new_pairs: Vec<(String, String)> = Vec::new();
            for (batch_pos, orig_idx) in pending_indices.into_iter().enumerate() {
                let src = &pending_texts[batch_pos];
                let dst = response
                    .get(&batch_pos.to_string())
                    .cloned()
                    .unwrap_or_default();
                if !dst.trim().is_empty() && dst.trim() != src.trim() {
                    new_pairs.push((src.clone(), dst.clone()));
                    out_lines[orig_idx] = Some(dst);
                } else {
                    out_lines[orig_idx] = Some(src.clone());
                }
            }
            if !new_pairs.is_empty() {
                let _ = tm_store_pairs_with_hint(db, &target, &live_cfg.source_lang, &new_pairs);
            }
        }

        let joined = out_lines
            .into_iter()
            .enumerate()
            .map(|(i, v)| v.unwrap_or_else(|| raw_lines[i].to_string()))
            .collect::<Vec<_>>()
            .join(eol);
        return Ok(joined);
    }
    if let Some(hit) = tm_lookup_one(db, &target, from_hint, text)? {
        if !hit.trim().is_empty() && hit.trim() != text.trim() {
            return Ok(hit);
        }
    }
    let mut live_cfg = cfg.clone();
    live_cfg.target_lang = target.clone();
    live_cfg.batch_size = 1;
    let detected = detect_text_lang(text, from_hint);
    live_cfg.source_lang = if detected != "auto" {
        detected.to_string()
    } else {
        normalize_lang_hint(from_hint).unwrap_or("auto").to_string()
    };
    let client = client_for(db, &live_cfg)?;
    let texts = vec![text.to_string()];
    let response = if live_cfg.provider == "free" {
        request_free_translations(&client, &live_cfg, &texts)?
    } else {
        request_translations_adaptive(&client, &live_cfg, &texts)?
    };
    let translated = response.get("0").cloned().unwrap_or_default();
    if translated.trim().is_empty() || translated.trim() == text.trim() {
        return Ok(text.to_string());
    }
    let pair = vec![(text.to_string(), translated.clone())];
    let _ = tm_store_pairs_with_hint(db, &target, &live_cfg.source_lang, &pair);
    Ok(translated)
}

fn make_status(
    root: &Path,
    target_lang: &str,
    engine: Option<&EngineInfo>,
    project: Option<&TranslationProject>,
) -> AppResult<TranslationStatus> {
    make_status_with_tm(root, target_lang, engine, project, 0)
}

fn make_status_with_tm(
    root: &Path,
    target_lang: &str,
    engine: Option<&EngineInfo>,
    project: Option<&TranslationProject>,
    tm_total: usize,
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
        tm_total,
    })
}

pub fn status(db: &Db, root: &Path) -> AppResult<TranslationStatus> {
    let cfg = load_config(db)?;
    let engine = detect_engine(root);
    let project = load_project_optional(root, &cfg.target_lang)?;
    let tm_total = tm_count(db, &cfg.target_lang).unwrap_or(0);
    make_status_with_tm(root, &cfg.target_lang, engine.as_ref(), project.as_ref(), tm_total)
}

pub fn search_entries(
    db: &Db,
    root: &Path,
    query: &str,
    untranslated_only: bool,
    limit: usize,
) -> AppResult<TranslationSearchResult> {
    let config = load_config(db)?;
    let path = project_path(root, &config.target_lang)?;
    if !path.is_file() {
        return Ok(TranslationSearchResult {
            total: 0,
            rows: Vec::new(),
        });
    }
    let text = fs::read_to_string(&path)?;
    let project: TranslationProject = serde_json::from_str(&text).map_err(|e| {
        AppError::InvalidInput(format!("翻译工程文件损坏 {}: {e}", path.display()))
    })?;
    let q = query.trim().to_lowercase();
    let cap = limit.clamp(1, 200);
    let mut total = 0usize;
    let mut rows = Vec::new();
    for (idx, e) in project.entries.iter().enumerate() {
        if untranslated_only && !e.target.trim().is_empty() {
            continue;
        }
        if !q.is_empty() {
            let matched = e.source.to_lowercase().contains(&q)
                || e.target.to_lowercase().contains(&q)
                || e.file.to_lowercase().contains(&q)
                || idx.to_string() == q;
            if !matched {
                continue;
            }
        }
        total += 1;
        if rows.len() < cap {
            rows.push(TranslationEntryView {
                index: idx,
                file: e.file.clone(),
                kind: e.kind.clone(),
                source: e.source.clone(),
                target: e.target.clone(),
            });
        }
    }
    Ok(TranslationSearchResult { total, rows })
}

pub fn update_entry(
    db: &Db,
    root: &Path,
    index: usize,
    target: String,
    sync_same_source: bool,
) -> AppResult<TranslationStatus> {
    let config = load_config(db)?;
    let mut project = load_project(root, &config.target_lang)?;
    if index >= project.entries.len() {
        return Err(AppError::InvalidInput(format!(
            "译文条目索引越界：{index}"
        )));
    }
    let orig_source = project.entries[index].source.clone();
    project.entries[index].target = target.clone();
    if sync_same_source {
        for e in project.entries.iter_mut() {
            if e.source == orig_source {
                e.target = target.clone();
            }
        }
    }
    project.updated_at = now();
    save_project(root, &project)?;
    if config.use_tm && !target.trim().is_empty() && orig_source.trim() != target.trim() {
        let _ = tm_store_pairs(
            db,
            &config.target_lang,
            &[(orig_source, target)],
        );
    }
    status(db, root)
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
    if trimmed.is_empty() {
        return false;
    }
    let stripped = control_code_regex().replace_all(trimmed, "");
    let clean = stripped.trim();
    if clean.is_empty() {
        return false;
    }
    let mut has_alnum = false;
    let mut has_non_digit_alnum = false;
    for ch in clean.chars() {
        if ch.is_alphanumeric() {
            has_alnum = true;
            if !ch.is_ascii_digit() {
                has_non_digit_alnum = true;
            }
        }
    }
    if !has_alnum || !has_non_digit_alnum {
        return false;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return false;
    }
    // Skip asset filenames and snake_case code identifiers (no whitespace, pure ASCII).
    if !clean.chars().any(char::is_whitespace) && clean.is_ascii() {
        const ASSET_EXTS: &[&str] = &[
            ".png", ".jpg", ".jpeg", ".webp", ".ogg", ".wav", ".mp3", ".m4a",
            ".json", ".js", ".rpgmvp", ".rpgmvo", ".png_", ".ogg_",
        ];
        if ASSET_EXTS.iter().any(|ext| lower.ends_with(ext)) {
            return false;
        }
        if clean.contains('_')
            && clean
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
        {
            return false;
        }
    }
    true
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
    DATABASE_FILES.contains(&file_name) || file_name == "System.json" || is_map_file(file_name)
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
    let mut in_choice_help = false;
    for (index, command) in commands.iter().enumerate() {
        let code = command
            .get("code")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        let Some(parameters) = command.get("parameters").and_then(Value::as_array) else {
            in_choice_help = false;
            continue;
        };
        let command_base = format!("{list_base}/{index}");
        if code != 408 {
            in_choice_help = false;
        }
        match code {
            // RPG Maker MV/MZ: parameters[0] is faceName (image filename) and must
            // NEVER be translated. Only MZ has speakerName at parameters[4].
            101 => add_command_param(out, file, &command_base, parameters, 4, "speaker"),
            401 | 405 => add_command_param(out, file, &command_base, parameters, 0, "dialogue"),
            // MPP_ChoiceEX 等选项扩展插件：code=108 为固定标签（不可翻译），紧随的 code=408 为选项说明文本。
            108 => {
                if let Some(tag) = parameters.get(0).and_then(Value::as_str).map(str::trim) {
                    if tag == "選択肢ヘルプ"
                        || tag.eq_ignore_ascii_case("choiceHelp")
                        || tag.eq_ignore_ascii_case("choice_help")
                    {
                        in_choice_help = true;
                    }
                }
            }
            408 if in_choice_help => {
                add_command_param(out, file, &command_base, parameters, 0, "choice_help");
            }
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
    if file == "CommonEvents.json" {
        if let Some(items) = data.as_array() {
            for (index, item) in items.iter().enumerate() {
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

fn extract_entries(
    root: &Path,
    engine: &EngineInfo,
    backup: &Path,
) -> AppResult<Vec<TranslationEntry>> {
    if engine.engine == "vxace" {
        let vxace_entries =
            crate::rgss3::extract_vxace_entries(root, backup, is_translatable_text)?;
        let entries = vxace_entries
            .into_iter()
            .map(|entry| TranslationEntry {
                file: entry.file,
                pointer: entry.pointer,
                source: entry.source,
                target: String::new(),
                kind: entry.kind,
            })
            .collect::<Vec<_>>();
        return Ok(dedup_entries(entries));
    }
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
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV / MZ / VX Ace）".into()))?;
    let backup = backup_dir(root, &cfg.target_lang)?;
    let mut entries = extract_entries(root, &engine, &backup)?;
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
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本修改（目前支持 RPG Maker MV / MZ / VX Ace）".into()))?;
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
    if engine.engine == "vxace" {
        crate::rgss3::apply_vxace_translations(root, &backup, &grouped)?;
        project.applied_at = Some(now());
        project.updated_at = now();
        save_project(root, &project)?;
        return make_status(root, &cfg.target_lang, Some(&engine), Some(&project));
    }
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
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本修改（目前支持 RPG Maker MV / MZ / VX Ace）".into()))?;
    let mut project = load_project(root, &cfg.target_lang)?;
    let backup = backup_dir(root, &cfg.target_lang)?;
    if engine.engine == "vxace" {
        crate::rgss3::restore_vxace_translations(root, &backup)?;
        project.applied_at = None;
        project.updated_at = now();
        save_project(root, &project)?;
        return make_status(root, &cfg.target_lang, Some(&engine), Some(&project));
    }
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
    let mut trimmed_map: HashMap<String, &str> = HashMap::new();
    for (key, value) in map {
        if !mtool_is_usable(key, value) {
            continue;
        }
        exact.insert(key.as_str(), value.as_str());
        let norm = normalize_mtool_key(key);
        let trim = norm.trim().to_string();
        normalized.insert(norm, value.as_str());
        if !trim.is_empty() {
            trimmed_map.entry(trim).or_insert(value.as_str());
        }
    }

    let mut matched = 0usize;
    let mut updated = 0usize;
    let mut skipped = 0usize;
    for entry in &mut project.entries {
        let norm_src = normalize_mtool_key(&entry.source);
        let target: Option<String> = exact
            .get(entry.source.as_str())
            .map(|v| (*v).to_string())
            .or_else(|| normalized.get(&norm_src).map(|v| (*v).to_string()))
            .or_else(|| {
                let trim_src = norm_src.trim();
                let found = trimmed_map.get(trim_src)?;
                let leading_len = entry.source.len() - entry.source.trim_start().len();
                let trailing_len = entry.source.len() - entry.source.trim_end().len();
                let leading = &entry.source[..leading_len];
                let trailing = &entry.source[entry.source.len() - trailing_len..];
                Some(format!("{leading}{}{trailing}", found.trim()))
            });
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
        entry.target = target;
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
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV / MZ / VX Ace）".into()))?;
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
        if cfg.use_tm {
            let pairs: Vec<(String, String)> = map
                .iter()
                .filter(|(k, v)| mtool_is_usable(k, v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let _ = tm_store_pairs(db, &cfg.target_lang, &pairs);
        }
    }
    let tm_total = tm_count(db, &cfg.target_lang).unwrap_or(0);
    let status = make_status_with_tm(root, &cfg.target_lang, Some(&engine), Some(&project), tm_total)?;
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

pub fn export_mtool(db: &Db, root: &Path, file: &Path) -> AppResult<TranslationExportResult> {
    let cfg = load_config(db)?;
    validate_language(&cfg.target_lang)?;
    let engine = detect_engine(root);
    let project = load_project(root, &cfg.target_lang)?;
    let mut exported_map: BTreeMap<String, String> = BTreeMap::new();
    for entry in &project.entries {
        let target = entry.target.trim();
        if !target.is_empty() {
            exported_map
                .entry(entry.source.clone())
                .or_insert_with(|| entry.target.clone());
        }
    }
    if exported_map.is_empty() {
        return Err(AppError::InvalidInput("当前没有可导出的已翻译文本".into()));
    }
    if let Some(parent) = file.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let bytes = serde_json::to_vec_pretty(&exported_map)
        .map_err(|e| AppError::Internal(format!("序列化 MTool 翻译文件失败: {e}")))?;
    write_atomic(file, &bytes)?;
    let status = make_status(root, &cfg.target_lang, engine.as_ref(), Some(&project))?;
    Ok(TranslationExportResult {
        file: file.to_string_lossy().to_string(),
        exported: exported_map.len(),
        status,
    })
}

fn client_for(db: &Db, cfg: &TranslationConfig) -> AppResult<Client> {
    if cfg.provider == "online" || cfg.provider == "free" {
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

fn control_code_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\\(?:[A-Za-z]+(?:\[\d+\]|<[^>]*>)|[.|!><{}$G^\\])|%\d+")
            .expect("valid RPG Maker control code regex")
    })
}

fn placeholder_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)xsaku\s*(\d+)\s*x").expect("valid placeholder regex"))
}

fn google_sep_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\r?\n?[ \t]*xsakusepx[ \t]*\r?\n?").expect("valid google sep regex"))
}

fn protect_control_codes(text: &str) -> (String, Vec<String>) {
    let mut saved = Vec::new();
    let replaced = control_code_regex().replace_all(text, |caps: &regex::Captures| {
        let index = saved.len();
        saved.push(caps[0].to_string());
        format!("XSAKU{index}X")
    });
    (replaced.into_owned(), saved)
}

fn restore_control_codes(translated: &str, saved: &[String]) -> String {
    if saved.is_empty() {
        return translated.to_string();
    }
    placeholder_regex()
        .replace_all(translated, |caps: &regex::Captures| {
            caps.get(1)
                .and_then(|m| m.as_str().parse::<usize>().ok())
                .and_then(|idx| saved.get(idx))
                .cloned()
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned()
}

fn google_lang_code(code: &str, source: bool) -> String {
    let lower = code.trim().to_ascii_lowercase();
    if lower.is_empty() || (source && lower == "auto") {
        return "auto".to_string();
    }
    match lower.as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-sg" => "zh-CN".to_string(),
        "zh-tw" | "zh-hant" | "zh-hk" | "zh-mo" => "zh-TW".to_string(),
        "ja" | "jp" => "ja".to_string(),
        "ko" | "kr" => "ko".to_string(),
        "en" => "en".to_string(),
        _ => code.trim().to_string(),
    }
}

fn parse_google_single_response(text: &str) -> AppResult<String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| AppError::Network(format!("谷歌翻译接口返回的不是 JSON: {}", snippet(text))))?;
    let sentences = value
        .as_array()
        .and_then(|root| root.first())
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Network(format!("谷歌翻译返回格式异常: {}", snippet(text))))?;
    let mut combined = String::new();
    for seg in sentences {
        if let Some(piece) = seg.as_array().and_then(|a| a.first()).and_then(Value::as_str) {
            combined.push_str(piece);
        }
    }
    if combined.is_empty() {
        return Err(AppError::Network(format!("谷歌翻译返回空译文: {}", snippet(text))));
    }
    Ok(combined)
}

fn request_google_raw(client: &Client, cfg: &TranslationConfig, text: &str) -> AppResult<String> {
    const MAX_ATTEMPTS: usize = 4;
    let sl = google_lang_code(&cfg.source_lang, true);
    let tl = google_lang_code(&cfg.target_lang, false);
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl={}&tl={}&dt=t",
        urlencoding::encode(&sl),
        urlencoding::encode(&tl)
    );
    let form_body = format!("q={}", urlencoding::encode(text));
    let mut last_error = String::new();
    for attempt in 0..MAX_ATTEMPTS {
        let response = match client
            .post(&url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded; charset=utf-8",
            )
            .body(form_body.clone())
            .send()
        {
            Ok(response) => response,
            Err(error) => {
                last_error = format!("谷歌翻译请求失败: {error}");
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
        let body = response
            .text()
            .map_err(|e| AppError::Network(format!("读取谷歌翻译响应失败: {e}")))?;
        if !status.is_success() {
            let retryable = status.as_u16() == 429 || status.is_server_error();
            if retryable && attempt + 1 < MAX_ATTEMPTS {
                let backoff = 1u64 << attempt.min(3);
                let seconds = retry_after.unwrap_or(backoff).clamp(1, 20);
                std::thread::sleep(Duration::from_secs(seconds));
                continue;
            }
            return Err(AppError::Network(format!(
                "谷歌翻译接口 HTTP {}: {}",
                status.as_u16(),
                snippet(&body)
            )));
        }
        return parse_google_single_response(&body);
    }
    Err(AppError::Network(format!(
        "{last_error}（已重试 {MAX_ATTEMPTS} 次）"
    )))
}

fn split_google_batch(translated: &str, expected_len: usize) -> Option<Vec<String>> {
    let parts: Vec<String> = google_sep_regex()
        .split(translated)
        .map(|s| s.to_string())
        .collect();
    if parts.len() == expected_len {
        Some(parts)
    } else {
        None
    }
}

fn request_google_translations_adaptive(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    if texts.is_empty() {
        return Ok(HashMap::new());
    }
    if texts.len() == 1 {
        let translated = request_google_raw(client, cfg, &texts[0])?;
        let mut out = HashMap::new();
        out.insert("0".to_string(), translated);
        return Ok(out);
    }

    let contains_sep = texts
        .iter()
        .any(|t| t.to_ascii_lowercase().contains("xsakusepx"));
    if !contains_sep {
        let joined = texts.join(&format!("\n{GOOGLE_BATCH_SEP}\n"));
        match request_google_raw(client, cfg, &joined) {
            Ok(combined) => {
                if let Some(parts) = split_google_batch(&combined, texts.len()) {
                    let mut out = HashMap::with_capacity(texts.len());
                    for (idx, part) in parts.into_iter().enumerate() {
                        out.insert(idx.to_string(), part);
                    }
                    return Ok(out);
                }
            }
            Err(err) => {
                // Only halve on request-size/parse issues; propagate hard network/rate-limit errors
                // so auto-fallback can immediately switch to Bing instead of hammering Google.
                let msg = err.to_string();
                let should_split = msg.contains("HTTP 400") || msg.contains("HTTP 413") || msg.contains("HTTP 414");
                if !should_split {
                    return Err(err);
                }
            }
        }
    }

    let middle = texts.len() / 2;
    let mut left = request_google_translations_adaptive(client, cfg, &texts[..middle])?;
    let right = request_google_translations_adaptive(client, cfg, &texts[middle..])?;
    for (key, value) in right {
        let index = key
            .parse::<usize>()
            .map_err(|_| AppError::Internal(format!("谷歌翻译响应索引无效: {key}")))?;
        left.insert((index + middle).to_string(), value);
    }
    Ok(left)
}

fn request_bing_translations_adaptive(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    match request_bing_translations(client, cfg, texts) {
        Ok(res) => Ok(res),
        Err(err) if texts.len() > 1 => {
            let msg = err.to_string();
            let should_split = msg.contains("HTTP 400")
                || msg.contains("HTTP 413")
                || msg.contains("返回条数不一致");
            if !should_split {
                return Err(err);
            }
            let middle = texts.len() / 2;
            let mut left = request_bing_translations_adaptive(client, cfg, &texts[..middle])?;
            let right = request_bing_translations_adaptive(client, cfg, &texts[middle..])?;
            for (key, value) in right {
                let index = key
                    .parse::<usize>()
                    .map_err(|_| AppError::Internal(format!("微软翻译响应索引无效: {key}")))?;
                left.insert((index + middle).to_string(), value);
            }
            Ok(left)
        }
        Err(err) => Err(err),
    }
}

fn build_direct_client(timeout_secs: u64) -> AppResult<Client> {
    Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36 Edg/126.0.0.0")
        .no_proxy()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| AppError::Network(format!("创建直连翻译客户端失败: {e}")))
}

#[derive(Default)]
struct ChannelHealth {
    bing_cooldown_until: Option<Instant>,
    google_cooldown_until: Option<Instant>,
}

impl ChannelHealth {
    fn bing_available(&self) -> bool {
        self.bing_cooldown_until
            .map(|until| Instant::now() >= until)
            .unwrap_or(true)
    }

    fn google_available(&self) -> bool {
        self.google_cooldown_until
            .map(|until| Instant::now() >= until)
            .unwrap_or(true)
    }

    fn cool_bing(&mut self, secs: u64) {
        self.bing_cooldown_until = Some(Instant::now() + Duration::from_secs(secs));
    }

    fn cool_google(&mut self, secs: u64) {
        self.google_cooldown_until = Some(Instant::now() + Duration::from_secs(secs));
    }
}

fn request_bing_direct_or_proxy(
    direct_client: &Client,
    proxy_client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    // Microsoft Edge translation works directly in China (~500ms); fall back to proxy client only if direct fails.
    match request_bing_translations_adaptive(direct_client, cfg, texts) {
        Ok(res) => Ok(res),
        Err(direct_err) => {
            let msg = direct_err.to_string();
            let is_rate_limit = msg.contains("HTTP 429") || msg.contains("HTTP 503");
            if is_rate_limit {
                return Err(direct_err);
            }
            request_bing_translations_adaptive(proxy_client, cfg, texts).map_err(|_| direct_err)
        }
    }
}

fn request_free_translations_pooled(
    direct_client: &Client,
    proxy_client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
    health: Option<&Arc<Mutex<ChannelHealth>>>,
) -> AppResult<(HashMap<String, String>, &'static str)> {
    let mut protected_texts = Vec::with_capacity(texts.len());
    let mut saved_codes = Vec::with_capacity(texts.len());
    for text in texts {
        let (protected, codes) = protect_control_codes(text);
        protected_texts.push(protected);
        saved_codes.push(codes);
    }

    let (raw_map, used_engine) = match cfg.free_engine.as_str() {
        "google" => (
            request_google_translations_adaptive(proxy_client, cfg, &protected_texts)?,
            "谷歌免费",
        ),
        "bing" => (
            request_bing_direct_or_proxy(direct_client, proxy_client, cfg, &protected_texts)?,
            "必应直连",
        ),
        _ => {
            // CN-first auto routing with circuit breaker:
            // Primary: Bing direct (works without VPN in CN at high concurrency).
            // Secondary: Google (only if not cooled down by timeout/429).
            let (bing_ok, google_ok) = health
                .and_then(|h| h.lock().ok().map(|g| (g.bing_available(), g.google_available())))
                .unwrap_or((true, true));

            if bing_ok || !google_ok {
                match request_bing_direct_or_proxy(direct_client, proxy_client, cfg, &protected_texts) {
                    Ok(res) => (res, "必应直连"),
                    Err(bing_err) => {
                        if let Some(h) = health {
                            if let Ok(mut g) = h.lock() {
                                g.cool_bing(5);
                            }
                        }
                        if google_ok {
                            match request_google_translations_adaptive(proxy_client, cfg, &protected_texts) {
                                Ok(res) => (res, "谷歌免费"),
                                Err(google_err) => {
                                    if let Some(h) = health {
                                        if let Ok(mut g) = h.lock() {
                                            g.cool_google(60);
                                        }
                                    }
                                    return Err(AppError::Network(format!(
                                        "免费翻译双通道均失败（必应：{bing_err}；谷歌：{google_err}）"
                                    )));
                                }
                            }
                        } else {
                            return Err(bing_err);
                        }
                    }
                }
            } else {
                match request_google_translations_adaptive(proxy_client, cfg, &protected_texts) {
                    Ok(res) => (res, "谷歌免费"),
                    Err(google_err) => {
                        if let Some(h) = health {
                            if let Ok(mut g) = h.lock() {
                                g.cool_google(60);
                            }
                        }
                        match request_bing_direct_or_proxy(direct_client, proxy_client, cfg, &protected_texts) {
                            Ok(res) => (res, "必应直连"),
                            Err(bing_err) => {
                                return Err(AppError::Network(format!(
                                    "免费翻译双通道均失败（谷歌：{google_err}；必应：{bing_err}）"
                                )));
                            }
                        }
                    }
                }
            }
        }
    };

    let mut restored = HashMap::with_capacity(raw_map.len());
    for (idx, codes) in saved_codes.iter().enumerate() {
        let key = idx.to_string();
        if let Some(translated) = raw_map.get(&key) {
            restored.insert(key, restore_control_codes(translated, codes));
        }
    }
    Ok((restored, used_engine))
}

fn request_free_translations(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    let direct_client = build_direct_client(45).unwrap_or_else(|_| client.clone());
    let (map, _) = request_free_translations_pooled(&direct_client, client, cfg, texts, None)?;
    Ok(map)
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
    const MAX_ATTEMPTS: usize = 4;

    let (base, model, api_key) = cfg.active();
    let source_label = if cfg.source_lang.eq_ignore_ascii_case("auto") {
        "the detected source language".to_string()
    } else {
        language_label(&cfg.source_lang)
    };
    let target_label = language_label(&cfg.target_lang);
    let mut system = format!(
        "You are a professional RPG and visual novel localization translator. Translate every string value in the JSON object from {source_label} into natural, idiomatic {target_label}. Return ONLY a valid JSON object with the exact same keys and translated string values. Preserve all RPG Maker control codes and placeholders (such as \\N[1], \\C[2], \\V[1], \\I[1], \\., \\|, %1, line breaks, and markup) verbatim. Do not add explanations, notes, or markdown."
    );
    if !cfg.custom_prompt.trim().is_empty() {
        system.push_str("\nAdditional instructions / glossary:\n");
        system.push_str(cfg.custom_prompt.trim());
    }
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
        let is_ollama = base.contains("11434") || base.to_ascii_lowercase().contains("ollama");
        if is_ollama {
            if let Some(object) = body.as_object_mut() {
                object.insert("response_format".into(), json!({"type": "json_object"}));
                object.insert("keep_alive".into(), json!("5m"));
                object.insert("options".into(), json!({"repeat_penalty": 1.15}));
            }
        }
    } else if cfg.provider == "online" {
        // Request JSON object output on OpenAI-compatible APIs that support it.
        let lower_base = base.to_ascii_lowercase();
        let supports_json_mode = lower_base.contains("deepseek.com")
            || lower_base.contains("openai.com")
            || lower_base.contains("siliconflow");
        if supports_json_mode {
            if let Some(object) = body.as_object_mut() {
                object.insert("response_format".into(), json!({"type": "json_object"}));
            }
        }
    }
    let url = chat_url(base);
    let mut last_error = String::new();
    for attempt in 0..MAX_ATTEMPTS {
        let mut request = client.post(&url).json(&body);
        if !api_key.trim().is_empty() {
            request = request.bearer_auth(api_key.trim());
        }
        let response = match request.send() {
            Ok(resp) => resp,
            Err(error) => {
                last_error = format!("翻译请求失败: {error}");
                if attempt + 1 >= MAX_ATTEMPTS {
                    return Err(AppError::Network(last_error));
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
            .map_err(|e| AppError::Network(format!("读取翻译响应失败: {e}")))?;
        if !status.is_success() {
            let code = status.as_u16();
            // Retry rate limits and gateway errors with backoff before giving up or halving.
            let transient = code == 429 || matches!(code, 502 | 503 | 504);
            if transient && attempt + 1 < MAX_ATTEMPTS {
                let backoff = 1u64 << attempt.min(3);
                let seconds = retry_after.unwrap_or(backoff).clamp(1, 30);
                std::thread::sleep(Duration::from_secs(seconds));
                continue;
            }
            return Err(AppError::Network(format!(
                "翻译接口 HTTP {}: {}",
                code,
                snippet(&text)
            )));
        }
        let parsed_body: Value = serde_json::from_str(&text).map_err(|_| {
            AppError::Network(format!("翻译接口返回的不是 JSON: {}", snippet(&text)))
        })?;
        let content = parsed_body
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .or_else(|| parsed_body.pointer("/choices/0/text").and_then(Value::as_str))
            .ok_or_else(|| {
                AppError::Network(format!(
                    "翻译接口返回格式异常: {}",
                    snippet(&text)
                ))
            })?;
        return parse_translation_map(content).ok_or_else(|| {
            AppError::Network(format!(
                "模型没有返回有效的 JSON 译文: {}",
                snippet(content)
            ))
        });
    }
    Err(AppError::Network(format!(
        "{last_error}（已重试 {MAX_ATTEMPTS} 次）"
    )))
}

fn is_splittable_llm_failure(error: &AppError) -> bool {
    matches!(error, AppError::Network(message) if
        message.contains("模型没有返回有效的 JSON 译文")
        || message.contains("HTTP 500")
        || message.contains("HTTP 502")
        || message.contains("HTTP 503")
        || message.contains("HTTP 504")
        || message.contains("timed out")
    )
}

/// 参考 GalTransl 的 smartRetry / AiNiee 的拆分重试 + 漏 key 补译：
/// 1) JSON 损坏/HTTP 500/超时时二分拆批重试；
/// 2) 若整批返回但漏掉少量 key，自动仅针对漏掉的条目补译一次。
fn request_translations_adaptive(
    client: &Client,
    cfg: &TranslationConfig,
    texts: &[String],
) -> AppResult<HashMap<String, String>> {
    match request_translations(client, cfg, texts) {
        Ok(mut response) => {
            if texts.len() > 1 {
                let missing: Vec<(usize, String)> = texts
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| {
                        response
                            .get(&idx.to_string())
                            .map(|v| v.trim().is_empty())
                            .unwrap_or(true)
                    })
                    .map(|(idx, s)| (idx, s.clone()))
                    .collect();
                if !missing.is_empty() && missing.len() < texts.len() {
                    let retry_texts: Vec<String> = missing.iter().map(|(_, s)| s.clone()).collect();
                    if let Ok(filled) = request_translations(client, cfg, &retry_texts) {
                        for (pos, (orig_idx, _)) in missing.iter().enumerate() {
                            if let Some(val) = filled.get(&pos.to_string()) {
                                if !val.trim().is_empty() {
                                    response.insert(orig_idx.to_string(), val.clone());
                                }
                            }
                        }
                    }
                }
            }
            Ok(response)
        }
        Err(error) if is_splittable_llm_failure(&error) && texts.len() > 1 => {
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

fn collect_next_batch(
    project: &TranslationProject,
    max_items: usize,
    max_chars: usize,
) -> Vec<String> {
    collect_disjoint_batches(project, 1, max_items, max_chars)
        .into_iter()
        .next()
        .unwrap_or_default()
}

fn collect_disjoint_batches(
    project: &TranslationProject,
    max_batches: usize,
    max_items: usize,
    max_chars: usize,
) -> Vec<Vec<String>> {
    if max_batches == 0 || max_items == 0 {
        return Vec::new();
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut batches: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut current_chars = 0usize;

    for entry in &project.entries {
        if !entry.target.trim().is_empty() {
            continue;
        }
        if !seen.insert(entry.source.as_str()) {
            continue;
        }
        let len = entry.source.chars().count();
        if !current.is_empty() && (current.len() >= max_items || current_chars + len > max_chars) {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
            if batches.len() >= max_batches {
                return batches;
            }
        }
        current_chars += len;
        current.push(entry.source.clone());
        if current.len() >= max_items {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
            if batches.len() >= max_batches {
                return batches;
            }
        }
    }
    if !current.is_empty() && batches.len() < max_batches {
        batches.push(current);
    }
    batches
}

fn apply_batch_translations(
    project: &mut TranslationProject,
    batch: &[String],
    response: &HashMap<String, String>,
) -> usize {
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
    translated
}

pub fn translate_batch(db: &Db, root: &Path) -> AppResult<TranslationBatchResult> {
    let cfg = load_config(db)?;
    validate_config(&cfg)?;
    let engine = detect_engine(root)
        .ok_or_else(|| AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV / MZ / VX Ace）".into()))?;
    let mut project = load_project(root, &cfg.target_lang)?;

    let client = client_for(db, &cfg)?;

    if cfg.provider == "online" {
        let worker_count = cfg.online_concurrency.clamp(1, 10);
        let batches = collect_disjoint_batches(&project, worker_count, cfg.batch_size, LLM_MAX_BATCH_CHARS);
        if batches.is_empty() {
            let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
            return Ok(TranslationBatchResult {
                batch: 0,
                translated: 0,
                remaining: status.pending,
                total: status.total,
                status,
            });
        }

        let results: Vec<(Vec<String>, AppResult<HashMap<String, String>>)> = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(batches.len());
            for batch in batches {
                let client_ref = &client;
                let cfg_ref = &cfg;
                handles.push(scope.spawn(move || {
                    let res = request_translations_adaptive(client_ref, cfg_ref, &batch);
                    (batch, res)
                }));
            }
            handles
                .into_iter()
                .map(|h| {
                    h.join().unwrap_or_else(|_| {
                        (
                            Vec::new(),
                            Err(AppError::Internal("在线翻译并发线程异常终止".into())),
                        )
                    })
                })
                .collect()
        });

        let mut total_batch_items = 0usize;
        let mut total_translated = 0usize;
        let mut first_error: Option<AppError> = None;
        for (batch, res) in results {
            match res {
                Ok(map) => {
                    let applied = apply_batch_translations(&mut project, &batch, &map);
                    if applied > 0 {
                        total_batch_items += batch.len();
                        total_translated += applied;
                    }
                }
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
        if total_translated == 0 {
            if let Some(err) = first_error {
                return Err(err);
            }
            return Err(AppError::Network(
                "翻译接口没有返回任何可用译文，请检查模型/接口设置".into(),
            ));
        }

        project.updated_at = now();
        save_project(root, &project)?;
        let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
        return Ok(TranslationBatchResult {
            batch: total_batch_items,
            translated: total_translated,
            remaining: status.pending,
            total: status.total,
            status,
        });
    }

    let (max_rounds, max_chars) = if cfg.provider == "free" {
        (FREE_ROUNDS_PER_CALL, FREE_MAX_BATCH_CHARS)
    } else {
        (1usize, LOCAL_MAX_BATCH_CHARS)
    };

    let first_batch = collect_next_batch(&project, cfg.batch_size, max_chars);
    if first_batch.is_empty() {
        let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
        return Ok(TranslationBatchResult {
            batch: 0,
            translated: 0,
            remaining: status.pending,
            total: status.total,
            status,
        });
    }

    let started = Instant::now();
    let mut total_batch_items = 0usize;
    let mut total_translated = 0usize;
    let mut pending_batch = Some(first_batch);

    for round in 0..max_rounds {
        if round > 0 && started.elapsed() >= Duration::from_secs(FREE_ROUND_BUDGET_SECS) {
            break;
        }
        let batch = match pending_batch.take() {
            Some(b) => b,
            None => collect_next_batch(&project, cfg.batch_size, max_chars),
        };
        if batch.is_empty() {
            break;
        }
        let response = if cfg.provider == "free" {
            request_free_translations(&client, &cfg, &batch)
        } else {
            request_translations_adaptive(&client, &cfg, &batch)
        };
        let response = match response {
            Ok(map) => map,
            Err(err) => {
                if total_translated > 0 {
                    break;
                }
                return Err(err);
            }
        };

        let round_translated = apply_batch_translations(&mut project, &batch, &response);
        if round_translated == 0 {
            if total_translated > 0 {
                break;
            }
            return Err(AppError::Network(
                "翻译接口没有返回任何可用译文，请检查模型/接口设置".into(),
            ));
        }
        total_batch_items += batch.len();
        total_translated += round_translated;

        if cfg.provider == "free" && round + 1 < max_rounds {
            std::thread::sleep(Duration::from_millis(350));
        }
    }

    project.updated_at = now();
    save_project(root, &project)?;
    let status = make_status(root, &cfg.target_lang, Some(&engine), Some(&project))?;
    Ok(TranslationBatchResult {
        batch: total_batch_items,
        translated: total_translated,
        remaining: status.pending,
        total: status.total,
        status,
    })
}

fn derive_ollama_tags_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let without_chat = trimmed.strip_suffix("/chat/completions").unwrap_or(trimmed);
    let stripped = without_chat
        .strip_suffix("/v1")
        .unwrap_or(without_chat)
        .trim_end_matches('/');
    format!("{stripped}/api/tags")
}

fn parse_model_list_response(raw: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    if let Some(models) = value.get("models").and_then(Value::as_array) {
        for item in models {
            if let Some(name) = item.get("name").and_then(Value::as_str) {
                if !name.trim().is_empty() {
                    names.push(name.trim().to_string());
                }
            }
        }
    }
    if names.is_empty() {
        if let Some(data) = value.get("data").and_then(Value::as_array) {
            for item in data {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    if !id.trim().is_empty() {
                        names.push(id.trim().to_string());
                    }
                }
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

pub fn list_local_models(base_url: &str) -> AppResult<Vec<String>> {
    let base = normalize_url(base_url, "http://127.0.0.1:11434/v1");
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err(AppError::InvalidInput("本地接口地址必须以 http:// 或 https:// 开头".into()));
    }
    let client = Client::builder()
        .user_agent("SakuGame/0.9.0")
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| AppError::Network(format!("创建本地探测客户端失败: {e}")))?;

    let tags_url = derive_ollama_tags_url(&base);
    if let Ok(resp) = client.get(&tags_url).send() {
        if resp.status().is_success() {
            if let Ok(text) = resp.text() {
                let models = parse_model_list_response(&text);
                if !models.is_empty() {
                    return Ok(models);
                }
            }
        }
    }

    let models_url = format!("{}/models", base.strip_suffix("/chat/completions").unwrap_or(&base).trim_end_matches('/'));
    let resp = client
        .get(&models_url)
        .send()
        .map_err(|e| AppError::Network(format!("连接本地模型服务失败（请确认 Ollama/LM Studio 已启动）: {e}")))?;
    if !resp.status().is_success() {
        return Err(AppError::Network(format!(
            "读取本地模型列表失败: HTTP {}",
            resp.status().as_u16()
        )));
    }
    let text = resp
        .text()
        .map_err(|e| AppError::Network(format!("读取本地模型列表响应失败: {e}")))?;
    Ok(parse_model_list_response(&text))
}

#[derive(Default)]
struct RunnerState {
    running: bool,
    game_id: Option<i64>,
    done: bool,
    cancelled: bool,
    error: Option<String>,
    total: usize,
    translated: usize,
    pending: usize,
    session_translated: usize,
    tm_hits: usize,
    active_engine: String,
    started_at: Option<Instant>,
    finished_elapsed_ms: u64,
    cancel_flag: Arc<AtomicBool>,
}

impl RunnerState {
    fn to_snapshot(&self, tm_total: usize) -> TranslationJobSnapshot {
        let elapsed_ms = if self.running {
            self.started_at
                .map(|s| s.elapsed().as_millis() as u64)
                .unwrap_or(0)
        } else {
            self.finished_elapsed_ms
        };
        let secs = (elapsed_ms as f64) / 1000.0;
        let speed_per_sec = if secs > 0.05 {
            ((self.session_translated as f64 / secs) * 10.0).round() / 10.0
        } else {
            0.0
        };
        TranslationJobSnapshot {
            running: self.running,
            game_id: self.game_id,
            done: self.done,
            cancelled: self.cancelled,
            error: self.error.clone(),
            total: self.total,
            translated: self.translated,
            pending: self.pending,
            session_translated: self.session_translated,
            tm_hits: self.tm_hits,
            tm_total,
            elapsed_ms,
            speed_per_sec,
            active_engine: self.active_engine.clone(),
        }
    }
}

#[derive(Default)]
pub struct TranslationRunner {
    inner: Arc<Mutex<RunnerState>>,
}

impl TranslationRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request_stop(&self) {
        if let Ok(state) = self.inner.lock() {
            state.cancel_flag.store(true, Ordering::SeqCst);
        }
    }

    pub fn snapshot(&self, db: &Db, game_id: Option<i64>) -> AppResult<TranslationJobSnapshot> {
        let cfg = load_config(db)?;
        let tm_total = tm_count(db, &cfg.target_lang).unwrap_or(0);
        let state = self
            .inner
            .lock()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        if let Some(req_id) = game_id {
            if state.game_id != Some(req_id) {
                return Ok(TranslationJobSnapshot {
                    running: state.running,
                    game_id: state.game_id,
                    done: false,
                    cancelled: false,
                    error: None,
                    total: 0,
                    translated: 0,
                    pending: 0,
                    session_translated: 0,
                    tm_hits: 0,
                    tm_total,
                    elapsed_ms: 0,
                    speed_per_sec: 0.0,
                    active_engine: state.active_engine.clone(),
                });
            }
        }
        Ok(state.to_snapshot(tm_total))
    }

    pub fn start_job(
        &self,
        db: Arc<Db>,
        game_id: i64,
        root: PathBuf,
    ) -> AppResult<TranslationJobSnapshot> {
        let cfg = load_config(&db)?;
        validate_config(&cfg)?;
        let _engine = detect_engine(&root).ok_or_else(|| {
            AppError::InvalidInput("暂不支持该游戏引擎的文本翻译（目前支持 RPG Maker MV / MZ / VX Ace）".into())
        })?;
        let mut project = load_project(&root, &cfg.target_lang)?;

        {
            let state = self
                .inner
                .lock()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            if state.running {
                return Err(AppError::InvalidInput(
                    "已有翻译任务正在运行，请等待完成或先点击停止".into(),
                ));
            }
        }

        let tm_hits = if cfg.use_tm {
            tm_lookup_project(&db, &mut project).unwrap_or(0)
        } else {
            0
        };
        let total = project.entries.len();
        let initial_translated = project
            .entries
            .iter()
            .filter(|e| !e.target.trim().is_empty())
            .count();
        let initial_pending = total.saturating_sub(initial_translated);

        let (worker_count, max_chars, initial_engine_label) = match cfg.provider.as_str() {
            "free" => (
                cfg.free_concurrency.clamp(1, 12),
                FREE_MAX_BATCH_CHARS,
                match cfg.free_engine.as_str() {
                    "google" => "谷歌免费",
                    "bing" => "必应直连",
                    _ => "必应直连（自动）",
                }
                .to_string(),
            ),
            "online" => (
                cfg.online_concurrency.clamp(1, 10),
                LLM_MAX_BATCH_CHARS,
                format!("在线 API ({})", cfg.online_model),
            ),
            _ => (1usize, LOCAL_MAX_BATCH_CHARS, format!("本地模型 ({})", cfg.local_model)),
        };

        let batches = collect_disjoint_batches(&project, usize::MAX, cfg.batch_size, max_chars);
        let tm_total = tm_count(&db, &cfg.target_lang).unwrap_or(0);

        if batches.is_empty() {
            if tm_hits > 0 {
                project.updated_at = now();
                save_project(&root, &project)?;
            }
            let mut state = self
                .inner
                .lock()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            state.running = false;
            state.game_id = Some(game_id);
            state.done = true;
            state.cancelled = false;
            state.error = None;
            state.total = total;
            state.translated = initial_translated;
            state.pending = initial_pending;
            state.session_translated = tm_hits;
            state.tm_hits = tm_hits;
            state.active_engine = if tm_hits > 0 {
                "翻译记忆库命中".to_string()
            } else {
                initial_engine_label
            };
            state.started_at = None;
            state.finished_elapsed_ms = 0;
            return Ok(state.to_snapshot(tm_total));
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let snap = {
            let mut state = self
                .inner
                .lock()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            state.running = true;
            state.game_id = Some(game_id);
            state.done = false;
            state.cancelled = false;
            state.error = None;
            state.total = total;
            state.translated = initial_translated;
            state.pending = initial_pending;
            state.session_translated = tm_hits;
            state.tm_hits = tm_hits;
            state.active_engine = initial_engine_label;
            state.started_at = Some(started);
            state.finished_elapsed_ms = 0;
            state.cancel_flag = cancel_flag.clone();
            state.to_snapshot(tm_total)
        };

        let inner = self.inner.clone();
        std::thread::spawn(move || {
            run_background_job(
                inner,
                db,
                root,
                cfg,
                project,
                batches,
                worker_count,
                tm_hits,
                cancel_flag,
                started,
            );
        });

        Ok(snap)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_background_job(
    inner: Arc<Mutex<RunnerState>>,
    db: Arc<Db>,
    root: PathBuf,
    cfg: TranslationConfig,
    project: TranslationProject,
    batches: Vec<Vec<String>>,
    worker_count: usize,
    tm_hits: usize,
    cancel_flag: Arc<AtomicBool>,
    started: Instant,
) {
    let proxy_client = match client_for(&db, &cfg) {
        Ok(c) => c,
        Err(err) => {
            if let Ok(mut s) = inner.lock() {
                s.running = false;
                s.done = true;
                s.error = Some(err.to_string());
                s.finished_elapsed_ms = started.elapsed().as_millis() as u64;
            }
            return;
        }
    };
    let direct_client = build_direct_client(45).unwrap_or_else(|_| proxy_client.clone());

    let queue = Arc::new(Mutex::new(VecDeque::from(batches)));
    let project_arc = Arc::new(Mutex::new(project));
    let pending_tm: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let health = Arc::new(Mutex::new(ChannelHealth::default()));
    let flush_lock = Arc::new(Mutex::new(Instant::now()));
    let dirty_entries = Arc::new(AtomicUsize::new(tm_hits));
    let consecutive_errors = Arc::new(AtomicUsize::new(0));
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let max_consecutive_errors = (worker_count * 2).max(4);

    let effective_workers = worker_count.max(1);
    std::thread::scope(|scope| {
        for _ in 0..effective_workers {
            let queue = queue.clone();
            let project_arc = project_arc.clone();
            let pending_tm = pending_tm.clone();
            let health = health.clone();
            let flush_lock = flush_lock.clone();
            let dirty_entries = dirty_entries.clone();
            let consecutive_errors = consecutive_errors.clone();
            let last_error = last_error.clone();
            let cancel_flag = cancel_flag.clone();
            let inner = inner.clone();
            let db = db.clone();
            let root = root.clone();
            let cfg = cfg.clone();
            let direct_ref = &direct_client;
            let proxy_ref = &proxy_client;

            scope.spawn(move || loop {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }
                let batch = {
                    let Ok(mut q) = queue.lock() else {
                        break;
                    };
                    q.pop_front()
                };
                let Some(batch) = batch else {
                    break;
                };

                let translated_res: AppResult<(HashMap<String, String>, Option<&'static str>)> =
                    if cfg.provider == "free" {
                        request_free_translations_pooled(
                            direct_ref,
                            proxy_ref,
                            &cfg,
                            &batch,
                            Some(&health),
                        )
                        .map(|(m, eng)| (m, Some(eng)))
                    } else {
                        request_translations_adaptive(proxy_ref, &cfg, &batch)
                            .map(|m| (m, None))
                    };

                match translated_res {
                    Ok((map, used_engine)) => {
                        consecutive_errors.store(0, Ordering::Relaxed);
                        let (applied, new_pairs, total, translated_count) = {
                            let Ok(mut proj) = project_arc.lock() else {
                                break;
                            };
                            let applied = apply_batch_translations(&mut proj, &batch, &map);
                            let mut pairs = Vec::new();
                            if cfg.use_tm && applied > 0 {
                                for (idx, src) in batch.iter().enumerate() {
                                    if let Some(dst) = map.get(&idx.to_string()) {
                                        if !dst.trim().is_empty() {
                                            pairs.push((src.clone(), dst.clone()));
                                        }
                                    }
                                }
                            }
                            let total = proj.entries.len();
                            let translated_count = proj
                                .entries
                                .iter()
                                .filter(|e| !e.target.trim().is_empty())
                                .count();
                            (applied, pairs, total, translated_count)
                        };

                        if !new_pairs.is_empty() {
                            if let Ok(mut buf) = pending_tm.lock() {
                                buf.extend(new_pairs);
                            }
                        }

                        if applied > 0 {
                            let dirty = dirty_entries.fetch_add(applied, Ordering::Relaxed) + applied;
                            if let Ok(mut s) = inner.lock() {
                                s.total = total;
                                s.translated = translated_count;
                                s.pending = total.saturating_sub(translated_count);
                                s.session_translated += applied;
                                if let Some(eng) = used_engine {
                                    s.active_engine = eng.to_string();
                                }
                            }

                            // Periodic checkpoint save (every 10s or 1500 entries) without thrashing HDD.
                            if let Ok(mut last_flush) = flush_lock.try_lock() {
                                if dirty >= CHECKPOINT_ENTRIES_THRESHOLD
                                    || last_flush.elapsed() >= Duration::from_secs(CHECKPOINT_INTERVAL_SECS)
                                {
                                    let snapshot_proj = project_arc.lock().ok().map(|mut p| {
                                        p.updated_at = now();
                                        p.clone()
                                    });
                                    if let Some(proj_clone) = snapshot_proj {
                                        let _ = save_project(&root, &proj_clone);
                                    }
                                    let drained_tm = pending_tm
                                        .lock()
                                        .ok()
                                        .map(|mut b| std::mem::take(&mut *b))
                                        .unwrap_or_default();
                                    if cfg.use_tm && !drained_tm.is_empty() {
                                        let _ = tm_store_pairs(&db, &cfg.target_lang, &drained_tm);
                                    }
                                    dirty_entries.store(0, Ordering::Relaxed);
                                    *last_flush = Instant::now();
                                }
                            }
                        }
                    }
                    Err(err) => {
                        let errs = consecutive_errors.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Ok(mut le) = last_error.lock() {
                            *le = Some(err.to_string());
                        }
                        if errs >= max_consecutive_errors {
                            cancel_flag.store(true, Ordering::SeqCst);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            });
        }
    });

    // Final atomic disk save & TM commit (always preserves every completed translation).
    let final_stats = if let Ok(mut proj) = project_arc.lock() {
        let should_save = dirty_entries.load(Ordering::Relaxed) > 0;
        if should_save {
            proj.updated_at = now();
            if let Err(err) = save_project(&root, &proj) {
                if let Ok(mut le) = last_error.lock() {
                    *le = Some(err.to_string());
                }
            }
        }
        let total = proj.entries.len();
        let translated = proj
            .entries
            .iter()
            .filter(|e| !e.target.trim().is_empty())
            .count();
        Some((total, translated))
    } else {
        None
    };

    if cfg.use_tm {
        let remaining_tm = pending_tm
            .lock()
            .ok()
            .map(|mut b| std::mem::take(&mut *b))
            .unwrap_or_default();
        if !remaining_tm.is_empty() {
            let _ = tm_store_pairs(&db, &cfg.target_lang, &remaining_tm);
        }
    }

    let was_cancelled = cancel_flag.load(Ordering::Relaxed);
    let err_msg = last_error.lock().ok().and_then(|g| g.clone());
    if let Ok(mut s) = inner.lock() {
        if let Some((total, translated)) = final_stats {
            s.total = total;
            s.translated = translated;
            s.pending = total.saturating_sub(translated);
        }
        s.running = false;
        s.done = true;
        s.cancelled = was_cancelled && err_msg.is_none();
        // Only surface fatal error if job stopped with pending entries still remaining due to errors.
        if s.pending > 0 && err_msg.is_some() {
            s.error = err_msg;
        }
        s.finished_elapsed_ms = started.elapsed().as_millis() as u64;
    }
}

pub fn test_config(db: &Db, mut cfg: TranslationConfig) -> AppResult<String> {
    cfg.normalize();
    validate_config(&cfg)?;
    let client = client_for(db, &cfg)?;
    let texts = vec!["Hello, \\N[1]!".to_string()];
    let result = if cfg.provider == "free" {
        request_free_translations(&client, &cfg, &texts)?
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
                {"code":101,"indent":0,"parameters":["Actor1_Face",0,0,2,"SpeakerAlice"]},
                {"code":401,"indent":0,"parameters":["Hello world!"]},
                {"code":102,"indent":0,"parameters":[["Yes","No"],1,0,2,0]},
                {"code":402,"indent":0,"parameters":[0,"Yes"]},
                {"code":108,"indent":1,"parameters":["選択肢ヘルプ"]},
                {"code":408,"indent":1,"parameters":["リリーの為なら愛人にだって……"]},
                {"code":108,"indent":1,"parameters":["普通注释不应提取"]},
                {"code":408,"indent":1,"parameters":["普通注释续行不应提取"]}
            ]}]}]}"#,
        )
        .unwrap();
        fs::write(
            data.join("CommonEvents.json"),
            r#"[null,{"id":1,"name":"CE_Internal_Name","list":[{"code":401,"indent":0,"parameters":["Common line"]}]}]"#,
        )
        .unwrap();
        let engine = detect_engine(&root).unwrap();
        assert_eq!(engine.engine, "mz");
        assert_eq!(engine.data_dir_rel, "data");
        let backup = root.join(".saku").join("backups").join("zh-CN");
        let entries = extract_entries(&root, &engine, &backup).unwrap();
        assert!(entries.iter().any(|entry| {
            entry.file == "System.json" && entry.pointer == "/gameTitle" && entry.source == "Test Game"
        }));
        assert!(entries.iter().any(|entry| {
            entry.file == "Map001.json"
                && entry.kind == "choice_help"
                && entry.source == "リリーの為なら愛人にだって……"
        }));
        assert!(!entries.iter().any(|entry| {
            entry.source == "選択肢ヘルプ" || entry.source.contains("普通注释")
        }));
        assert!(entries.iter().any(|entry| {
            entry.file == "Map001.json"
                && entry.pointer == "/events/1/pages/0/list/0/parameters/4"
                && entry.source == "SpeakerAlice"
        }));
        assert!(!entries.iter().any(|entry| entry.source == "Actor1_Face"));
        assert!(!entries.iter().any(|entry| entry.file == "MapInfos.json"));
        assert!(!entries.iter().any(|entry| entry.source == "CE_Internal_Name"));
        assert!(entries.iter().any(|entry| {
            entry.file == "CommonEvents.json" && entry.source == "Common line"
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

    #[test]
    fn protects_and_restores_rpg_maker_control_codes() {
        let src = r"\C[2]\N[1]は%1Gを手に入れた！\.\\";
        let (protected, saved) = protect_control_codes(src);
        assert_eq!(saved, vec![r"\C[2]", r"\N[1]", "%1", r"\.", r"\\"]);
        assert_eq!(protected, "XSAKU0XXSAKU1XはXSAKU2XGを手に入れた！XSAKU3XXSAKU4X");
        let mutated = "xsaku 0 x xsaku1x获得了XSAKU2XG！XSAKU3Xxsaku4x";
        let restored = restore_control_codes(mutated, &saved);
        assert_eq!(restored, r"\C[2] \N[1]获得了%1G！\.\\");
    }

    #[test]
    fn parses_google_response_and_splits_batch() {
        let json_resp = r#"[[["你好！\nXSAKUSEPX\n英雄装备了剑。","a",null,null,10]],null,"ja"]"#;
        let combined = parse_google_single_response(json_resp).unwrap();
        let parts = split_google_batch(&combined, 2).unwrap();
        assert_eq!(parts, vec!["你好！", "英雄装备了剑。"]);
        assert!(split_google_batch(&combined, 3).is_none());
    }

    #[test]
    fn collects_batch_respecting_char_budget() {
        let project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mv".into(),
            target_lang: "zh-CN".into(),
            data_dir: "www/data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![
                TranslationEntry { file: "a".into(), pointer: "/0".into(), source: "12345".into(), target: String::new(), kind: "d".into() },
                TranslationEntry { file: "a".into(), pointer: "/1".into(), source: "12345".into(), target: String::new(), kind: "d".into() },
                TranslationEntry { file: "a".into(), pointer: "/2".into(), source: "67890".into(), target: String::new(), kind: "d".into() },
                TranslationEntry { file: "a".into(), pointer: "/3".into(), source: "abcdef".into(), target: String::new(), kind: "d".into() },
            ],
        };
        let batch = collect_next_batch(&project, 10, 10);
        assert_eq!(batch, vec!["12345", "67890"]);
    }

    #[test]
    fn normalizes_legacy_bing_config_to_free() {
        let mut cfg = TranslationConfig {
            provider: "bing".into(),
            free_engine: String::new(),
            online_concurrency: 0,
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.provider, "free");
        assert_eq!(cfg.free_engine, "auto");
        assert_eq!(cfg.online_concurrency, DEFAULT_ONLINE_CONCURRENCY);
        validate_config(&cfg).unwrap();
    }

    #[test]
    fn collects_disjoint_batches_and_parses_local_models() {
        let project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mv".into(),
            target_lang: "zh-CN".into(),
            data_dir: "www/data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![
                TranslationEntry { file: "a".into(), pointer: "/0".into(), source: "12345".into(), target: String::new(), kind: "d".into() },
                TranslationEntry { file: "a".into(), pointer: "/1".into(), source: "67890".into(), target: String::new(), kind: "d".into() },
                TranslationEntry { file: "a".into(), pointer: "/2".into(), source: "abcde".into(), target: String::new(), kind: "d".into() },
                TranslationEntry { file: "a".into(), pointer: "/3".into(), source: "fghij".into(), target: String::new(), kind: "d".into() },
            ],
        };
        let batches = collect_disjoint_batches(&project, 3, 2, 10);
        assert_eq!(batches, vec![vec!["12345", "67890"], vec!["abcde", "fghij"]]);

        assert_eq!(
            derive_ollama_tags_url("http://127.0.0.1:11434/v1"),
            "http://127.0.0.1:11434/api/tags"
        );
        assert_eq!(
            parse_model_list_response(r#"{"models":[{"name":"qwen2.5:7b"},{"name":"sakura-7b"}]}"#),
            vec!["qwen2.5:7b", "sakura-7b"]
        );
        assert_eq!(
            parse_model_list_response(r#"{"data":[{"id":"model-b"},{"id":"model-a"}]}"#),
            vec!["model-a", "model-b"]
        );
    }

    #[test]
    fn filters_junk_identifiers_while_keeping_kanji_and_dialogue() {
        assert!(!is_translatable_text(""));
        assert!(!is_translatable_text("   "));
        assert!(!is_translatable_text("100"));
        assert!(!is_translatable_text("--- 01/02 ---"));
        assert!(!is_translatable_text(r"\C[2]\N[1]\."));
        assert!(!is_translatable_text("se_click_01"));
        assert!(!is_translatable_text("bgm_town.ogg"));
        assert!(!is_translatable_text("https://example.com/game"));

        assert!(is_translatable_text("装備"));
        assert!(is_translatable_text("こんにちは！"));
        assert!(is_translatable_text("HP"));
        assert!(is_translatable_text("Hello world!"));
        assert!(is_translatable_text(r"\C[2]勇者は剣を装備した！"));
    }

    #[test]
    fn stores_and_reuses_cross_game_translation_memory() {
        let root = temp_root("tm");
        let db = Db::open(&root.join("test.db")).unwrap();
        let written = tm_store_pairs(
            &db,
            "zh-CN",
            &[
                ("攻撃".to_string(), "攻击".to_string()),
                ("装備".to_string(), "装备".to_string()),
                ("Same".to_string(), "Same".to_string()),
            ],
        )
        .unwrap();
        assert_eq!(written, 2);
        assert_eq!(tm_count(&db, "zh-CN").unwrap(), 2);

        let mut project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mz".into(),
            target_lang: "zh-CN".into(),
            data_dir: "data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![
                TranslationEntry { file: "a".into(), pointer: "/0".into(), source: "攻撃".into(), target: String::new(), kind: "field".into() },
                TranslationEntry { file: "a".into(), pointer: "/1".into(), source: "未译".into(), target: String::new(), kind: "field".into() },
            ],
        };
        let hits = tm_lookup_project(&db, &mut project).unwrap();
        assert_eq!(hits, 1);
        assert_eq!(project.entries[0].target, "攻击");
        assert_eq!(project.entries[1].target, "");
        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn searches_and_updates_entry_with_tm_sync() {
        let root = temp_root("search");
        let db = Db::open(&root.join("test.db")).unwrap();
        let project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mz".into(),
            target_lang: "zh-CN".into(),
            data_dir: "data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![
                TranslationEntry {
                    file: "Map001.json".into(),
                    pointer: "/0".into(),
                    source: "Hello".into(),
                    target: String::new(),
                    kind: "dialogue".into(),
                },
                TranslationEntry {
                    file: "Map009.json".into(),
                    pointer: "/1".into(),
                    source: "Hello".into(),
                    target: "旧译".into(),
                    kind: "dialogue".into(),
                },
                TranslationEntry {
                    file: "System.json".into(),
                    pointer: "/gameTitle".into(),
                    source: "Other".into(),
                    target: "别".into(),
                    kind: "system".into(),
                },
            ],
        };
        save_project(&root, &project).unwrap();

        let all = search_entries(&db, &root, "hello", false, 10).unwrap();
        assert_eq!(all.total, 2);
        assert_eq!(all.rows.len(), 2);
        assert_eq!(all.rows[0].index, 0);
        assert_eq!(all.rows[1].index, 1);

        let pending = search_entries(&db, &root, "hello", true, 10).unwrap();
        assert_eq!(pending.total, 1);
        assert_eq!(pending.rows[0].index, 0);

        let by_index = search_entries(&db, &root, "2", false, 10).unwrap();
        assert_eq!(by_index.total, 1);
        assert_eq!(by_index.rows[0].index, 2);

        let st = update_entry(&db, &root, 0, "你好".to_string(), true).unwrap();
        assert_eq!(st.total, 3);
        assert_eq!(st.translated, 3);

        let reloaded = load_project(&root, "zh-CN").unwrap();
        assert_eq!(reloaded.entries[0].target, "你好");
        assert_eq!(reloaded.entries[1].target, "你好");
        assert_eq!(reloaded.entries[2].target, "别");

        assert_eq!(tm_count(&db, "zh-CN").unwrap(), 1);
        let mut fresh = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mz".into(),
            target_lang: "zh-CN".into(),
            data_dir: "data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![TranslationEntry {
                file: "a".into(),
                pointer: "/0".into(),
                source: "Hello".into(),
                target: String::new(),
                kind: "dialogue".into(),
            }],
        };
        let hits = tm_lookup_project(&db, &mut fresh).unwrap();
        assert_eq!(hits, 1);
        assert_eq!(fresh.entries[0].target, "你好");

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn migrates_legacy_translation_memory_without_source_lang() {
        let root = temp_root("tm-migrate");
        let db = Db::open(&root.join("test.db")).unwrap();
        db.with_mut(|conn| {
            conn.execute_batch(
                "CREATE TABLE translation_memory (
                    target_lang TEXT NOT NULL,
                    source      TEXT NOT NULL,
                    target      TEXT NOT NULL,
                    updated_at  TEXT NOT NULL,
                    PRIMARY KEY (target_lang, source)
                );
                INSERT INTO translation_memory (target_lang, source, target, updated_at) VALUES
                    ('zh-CN', '攻撃', '攻击', '2024-01-01'),
                    ('zh-CN', 'Hello', '你好', '2024-01-01'),
                    ('en', '攻撃', 'Attack', '2024-01-01');",
            )?;
            Ok(())
        })
        .unwrap();

        ensure_tm_table(&db).unwrap();
        assert_eq!(tm_count(&db, "zh-CN").unwrap(), 2);
        assert_eq!(tm_count(&db, "en").unwrap(), 1);

        let columns: Vec<String> = db
            .with(|conn| {
                let mut stmt = conn.prepare("PRAGMA table_info(translation_memory)")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
                let mut out = Vec::new();
                for row in rows {
                    out.push(row?);
                }
                Ok(out)
            })
            .unwrap();
        assert_eq!(
            columns,
            vec!["target_lang", "source_lang", "source", "target", "updated_at"]
        );

        let legacy_auto: i64 = db
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM translation_memory WHERE source_lang = 'auto'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(legacy_auto, 3);

        // 旧数据（source_lang='auto'）仍可兜底命中。
        assert_eq!(
            tm_lookup_one(&db, "zh-CN", "auto", "攻撃").unwrap().as_deref(),
            Some("攻击")
        );
        assert_eq!(
            tm_lookup_one(&db, "zh-CN", "auto", "Hello").unwrap().as_deref(),
            Some("你好")
        );

        // 再次初始化保持幂等，不丢数据。
        ensure_tm_table(&db).unwrap();
        assert_eq!(tm_count(&db, "zh-CN").unwrap(), 2);

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_live_text_languages() {
        assert_eq!(detect_text_lang("こんにちは世界", "auto"), "ja");
        assert_eq!(detect_text_lang("カタカナ", "auto"), "ja");
        assert_eq!(detect_text_lang("ｶﾀｶﾅ", "auto"), "ja");
        assert_eq!(detect_text_lang("Hello world", "auto"), "en");
        assert_eq!(detect_text_lang("안녕하세요", "auto"), "ko");
        assert_eq!(detect_text_lang("Привет", "auto"), "ru");
        assert_eq!(detect_text_lang("勇者", "auto"), "zh-CN");
        assert_eq!(detect_text_lang("勇者", "ja"), "ja");
        assert_eq!(detect_text_lang("勇者", "ja-JP"), "ja");
        assert_eq!(detect_text_lang("勇者", "ko"), "ko");
        assert_eq!(detect_text_lang("勇者", "en"), "en");
        assert_eq!(detect_text_lang("勇者", "ru"), "ru");
        assert_eq!(detect_text_lang("Hello 勇者", "auto"), "zh-CN");
        assert_eq!(detect_text_lang("12345", "auto"), "auto");
    }

    #[test]
    fn passes_through_non_translatable_live_text() {
        for text in [
            "",
            "   ",
            "12345",
            "1,234.56",
            "!!! ...",
            "v1.0.2",
            "1.2.3",
            "HP 120/120",
            "Lv.99",
            "FPS: 60",
        ] {
            assert!(
                should_passthrough_live_text(text, "zh-CN"),
                "expected passthrough for {text:?}"
            );
        }
        assert!(should_passthrough_live_text("这是一段已经翻译好的中文。", "zh-CN"));
        assert!(should_passthrough_live_text("这是中文 HP 120/120", "zh-Hans"));
        assert!(!should_passthrough_live_text(
            "Hello world, this needs translation.",
            "zh-CN"
        ));
        assert!(!should_passthrough_live_text("こんにちは世界", "zh-CN"));
        assert!(!should_passthrough_live_text(
            "这是中文 but it has a fairly long English sentence inside",
            "zh-CN"
        ));
        assert!(!should_passthrough_live_text("你好", "en"));
    }

    #[test]
    fn kanji_only_japanese_is_translated_when_source_is_japanese() {
        // 纯汉字日文词：源语言为 ja 时必须送翻，不得误判为中文透传。
        for text in ["体験版0.0.3", "設定", "開始", "戦闘開始", "魔法使"] {
            assert!(
                !should_passthrough_live_text_hinted(text, "zh-CN", "ja"),
                "expected translation for {text:?}"
            );
        }
        // 含简体专用字的文本即使源语言为 ja 也视为已译中文。
        for text in ["存档1", "获得", "这是一段已经翻译好的中文。", "继续游戏"] {
            assert!(
                should_passthrough_live_text_hinted(text, "zh-CN", "ja"),
                "expected passthrough for {text:?}"
            );
        }
        // auto / en 提示保持原有宽松判定，避免误伤中文游戏。
        assert!(should_passthrough_live_text_hinted("設定", "zh-CN", "auto"));
        assert!(should_passthrough_live_text_hinted("設定", "zh-CN", "en"));
        // 数字/版本号等无论提示如何都透传。
        assert!(should_passthrough_live_text_hinted("v1.0.2", "zh-CN", "ja"));
    }

    #[test]
    fn reuses_translation_memory_for_japanese_english_mixed_text() {
        let root = temp_root("tm-mixed");
        let db = Db::open(&root.join("test.db")).unwrap();
        let written = tm_store_pairs_with_hint(
            &db,
            "zh-CN",
            "auto",
            &[(
                "こんにちは Hello".to_string(),
                "你好 Hello".to_string(),
            )],
        )
        .unwrap();
        assert_eq!(written, 1);
        let stored_lang: String = db
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT source_lang FROM translation_memory WHERE target_lang = 'zh-CN' AND source = 'こんにちは Hello'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(stored_lang, "ja");
        assert_eq!(
            tm_lookup_one(&db, "zh-CN", "auto", "こんにちは Hello")
                .unwrap()
                .as_deref(),
            Some("你好 Hello")
        );

        let mut project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mz".into(),
            target_lang: "zh-CN".into(),
            data_dir: "data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries: vec![TranslationEntry {
                file: "a".into(),
                pointer: "/0".into(),
                source: "こんにちは Hello".into(),
                target: String::new(),
                kind: "field".into(),
            }],
        };
        assert_eq!(tm_lookup_project(&db, &mut project).unwrap(), 1);
        assert_eq!(project.entries[0].target, "你好 Hello");

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn looks_up_translation_memory_in_batches() {
        let root = temp_root("tm-batch");
        let db = Db::open(&root.join("test.db")).unwrap();
        let pairs: Vec<(String, String)> = (0..450)
            .map(|i| (format!("Line {i}"), format!("行 {i}")))
            .collect();
        assert_eq!(tm_store_pairs(&db, "zh-CN", &pairs).unwrap(), 450);
        // 旧数据以 auto 存储，验证非精确语种兜底命中。
        db.with_mut(|conn| {
            conn.execute(
                "INSERT INTO translation_memory (target_lang, source_lang, source, target, updated_at)
                 VALUES ('zh-CN', 'auto', 'レガシー', '旧译', 't')",
                [],
            )?;
            Ok(())
        })
        .unwrap();

        let mut entries: Vec<TranslationEntry> = (0..450)
            .map(|i| TranslationEntry {
                file: "a".into(),
                pointer: format!("/{i}"),
                source: format!("Line {i}"),
                target: String::new(),
                kind: "field".into(),
            })
            .collect();
        entries.push(TranslationEntry {
            file: "a".into(),
            pointer: "/450".into(),
            source: "レガシー".into(),
            target: String::new(),
            kind: "field".into(),
        });
        let mut project = TranslationProject {
            version: PROJECT_VERSION,
            engine: "mz".into(),
            target_lang: "zh-CN".into(),
            data_dir: "data".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            applied_at: None,
            entries,
        };
        let hits = tm_lookup_project(&db, &mut project).unwrap();
        assert_eq!(hits, 451);
        assert_eq!(project.entries[0].target, "行 0");
        assert_eq!(project.entries[399].target, "行 399");
        assert_eq!(project.entries[400].target, "行 400");
        assert_eq!(project.entries[449].target, "行 449");
        assert_eq!(project.entries[450].target, "旧译");

        drop(db);
        let _ = fs::remove_dir_all(&root);
    }
}
