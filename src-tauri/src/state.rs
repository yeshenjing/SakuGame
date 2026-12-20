//! 应用全局状态。

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::cheat::CheatBridge;
use crate::db::Db;
use crate::metadata::PendingMetaSession;
use crate::models::ScanProgress;
use crate::ocr::OcrService;
use crate::play_monitor::PlayMonitor;
use crate::scanner::ScanControl;
use crate::transfer::TransferEngine;
use crate::translation::TranslationRunner;
use crate::unity_trans::UnityTranslateGateway;

pub struct AppState {
    pub db: Arc<Db>,
    /// 扫描槽：需要被扫描线程共享，故为 Arc<Mutex<_>>
    pub scan: Arc<Mutex<ScanSlot>>,
    /// 搬运机（v2）
    pub transfer: Arc<TransferEngine>,
    /// v0.5.0：游玩会话监控（按 version_id 计时，进程前缀判活）
    pub play: Arc<PlayMonitor>,
    /// v0.3.0：元数据抓取取消标志 & 待确认冲突会话
    pub meta_cancel: Arc<AtomicBool>,
    pub meta_sessions: Arc<Mutex<HashMap<String, PendingMetaSession>>>,
    /// 后台内存常驻翻译任务执行器
    pub translation: Arc<TranslationRunner>,
    /// 独立修改器窗口的本地 HTTP 桥接状态
    pub cheat: Arc<CheatBridge>,
    /// Unity 本地翻译网关（XUnity.AutoTranslator 应答服务）
    pub unity_gateway: Arc<UnityTranslateGateway>,
    /// 便携离线屏幕 OCR 悬浮翻译服务
    pub ocr: Arc<OcrService>,
}

impl AppState {
    pub fn new(db: Db) -> Self {
        let db = Arc::new(db);
        let transfer = Arc::new(TransferEngine::new(db.clone()));
        let play = Arc::new(PlayMonitor::new(db.clone()));
        AppState {
            db,
            scan: Arc::new(Mutex::new(ScanSlot::default())),
            transfer,
            play,
            meta_cancel: Arc::new(AtomicBool::new(false)),
            meta_sessions: Arc::new(Mutex::new(HashMap::new())),
            translation: Arc::new(TranslationRunner::new()),
            cheat: Arc::new(CheatBridge::new()),
            unity_gateway: Arc::new(UnityTranslateGateway::new()),
            ocr: Arc::new(OcrService::new()),
        }
    }
}

#[derive(Default)]
pub struct ScanSlot {
    pub active: Option<ActiveScan>,
    pub next_job_id: u64,
}

pub struct ActiveScan {
    pub job_id: u64,
    pub repository_id: i64,
    pub control: ScanControl,
    /// 最近一次进度（暂停时用于落断点）
    pub last: Arc<Mutex<Option<ScanProgress>>>,
}

impl ScanSlot {
    pub fn alloc_job_id(&mut self) -> u64 {
        self.next_job_id += 1;
        self.next_job_id
    }
}
