#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod extract;
mod highlight;
mod pipeline;
mod theme;
mod tree_view;

use eframe::egui;
use egui::{Color32, CornerRadius, Margin, RichText, Stroke};
use extract::{
    auto_detect_warframe_dir, extract_stock_from_warframe, fnv1a64_hex, is_valid_warframe_dir,
    win_long_path,
};
use highlight::highlight_luau;
use pipeline::{
    decompile_all, decompile_single, default_output_dir, recompile_luau, semanticize_all,
    semanticize_single, verify_parity, SdkPaths,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use theme::{
    apply_ide_theme, font_semibold, font_ui, primary_button, segmented_tab, subtle_button,
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_EDITOR, BG_ELEVATED, BG_PANEL,
    BG_SIDEBAR, BORDER, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
};
use tree_view::{build_module_tree, render_tree, TreeAction, TreeNode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeFilter {
    All,
    Abilities,
    Ui,
    Scripts,
}

enum BgResult {
    ExtractDone(Result<extract::ExtractSummary, String>),
    ExtractAndDecompileDone(Result<(extract::ExtractSummary, pipeline::BatchDecompileSummary), String>),
    DecompileAllDone(Result<pipeline::BatchDecompileSummary, String>),
    SemanticizeAllDone(Result<(usize, String), String>),
    LoadModuleDone {
        module: String,
        semantic: bool,
        result: Result<(String, Option<String>), String>,
    },
    RecompileDone {
        module: String,
        result: Result<pipeline::RecompileResult, String>,
    },
    VerifyDone {
        module: String,
        result: Result<(bool, String), String>,
    },
}

struct ActiveJob {
    label: String,
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
}

struct LuauSdkApp {
    sdk: Result<SdkPaths, String>,
    warframe_dir: String,
    output_dir: String,

    // Indexed modules
    modules: Vec<String>,
    raw_ready: HashSet<String>,
    sem_ready: HashSet<String>,
    tree: TreeNode,
    tree_dirty: bool,
    expanded_dirs: HashSet<String>,
    search_query: String,
    scope: ScopeFilter,

    // Active script editor state
    selected_module: Option<String>,
    external_stock_path: Option<PathBuf>,
    selected_content_key: Option<String>,
    semantic_mode: bool,
    editor_text: String,
    clean_text: String,
    last_recompiled_path: Option<PathBuf>,
    last_parity: Option<(bool, String)>,

    // In-file find
    find_open: bool,
    find_query: String,
    find_match_idx: usize,
    pending_scroll_line: Option<usize>,

    // Background job & logs
    tx: Sender<BgResult>,
    rx: Receiver<BgResult>,
    active_job: Option<ActiveJob>,
    logs: Vec<String>,
    show_logs: bool,
    status_line: String,
    status_color: Color32,
}

impl LuauSdkApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_ide_theme(&cc.egui_ctx);

        let sdk = SdkPaths::discover();
        let warframe_dir = auto_detect_warframe_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let output_dir = sdk
            .as_ref()
            .map(|s| default_output_dir(&s.root))
            .unwrap_or_else(|_| PathBuf::from("workspace"))
            .display()
            .to_string();

        let (tx, rx) = mpsc::channel();
        let mut logs = Vec::new();
        let (status_line, status_color) = match &sdk {
            Ok(s) => {
                logs.push(format!("SDK root: {}", s.root.display()));
                logs.push(format!("Compiler: {}", s.derecomp_exe.display()));
                logs.push(format!("Semanticizer: {}", s.renovice_lua_exe.display()));
                if s.u45_resolved_names.is_file() {
                    logs.push(format!("U45 Hash Map: {}", s.u45_resolved_names.display()));
                }
                ("Ready — Extract stock or open any .lua_B file".to_string(), ACCENT_GREEN)
            }
            Err(e) => {
                logs.push(format!("ERROR: {e}"));
                (e.clone(), ACCENT_RED)
            }
        };

        let mut app = Self {
            sdk,
            warframe_dir,
            output_dir,
            modules: Vec::new(),
            raw_ready: HashSet::new(),
            sem_ready: HashSet::new(),
            tree: TreeNode::default(),
            tree_dirty: true,
            expanded_dirs: HashSet::from(["Lotus".to_string(), "Lotus/Powersuits".to_string()]),
            search_query: String::new(),
            scope: ScopeFilter::All,
            selected_module: None,
            external_stock_path: None,
            selected_content_key: None,
            semantic_mode: false,
            editor_text: String::new(),
            clean_text: String::new(),
            last_recompiled_path: None,
            last_parity: None,
            find_open: false,
            find_query: String::new(),
            find_match_idx: 0,
            pending_scroll_line: None,
            tx,
            rx,
            active_job: None,
            logs,
            show_logs: false,
            status_line,
            status_color,
        };
        app.rescan_workspace();
        app
    }

    fn stock_dir(&self) -> PathBuf {
        PathBuf::from(&self.output_dir).join("stock")
    }

    fn raw_dir(&self) -> PathBuf {
        PathBuf::from(&self.output_dir).join("raw")
    }

    fn semantic_dir(&self) -> PathBuf {
        PathBuf::from(&self.output_dir).join("semantic")
    }

    fn recompiled_dir(&self) -> PathBuf {
        PathBuf::from(&self.output_dir).join("recompiled")
    }

    fn log(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        if self.logs.len() >= 300 {
            self.logs.drain(0..50);
        }
        self.logs.push(s);
    }

    fn rescan_workspace(&mut self) {
        let mut all_set: HashSet<String> = HashSet::new();
        self.raw_ready.clear();
        self.sem_ready.clear();

        if let Ok(rd) = fs::read_dir(self.stock_dir()) {
            for ent in rd.flatten() {
                if let Some(name) = ent.file_name().to_str() {
                    if let Some(stem) = name.strip_suffix(".lua_B") {
                        all_set.insert(stem.to_string());
                    }
                }
            }
        }
        if let Ok(rd) = fs::read_dir(self.raw_dir()) {
            for ent in rd.flatten() {
                if let Some(name) = ent.file_name().to_str() {
                    if let Some(stem) = name.strip_suffix(".luau") {
                        all_set.insert(stem.to_string());
                        self.raw_ready.insert(stem.to_string());
                    }
                }
            }
        }
        if let Ok(rd) = fs::read_dir(self.semantic_dir()) {
            for ent in rd.flatten() {
                if let Some(name) = ent.file_name().to_str() {
                    if let Some(stem) = name.strip_suffix(".luau") {
                        all_set.insert(stem.to_string());
                        self.sem_ready.insert(stem.to_string());
                    }
                }
            }
        }

        let mut list: Vec<String> = all_set.into_iter().collect();
        list.sort();
        self.modules = list;
        self.tree_dirty = true;
    }

    fn rebuild_tree_if_dirty(&mut self) {
        if !self.tree_dirty {
            return;
        }
        let q = self.search_query.trim().to_ascii_lowercase();
        let scope = self.scope;
        self.tree = build_module_tree(&self.modules, &self.raw_ready, &self.sem_ready, |m| {
            let scope_ok = match scope {
                ScopeFilter::All => true,
                ScopeFilter::Abilities => {
                    m.starts_with("Lotus_Powersuits_") && m.contains("_Abilities_")
                }
                ScopeFilter::Ui => m.starts_with("Lotus_Interface_"),
                ScopeFilter::Scripts => m.starts_with("Lotus_Scripts_"),
            };
            if !scope_ok {
                return false;
            }
            if q.is_empty() {
                true
            } else {
                m.to_ascii_lowercase().contains(&q)
            }
        });
        // Auto-expand top folders when actively searching so matches are immediately visible
        if !q.is_empty() {
            let mut to_expand = Vec::new();
            collect_dir_paths(&self.tree, "", &mut to_expand, 60);
            for p in to_expand {
                self.expanded_dirs.insert(p);
            }
        }
        self.tree_dirty = false;
    }

    fn is_dirty(&self) -> bool {
        self.selected_module.is_some() && self.editor_text != self.clean_text
    }

    fn active_stock_path(&self, module: &str) -> PathBuf {
        if self.selected_module.as_deref() == Some(module) {
            if let Some(ref ext) = self.external_stock_path {
                if ext.is_file() {
                    return ext.clone();
                }
            }
        }
        self.stock_dir().join(format!("{module}.lua_B"))
    }

    fn active_luau_path(&self, module: &str, semantic: bool) -> PathBuf {
        if semantic {
            self.semantic_dir().join(format!("{module}.luau"))
        } else {
            self.raw_dir().join(format!("{module}.luau"))
        }
    }

    fn open_module(&mut self, module: String, semantic: bool, external_stock: Option<PathBuf>) {
        if self.active_job.is_some() {
            return;
        }
        let Ok(sdk) = self.sdk.clone() else {
            self.status_line = "SDK binaries missing".into();
            self.status_color = ACCENT_RED;
            return;
        };

        self.selected_module = Some(module.clone());
        self.external_stock_path = external_stock.clone();
        self.last_parity = None;
        self.last_recompiled_path = None;

        let stock_path = external_stock.unwrap_or_else(|| self.stock_dir().join(format!("{module}.lua_B")));
        let stock_dir = self.stock_dir();
        let raw_path = self.raw_dir().join(format!("{module}.luau"));
        let sem_path = self.semantic_dir().join(format!("{module}.luau"));

        // Instant synchronous load if already cached on disk
        let target_path = if semantic { &sem_path } else { &raw_path };
        let target_io = win_long_path(target_path);
        let stock_io = win_long_path(&stock_path);
        if target_io.is_file() {
            if let Ok(text) = fs::read_to_string(&target_io) {
                let key = stock_io
                    .is_file()
                    .then(|| fs::read(&stock_io).ok().map(|b| fnv1a64_hex(&b)))
                    .flatten();
                self.editor_text = text.clone();
                self.clean_text = text;
                self.selected_content_key = key;
                self.status_line = format!(
                    "Loaded {} ({})",
                    module,
                    if semantic { "Semantic" } else { "Raw Bytecode-Exact" }
                );
                self.status_color = ACCENT_GREEN;
                return;
            }
        }

        // Otherwise decompile / semanticize on demand in background thread
        let tx = self.tx.clone();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: format!(
                "{} {module}...",
                if semantic { "Semanticizing" } else { "Decompiling" }
            ),
            done,
            total,
        });

        std::thread::spawn(move || {
            let res = (|| -> Result<(String, Option<String>), String> {
                let stock_io = win_long_path(&stock_path);
                let raw_io = win_long_path(&raw_path);
                let key = stock_io
                    .is_file()
                    .then(|| fs::read(&stock_io).ok().map(|b| fnv1a64_hex(&b)))
                    .flatten();
                let raw_src = if raw_io.is_file() {
                    fs::read_to_string(&raw_io)
                        .map_err(|e| format!("Failed reading {}: {e}", raw_path.display()))?
                } else if stock_io.is_file() {
                    decompile_single(&sdk, &stock_path, &raw_path)?
                } else {
                    return Err(format!(
                        "Stock .lua_B not found for {module}. Extract stock first."
                    ));
                };

                if !semantic {
                    return Ok((raw_src, key));
                }

                let sd = stock_dir.is_dir().then_some(stock_dir.as_path());
                let sem_src = semanticize_single(&sdk, &module, &raw_src, sd, &sem_path)?;
                Ok((sem_src, key))
            })();

            let _ = tx.send(BgResult::LoadModuleDone {
                module,
                semantic,
                result: res,
            });
        });
    }

    fn start_extract_only(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        let wf = PathBuf::from(&self.warframe_dir);
        if !is_valid_warframe_dir(&wf) {
            self.status_line = "Select a valid Warframe folder containing Cache.Windows\\B.Font.toc".into();
            self.status_color = ACCENT_AMBER;
            return;
        }
        let out_stock = self.stock_dir();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: "Extracting stock .lua_B from Warframe Cache.Windows...".into(),
            done: done.clone(),
            total: total.clone(),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = extract_stock_from_warframe(&wf, &out_stock, &done, &total);
            let _ = tx.send(BgResult::ExtractDone(res));
        });
    }

    fn start_extract_and_decompile_all(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        let Ok(sdk) = self.sdk.clone() else {
            return;
        };
        let wf = PathBuf::from(&self.warframe_dir);
        if !is_valid_warframe_dir(&wf) {
            self.status_line = "Select a valid Warframe folder containing Cache.Windows\\B.Font.toc".into();
            self.status_color = ACCENT_AMBER;
            return;
        }
        let out_stock = self.stock_dir();
        let out_raw = self.raw_dir();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: "Extracting & Decompiling all Warframe scripts...".into(),
            done: done.clone(),
            total: total.clone(),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = (|| {
                let ex = extract_stock_from_warframe(&wf, &out_stock, &done, &total)?;
                let dc = decompile_all(&sdk, &out_stock, &out_raw, false, &done, &total)?;
                Ok((ex, dc))
            })();
            let _ = tx.send(BgResult::ExtractAndDecompileDone(res));
        });
    }

    fn start_decompile_all(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        let Ok(sdk) = self.sdk.clone() else {
            return;
        };
        let out_stock = self.stock_dir();
        let out_raw = self.raw_dir();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: "Decompiling all stock scripts (raw bytecode-exact)...".into(),
            done: done.clone(),
            total: total.clone(),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = decompile_all(&sdk, &out_stock, &out_raw, false, &done, &total);
            let _ = tx.send(BgResult::DecompileAllDone(res));
        });
    }

    fn start_semanticize_all(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        let Ok(sdk) = self.sdk.clone() else {
            return;
        };
        let raw_dir = self.raw_dir();
        let stock_dir = self.stock_dir();
        let sem_dir = self.semantic_dir();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: "Running parallel semantic naming + U45 hash passes (all scripts)...".into(),
            done: done.clone(),
            total: total.clone(),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let sd = stock_dir.is_dir().then_some(stock_dir.as_path());
            let res = semanticize_all(&sdk, &raw_dir, sd, &sem_dir, &done, &total);
            let _ = tx.send(BgResult::SemanticizeAllDone(res));
        });
    }

    fn save_current_script(&mut self) {
        let Some(ref module) = self.selected_module.clone() else {
            return;
        };
        let path = self.active_luau_path(module, self.semantic_mode);
        let path_io = win_long_path(&path);
        if let Some(p) = path_io.parent() {
            let _ = fs::create_dir_all(p);
        }
        match fs::write(&path_io, &self.editor_text) {
            Ok(_) => {
                self.clean_text = self.editor_text.clone();
                if self.semantic_mode {
                    self.sem_ready.insert(module.clone());
                } else {
                    self.raw_ready.insert(module.clone());
                }
                self.tree_dirty = true;
                self.status_line = format!("Saved {}", path.display());
                self.status_color = ACCENT_GREEN;
                self.log(format!("SAVED: {}", path.display()));
            }
            Err(e) => {
                self.status_line = format!("Save failed: {e}");
                self.status_color = ACCENT_RED;
                self.log(format!("ERROR saving {}: {e}", path.display()));
            }
        }
    }

    fn start_recompile_current(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        let Ok(sdk) = self.sdk.clone() else {
            return;
        };
        let Some(module) = self.selected_module.clone() else {
            return;
        };
        self.save_current_script();
        let source = self.editor_text.clone();
        let stock_path = self.active_stock_path(&module);
        let out_dir = self.recompiled_dir();

        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: format!("Recompiling {module} -> .lua_B..."),
            done,
            total,
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let sp = win_long_path(&stock_path).is_file().then_some(stock_path.as_path());
            let res = recompile_luau(&sdk, &source, &module, sp, &out_dir);
            let _ = tx.send(BgResult::RecompileDone {
                module,
                result: res,
            });
        });
    }

    fn start_verify_current(&mut self) {
        if self.active_job.is_some() {
            return;
        }
        let Ok(sdk) = self.sdk.clone() else {
            return;
        };
        let Some(module) = self.selected_module.clone() else {
            return;
        };
        let stock_path = self.active_stock_path(&module);
        if !win_long_path(&stock_path).is_file() {
            self.status_line = "No stock .lua_B available to verify against".into();
            self.status_color = ACCENT_AMBER;
            return;
        }
        let source = self.editor_text.clone();
        let out_dir = self.recompiled_dir();
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.active_job = Some(ActiveJob {
            label: format!("Verifying 3-gate parity (CONST/CFG/DATAFLOW) for {module}..."),
            done,
            total,
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = (|| {
                let rc = recompile_luau(&sdk, &source, &module, Some(&stock_path), &out_dir)?;
                verify_parity(&sdk, &stock_path, &rc.out_path)
            })();
            let _ = tx.send(BgResult::VerifyDone {
                module,
                result: res,
            });
        });
    }

    fn poll_bg(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.active_job = None;
            match msg {
                BgResult::ExtractDone(res) => match res {
                    Ok(s) => {
                        self.rescan_workspace();
                        let line = format!(
                            "Extracted {} stock .lua_B modules (build {}, 0e03={}, 0903={}, failed={}) in {} ms",
                            s.extracted, s.build_version, s.v0e03, s.v0903, s.failed, s.elapsed_ms
                        );
                        self.status_line = line.clone();
                        self.status_color = ACCENT_GREEN;
                        self.log(line);
                    }
                    Err(e) => {
                        self.status_line = format!("Extract failed: {e}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("EXTRACT ERROR: {e}"));
                    }
                },
                BgResult::ExtractAndDecompileDone(res) => match res {
                    Ok((ex, dc)) => {
                        self.rescan_workspace();
                        let line = format!(
                            "Extracted {} (build {}) & decompiled {} raw .luau ({} cached, {} failed)",
                            ex.extracted, ex.build_version, dc.decompiled, dc.skipped_cached, dc.failed
                        );
                        self.status_line = line.clone();
                        self.status_color = if dc.failed == 0 { ACCENT_GREEN } else { ACCENT_AMBER };
                        self.log(line);
                        for err in dc.first_errors {
                            self.log(format!("  FAIL: {err}"));
                        }
                    }
                    Err(e) => {
                        self.status_line = format!("Extract & Decompile failed: {e}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("ERROR: {e}"));
                    }
                },
                BgResult::DecompileAllDone(res) => match res {
                    Ok(dc) => {
                        self.rescan_workspace();
                        let line = format!(
                            "Decompiled {} raw .luau ({} cached, {} failed / {} total)",
                            dc.decompiled, dc.skipped_cached, dc.failed, dc.total
                        );
                        self.status_line = line.clone();
                        self.status_color = if dc.failed == 0 { ACCENT_GREEN } else { ACCENT_AMBER };
                        self.log(line);
                        for err in dc.first_errors {
                            self.log(format!("  FAIL: {err}"));
                        }
                    }
                    Err(e) => {
                        self.status_line = format!("Decompile All failed: {e}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("ERROR: {e}"));
                    }
                },
                BgResult::SemanticizeAllDone(res) => match res {
                    Ok((count, tail)) => {
                        self.rescan_workspace();
                        let line = format!("Semanticized {count} scripts into {}", self.semantic_dir().display());
                        self.status_line = line.clone();
                        self.status_color = ACCENT_GREEN;
                        self.log(line);
                        if !tail.is_empty() {
                            self.log(format!("  {tail}"));
                        }
                        if let Some(m) = self.selected_module.clone() {
                            if self.semantic_mode && !self.is_dirty() {
                                self.open_module(m, true, self.external_stock_path.clone());
                            }
                        }
                    }
                    Err(e) => {
                        self.status_line = format!("Semanticize All failed: {e}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("SEMANTIC ERROR: {e}"));
                    }
                },
                BgResult::LoadModuleDone {
                    module,
                    semantic,
                    result,
                } => match result {
                    Ok((text, key)) => {
                        self.raw_ready.insert(module.clone());
                        if semantic {
                            self.sem_ready.insert(module.clone());
                        }
                        self.tree_dirty = true;
                        self.editor_text = text.clone();
                        self.clean_text = text;
                        self.selected_content_key = key;
                        self.status_line = format!(
                            "Ready: {} ({})",
                            module,
                            if semantic { "Semantic" } else { "Raw Bytecode-Exact" }
                        );
                        self.status_color = ACCENT_GREEN;
                    }
                    Err(e) => {
                        self.status_line = format!("Failed loading {module}: {e}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("LOAD ERROR ({module}): {e}"));
                    }
                },
                BgResult::RecompileDone { module, result } => match result {
                    Ok(rc) => {
                        let line = format!(
                            "Recompiled {module} -> {} ({} B, key={}, sha256={}...)",
                            rc.out_path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
                            rc.bytes,
                            rc.content_key,
                            &rc.sha256[..12]
                        );
                        self.last_recompiled_path = Some(rc.out_path.clone());
                        self.status_line = line.clone();
                        self.status_color = ACCENT_GREEN;
                        self.log(format!("RECOMPILE PASS: {} ({} B, SHA-256 {})", rc.out_path.display(), rc.bytes, rc.sha256));
                    }
                    Err(e) => {
                        self.status_line = format!("Recompile FAILED for {module}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("RECOMPILE ERROR ({module}):\n{e}"));
                    }
                },
                BgResult::VerifyDone { module, result } => match result {
                    Ok((pass, details)) => {
                        self.last_parity = Some((pass, details.clone()));
                        self.status_line = if pass {
                            format!("PARITY PASS (CONST/CFG/DATAFLOW): {module}")
                        } else {
                            format!("PARITY DIFF (expected if edited): {module}")
                        };
                        self.status_color = if pass { ACCENT_GREEN } else { ACCENT_AMBER };
                        self.log(format!("PARITY ({module}): {details}"));
                    }
                    Err(e) => {
                        self.status_line = format!("Parity check error: {e}");
                        self.status_color = ACCENT_RED;
                        self.show_logs = true;
                        self.log(format!("PARITY ERROR ({module}): {e}"));
                    }
                },
            }
        }
    }

    fn find_matches(&self) -> Vec<usize> {
        let q = self.find_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.editor_text
            .lines()
            .enumerate()
            .filter_map(|(idx, line)| line.to_ascii_lowercase().contains(&q).then_some(idx + 1))
            .collect()
    }
}

fn collect_dir_paths(node: &TreeNode, prefix: &str, out: &mut Vec<String>, limit: usize) {
    for (name, child) in &node.dirs {
        if out.len() >= limit {
            return;
        }
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        out.push(full.clone());
        collect_dir_paths(child, &full, out, limit);
    }
}

fn open_in_explorer(path: &Path) {
    let _ = fs::create_dir_all(path);
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
}

impl eframe::App for LuauSdkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_bg();
        if self.active_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        // Keyboard shortcuts: Ctrl+S save, Ctrl+F find
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::S)) {
            self.save_current_script();
        }
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F)) {
            self.find_open = !self.find_open;
        }

        // -----------------------------------------------------------------
        // Top Header & Paths Bar (Studio dark chrome)
        // -----------------------------------------------------------------
        egui::TopBottomPanel::top("sdk_topbar")
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(10, 7))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                // Row 1: Branding + Primary pipeline buttons
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("RENOVICE Luau SDK")
                            .font(font_semibold(14.0))
                            .color(TEXT_BRIGHT),
                    );
                    ui.label(
                        RichText::new("U45")
                            .font(font_semibold(11.0))
                            .color(ACCENT_GREEN),
                    );
                    ui.separator();

                    let busy = self.active_job.is_some() || self.sdk.is_err();
                    ui.add_enabled_ui(!busy, |ui| {
                        if primary_button(ui, "Extract & Decompile All").clicked() {
                            self.start_extract_and_decompile_all();
                        }
                        if subtle_button(ui, "Extract Stock Only")
                            .on_hover_text("Fast ~2s extract of all .lua_B files; click any script to decompile on demand")
                            .clicked()
                        {
                            self.start_extract_only();
                        }
                        if subtle_button(ui, "Decompile All").clicked() {
                            self.start_decompile_all();
                        }
                        if subtle_button(ui, "Semanticize All")
                            .on_hover_text("Run verified AST naming + 18,994 U45 hash resolution across all decompiled scripts")
                            .clicked()
                        {
                            self.start_semanticize_all();
                        }
                        if subtle_button(ui, "Open .lua_B...").clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Warframe DE Luau", &["lua_B", "lua"])
                                .pick_file()
                            {
                                let stem = path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("Script")
                                    .trim_end_matches(".lua_B")
                                    .trim_end_matches(".lua")
                                    .to_string();
                                self.open_module(stem, self.semantic_mode, Some(path));
                            }
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let log_label = if self.show_logs { "Hide Log" } else { "Log" };
                        if subtle_button(ui, log_label).clicked() {
                            self.show_logs = !self.show_logs;
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} stock  |  {} raw  |  {} sem",
                                self.modules.len(),
                                self.raw_ready.len(),
                                self.sem_ready.len()
                            ))
                            .font(font_ui(11.5))
                            .color(TEXT_MUTED),
                        );
                    });
                });

                ui.add_space(5.0);

                // Row 2: Warframe Directory & Output Directory pickers
                ui.horizontal(|ui| {
                    let wf_ok = is_valid_warframe_dir(Path::new(&self.warframe_dir));
                    ui.label(
                        RichText::new("Warframe:")
                            .font(font_semibold(11.5))
                            .color(if wf_ok { ACCENT_GREEN } else { ACCENT_AMBER }),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.warframe_dir)
                            .desired_width(300.0)
                            .hint_text("Auto-detected Warframe directory..."),
                    );
                    if subtle_button(ui, "Browse").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.warframe_dir = dir.display().to_string();
                        }
                    }

                    ui.separator();

                    ui.label(
                        RichText::new("Output:")
                            .font(font_semibold(11.5))
                            .color(TEXT_PRIMARY),
                    );
                    let out_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.output_dir)
                            .desired_width(280.0)
                            .hint_text("Decompiled workspace folder..."),
                    );
                    if out_resp.lost_focus() {
                        self.rescan_workspace();
                    }
                    if subtle_button(ui, "Browse").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.output_dir = dir.display().to_string();
                            self.rescan_workspace();
                        }
                    }
                    if subtle_button(ui, "Open Folder").clicked() {
                        open_in_explorer(Path::new(&self.output_dir));
                    }
                });
            });

        // -----------------------------------------------------------------
        // Bottom Status Bar + Optional Log Drawer
        // -----------------------------------------------------------------
        egui::TopBottomPanel::bottom("sdk_statusbar")
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(10, 4))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(ref job) = self.active_job {
                        ui.spinner();
                        let d = job.done.load(Ordering::Relaxed);
                        let t = job.total.load(Ordering::Relaxed);
                        ui.label(RichText::new(&job.label).font(font_semibold(11.5)).color(ACCENT_BLUE));
                        if t > 0 {
                            let frac = (d as f32 / t as f32).clamp(0.0, 1.0);
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(180.0)
                                    .text(format!("{d} / {t}")),
                            );
                        }
                    } else {
                        ui.label(
                            RichText::new(&self.status_line)
                                .font(font_ui(11.5))
                                .color(self.status_color),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(ref p) = self.last_recompiled_path {
                            if subtle_button(ui, "Open Recompiled Folder").clicked() {
                                if let Some(parent) = p.parent() {
                                    open_in_explorer(parent);
                                }
                            }
                        }
                    });
                });
            });

        if self.show_logs {
            egui::TopBottomPanel::bottom("sdk_log_panel")
                .resizable(true)
                .default_height(150.0)
                .min_height(90.0)
                .frame(
                    egui::Frame::new()
                        .fill(BG_SIDEBAR)
                        .inner_margin(Margin::same(6))
                        .stroke(Stroke::new(1.0_f32, BORDER)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("OUTPUT LOG").font(font_semibold(11.0)).color(TEXT_MUTED));
                        if subtle_button(ui, "Clear").clicked() {
                            self.logs.clear();
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                        let mut text = self.logs.join("\n");
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .font(egui::FontId::monospace(11.5))
                                .desired_width(f32::INFINITY)
                                .interactive(false),
                        );
                    });
                });
        }

        // -----------------------------------------------------------------
        // Left Sidebar: Studio-style Luau Script Explorer
        // -----------------------------------------------------------------
        egui::SidePanel::left("sdk_explorer")
            .resizable(true)
            .default_width(300.0)
            .min_width(210.0)
            .max_width(520.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::same(6))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("SCRIPT EXPLORER")
                            .font(font_semibold(11.0))
                            .color(TEXT_MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if subtle_button(ui, "Refresh").clicked() {
                            self.rescan_workspace();
                        }
                    });
                });
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.search_query)
                            .desired_width(ui.available_width() - 32.0)
                            .hint_text("Search modules (e.g. CloneTheDead)..."),
                    );
                    if resp.changed() {
                        self.tree_dirty = true;
                    }
                    if !self.search_query.is_empty() && subtle_button(ui, "x").clicked() {
                        self.search_query.clear();
                        self.tree_dirty = true;
                    }
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (sc, lbl) in [
                        (ScopeFilter::All, "All"),
                        (ScopeFilter::Abilities, "Abilities"),
                        (ScopeFilter::Ui, "UI"),
                        (ScopeFilter::Scripts, "Scripts"),
                    ] {
                        if segmented_tab(ui, self.scope == sc, lbl).clicked() {
                            self.scope = sc;
                            self.tree_dirty = true;
                        }
                    }
                });

                ui.separator();
                self.rebuild_tree_if_dirty();

                if self.modules.is_empty() {
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("No scripts extracted yet.")
                                .font(font_semibold(12.5))
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Click 'Extract Stock Only' (~2s)\nor 'Extract & Decompile All' above.")
                                .font(font_ui(11.5))
                                .color(TEXT_MUTED),
                        );
                    });
                } else {
                    let mut actions = Vec::new();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            render_tree(
                                ui,
                                &self.tree,
                                "",
                                0,
                                &mut self.expanded_dirs,
                                self.selected_module.as_deref(),
                                &mut actions,
                            );
                        });
                    for act in actions {
                        match act {
                            TreeAction::OpenScript(m) => {
                                self.open_module(m, self.semantic_mode, None);
                            }
                            TreeAction::CopyText(t) => {
                                ctx.copy_text(t);
                            }
                        }
                    }
                }
            });

        // -----------------------------------------------------------------
        // Central Panel: Luau Viewer / Editor with Semantic Mode Toggle
        // -----------------------------------------------------------------
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_EDITOR).inner_margin(Margin::same(0)))
            .show(ctx, |ui| {
                // Editor Header Bar
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(10, 6))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(ref m) = self.selected_module {
                                let dirty_mark = if self.is_dirty() { " *" } else { "" };
                                ui.label(
                                    RichText::new(format!("{m}.luau{dirty_mark}"))
                                        .font(font_semibold(13.0))
                                        .color(TEXT_BRIGHT),
                                );
                                if let Some(ref key) = self.selected_content_key {
                                    ui.label(
                                        RichText::new(format!("[{key}]"))
                                            .font(egui::FontId::monospace(11.5))
                                            .color(TEXT_MUTED),
                                    );
                                }
                            } else {
                                ui.label(
                                    RichText::new("Select a script from the explorer or open a .lua_B file")
                                        .font(font_ui(12.5))
                                        .color(TEXT_MUTED),
                                );
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let busy = self.active_job.is_some();
                                let has_mod = self.selected_module.is_some();

                                ui.add_enabled_ui(!busy && has_mod, |ui| {
                                    if primary_button(ui, "Recompile -> .lua_B")
                                        .on_hover_text("Compile current Luau source (raw or semantic) back into a game-ready U45 .lua_B")
                                        .clicked()
                                    {
                                        self.start_recompile_current();
                                    }
                                    if subtle_button(ui, "Verify Parity")
                                        .on_hover_text("Run 3-gate CONST/CFG/DATAFLOW check against stock .lua_B")
                                        .clicked()
                                    {
                                        self.start_verify_current();
                                    }
                                    if subtle_button(ui, "Save").clicked() {
                                        self.save_current_script();
                                    }
                                    if subtle_button(ui, "Revert").clicked() {
                                        self.editor_text = self.clean_text.clone();
                                    }
                                    if subtle_button(ui, "Find").clicked() {
                                        self.find_open = !self.find_open;
                                    }
                                });

                                ui.separator();

                                // The star feature: Semantic Mode checkbox!
                                let prev_sem = self.semantic_mode;
                                let sem_color = if prev_sem { ACCENT_GREEN } else { TEXT_PRIMARY };
                                let cb = ui.add_enabled(
                                    !busy,
                                    egui::Checkbox::new(
                                        &mut self.semantic_mode,
                                        RichText::new("Semantic Mode")
                                            .font(font_semibold(12.0))
                                            .color(sem_color),
                                    ),
                                );
                                cb.on_hover_text(
                                    "Unchecked = Raw bytecode-exact DE Luau\nChecked = Semantically named + 18,994 U45 hashes resolved (still 100% recompilable!)",
                                );
                                if self.semantic_mode != prev_sem {
                                    if let Some(m) = self.selected_module.clone() {
                                        self.open_module(
                                            m,
                                            self.semantic_mode,
                                            self.external_stock_path.clone(),
                                        );
                                    }
                                }
                            });
                        });

                        // Optional Find bar (Ctrl+F)
                        if self.find_open && self.selected_module.is_some() {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Find:").font(font_ui(11.5)).color(TEXT_MUTED));
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.find_query)
                                        .desired_width(240.0)
                                        .hint_text("Search in current script..."),
                                );
                                let matches = self.find_matches();
                                if resp.changed() {
                                    self.find_match_idx = 0;
                                    if let Some(&line) = matches.first() {
                                        self.pending_scroll_line = Some(line);
                                    }
                                }
                                ui.label(
                                    RichText::new(if matches.is_empty() {
                                        "0 matches".to_string()
                                    } else {
                                        format!(
                                            "{} / {} (line {})",
                                            self.find_match_idx + 1,
                                            matches.len(),
                                            matches[self.find_match_idx.min(matches.len() - 1)]
                                        )
                                    })
                                    .font(font_ui(11.5))
                                    .color(TEXT_MUTED),
                                );
                                if !matches.is_empty() {
                                    if subtle_button(ui, "Prev").clicked() {
                                        self.find_match_idx = if self.find_match_idx == 0 {
                                            matches.len() - 1
                                        } else {
                                            self.find_match_idx - 1
                                        };
                                        self.pending_scroll_line = Some(matches[self.find_match_idx]);
                                    }
                                    if subtle_button(ui, "Next").clicked() {
                                        self.find_match_idx = (self.find_match_idx + 1) % matches.len();
                                        self.pending_scroll_line = Some(matches[self.find_match_idx]);
                                    }
                                }
                                if subtle_button(ui, "Close").clicked() {
                                    self.find_open = false;
                                }
                            });
                        }

                        // Parity badge strip when verified
                        if let Some((pass, ref msg)) = self.last_parity {
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                let (badge, col) = if pass {
                                    ("3-GATE PARITY PASS", ACCENT_GREEN)
                                } else {
                                    ("3-GATE DIFF", ACCENT_AMBER)
                                };
                                ui.label(RichText::new(badge).font(font_semibold(11.0)).color(col));
                                ui.label(RichText::new(msg).font(egui::FontId::monospace(11.0)).color(TEXT_MUTED));
                            });
                        }
                    });

                // Main Code Editor Area
                if self.selected_module.is_none() {
                    ui.centered_and_justified(|ui| {
                        egui::Frame::new()
                            .fill(BG_ELEVATED)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(24))
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("RENOVICE Warframe Luau SDK (U45)")
                                            .font(font_semibold(16.0))
                                            .color(TEXT_BRIGHT),
                                    );
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(
                                            "1. Verify your Warframe directory in the top bar (auto-detected).\n\
                                             2. Click 'Extract Stock Only' (~2s) or 'Extract & Decompile All'.\n\
                                             3. Click any script to view raw bytecode-exact Luau.\n\
                                             4. Tick 'Semantic Mode' to view named locals + 18,994 resolved hashes.\n\
                                             5. Edit any script and click 'Recompile -> .lua_B' to build for Warframe.",
                                        )
                                        .font(font_ui(12.5))
                                        .color(TEXT_PRIMARY),
                                    );
                                });
                            });
                    });
                } else {
                    let line_count = self.editor_text.lines().count().max(1);
                    let mut gutter = String::with_capacity(line_count * 6);
                    for n in 1..=line_count {
                        use std::fmt::Write;
                        let _ = writeln!(&mut gutter, "{n:>5}");
                    }

                    let mut scroll = egui::ScrollArea::both().auto_shrink([false, false]);
                    if let Some(target_line) = self.pending_scroll_line.take() {
                        let y = ((target_line.saturating_sub(4)) as f32) * 16.5;
                        scroll = scroll.vertical_scroll_offset(y);
                    }

                    scroll.show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            // Line number gutter
                            ui.add(
                                egui::TextEdit::multiline(&mut gutter.as_str())
                                    .font(egui::FontId::monospace(13.0))
                                    .desired_width(48.0)
                                    .text_color(TEXT_MUTED)
                                    .frame(false)
                                    .interactive(false),
                            );
                            ui.separator();
                            let mut layouter =
                                |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                    let job = highlight_luau(string, 13.0, wrap_width);
                                    ui.fonts(|f| f.layout_job(job))
                                };
                            ui.add(
                                egui::TextEdit::multiline(&mut self.editor_text)
                                    .code_editor()
                                    .font(egui::FontId::monospace(13.0))
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(line_count.max(40))
                                    .frame(false)
                                    .layouter(&mut layouter),
                            );
                        });
                    });
                }
            });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RENOVICE Luau SDK — Warframe U45 Decompiler & Recompiler")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([920.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RENOVICE Luau SDK",
        options,
        Box::new(|cc| Ok(Box::new(LuauSdkApp::new(cc)))),
    )
}
