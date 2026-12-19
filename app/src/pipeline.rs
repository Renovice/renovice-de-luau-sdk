use crate::extract::{fnv1a64_hex, sha256_hex, win_long_path};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn short_tmp_root() -> PathBuf {
    let dir = std::env::temp_dir().join("rlsdk_t");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn next_tmp_tag() -> String {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}_{}", std::process::id(), seq)
}

fn needs_short_path(p: &Path) -> bool {
    p.as_os_str().len() >= 225
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn silent_cmd(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[derive(Debug, Clone)]
pub struct SdkPaths {
    pub root: PathBuf,
    pub derecomp_exe: PathBuf,
    pub renovice_lua_exe: PathBuf,
    pub u45_resolved_names: PathBuf,
}

impl SdkPaths {
    pub fn discover() -> Result<Self, String> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            let mut cur = exe.parent();
            for _ in 0..5 {
                if let Some(d) = cur {
                    roots.push(d.to_path_buf());
                    cur = d.parent();
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            let mut cur = Some(cwd.as_path());
            for _ in 0..5 {
                if let Some(d) = cur {
                    roots.push(d.to_path_buf());
                    cur = d.parent();
                }
            }
        }

        for r in roots {
            let derecomp = r.join("bin").join("derecomp.exe");
            let rlua = r.join("bin").join("renovice-lua.exe");
            if derecomp.is_file() && rlua.is_file() {
                let names = r
                    .join("shared")
                    .join("semantic-sdk")
                    .join("u45_resolved_names.tsv");
                return Ok(Self {
                    root: r,
                    derecomp_exe: derecomp,
                    renovice_lua_exe: rlua,
                    u45_resolved_names: names,
                });
            }
        }

        Err(
            "Could not locate bin/derecomp.exe and bin/renovice-lua.exe next to RenoviceLuauSDK.exe"
                .into(),
        )
    }
}

pub fn default_output_dir(sdk_root: &Path) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            // If running from target/release inside app/, put workspace at sdk_root/workspace.
            let is_cargo_target = parent
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("release") || s.eq_ignore_ascii_case("debug"))
                .unwrap_or(false);
            if !is_cargo_target {
                return parent.join("workspace");
            }
        }
    }
    sdk_root.join("workspace")
}

pub fn detect_is_u45_bytes(bytes: &[u8]) -> bool {
    !(bytes.len() >= 2 && bytes[0] == 0x09 && bytes[1] == 0x03)
}

pub fn detect_is_u45_source(source: &str) -> bool {
    !source.contains("RENOVICE_NAME_HASH_SEED: 768e5ed0")
}

/// Decompile one `.lua_B` file into raw bytecode-exact Luau source.
pub fn decompile_single(sdk: &SdkPaths, stock_file: &Path, out_luau: &Path) -> Result<String, String> {
    let stock_io = win_long_path(stock_file);
    let out_io = win_long_path(out_luau);
    let bytes = fs::read(&stock_io)
        .map_err(|e| format!("Failed reading {}: {e}", stock_file.display()))?;
    let is_u45 = detect_is_u45_bytes(&bytes);
    let mode = if is_u45 {
        "decompile-mod-u45"
    } else {
        "decompile-mod-u44"
    };
    if let Some(parent) = out_io.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }

    // C++ derecomp.exe uses narrow Win32 paths (MAX_PATH=260). Stage through a short
    // temp path whenever input or output approaches MAX_PATH so zero modules are skipped.
    let use_short = needs_short_path(stock_file) || needs_short_path(out_luau);
    let (cmd_in, cmd_out, cleanup_in, cleanup_out) = if use_short {
        let root = short_tmp_root();
        let tag = next_tmp_tag();
        let ti = root.join(format!("in_{tag}.lua_B"));
        let to = root.join(format!("out_{tag}.luau"));
        fs::write(&ti, &bytes).map_err(|e| format!("Failed staging temp input: {e}"))?;
        (ti.clone(), to.clone(), Some(ti), Some(to))
    } else {
        (stock_file.to_path_buf(), out_luau.to_path_buf(), None, None)
    };

    let out = silent_cmd(&sdk.derecomp_exe)
        .current_dir(&sdk.root)
        .arg(mode)
        .arg(&cmd_in)
        .arg(&cmd_out)
        .output()
        .map_err(|e| format!("Failed running derecomp.exe: {e}"))?;

    if let Some(ref p) = cleanup_in {
        let _ = fs::remove_file(p);
    }
    if !out.status.success() {
        if let Some(ref p) = cleanup_out {
            let _ = fs::remove_file(p);
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "derecomp {mode} failed (exit {:?}): {}{}",
            out.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    let text = fs::read_to_string(&cmd_out)
        .map_err(|e| format!("Failed reading decompiled output {}: {e}", cmd_out.display()))?;
    if let Some(ref p) = cleanup_out {
        fs::write(&out_io, &text)
            .map_err(|e| format!("Failed writing {}: {e}", out_luau.display()))?;
        let _ = fs::remove_file(p);
    }
    Ok(text)
}

pub struct BatchDecompileSummary {
    pub total: usize,
    pub decompiled: usize,
    pub skipped_cached: usize,
    pub failed: usize,
    pub first_errors: Vec<String>,
}

/// Parallel batch raw decompile of all `.lua_B` files in `stock_dir` into `raw_dir`.
pub fn decompile_all(
    sdk: &SdkPaths,
    stock_dir: &Path,
    raw_dir: &Path,
    overwrite: bool,
    progress_done: &Arc<AtomicUsize>,
    progress_total: &Arc<AtomicUsize>,
) -> Result<BatchDecompileSummary, String> {
    fs::create_dir_all(raw_dir)
        .map_err(|e| format!("Failed creating {}: {e}", raw_dir.display()))?;
    let mut files: Vec<PathBuf> = fs::read_dir(stock_dir)
        .map_err(|e| format!("Failed reading {}: {e}", stock_dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(".lua_B"))
                .unwrap_or(false)
        })
        .collect();
    // Longest-processing-time-first (largest .lua_B first) so giant modules like
    // LoadOutRedux start at t=0 in parallel instead of stalling at the tail.
    files.sort_by(|a, b| {
        let sa = fs::metadata(win_long_path(a)).map(|m| m.len()).unwrap_or(0);
        let sb = fs::metadata(win_long_path(b)).map(|m| m.len()).unwrap_or(0);
        sb.cmp(&sa).then_with(|| a.cmp(b))
    });

    progress_done.store(0, Ordering::Relaxed);
    progress_total.store(files.len(), Ordering::Relaxed);

    let decompiled = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let errs = std::sync::Mutex::new(Vec::<String>::new());

    files.par_iter().for_each(|stock_path| {
        let stem = stock_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .trim_end_matches(".lua_B");
        let out_luau = raw_dir.join(format!("{stem}.luau"));
        if !overwrite && win_long_path(&out_luau).is_file() {
            skipped.fetch_add(1, Ordering::Relaxed);
            progress_done.fetch_add(1, Ordering::Relaxed);
            return;
        }
        match decompile_single(sdk, stock_path, &out_luau) {
            Ok(_) => {
                decompiled.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                failed.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut g) = errs.lock() {
                    if g.len() < 10 {
                        g.push(format!("{stem}: {e}"));
                    }
                }
            }
        }
        progress_done.fetch_add(1, Ordering::Relaxed);
    });

    Ok(BatchDecompileSummary {
        total: files.len(),
        decompiled: decompiled.load(Ordering::Relaxed),
        skipped_cached: skipped.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
        first_errors: errs.into_inner().unwrap_or_default(),
    })
}

const SEMANTIC_STAGES: &str =
    "ast-resolve-hashes,ast-inline-temps,ast-split-ssa,ast-name-locals,ast-syntax-sugar,ast-fold-idioms";

/// Run the full verified semantic naming & hash-resolution pipeline on ONE module on demand.
pub fn semanticize_single(
    sdk: &SdkPaths,
    module_name: &str,
    raw_source: &str,
    stock_dir: Option<&Path>,
    out_sem_luau: &Path,
) -> Result<String, String> {
    // Always stage inside a short %TEMP% root with short folder "m0" so deep OneDrive/user
    // paths and 150+ char module names never hit Windows MAX_PATH (260).
    let tmp_root = short_tmp_root().join(format!("s_{}", next_tmp_tag()));
    let _ = fs::remove_dir_all(&tmp_root);
    let mod_dir = tmp_root.join("m0");
    fs::create_dir_all(&mod_dir)
        .map_err(|e| format!("Failed creating temp semantic dir: {e}"))?;

    let readable_in = mod_dir.join("readable.luau");
    fs::write(&readable_in, raw_source)
        .map_err(|e| format!("Failed writing temp readable.luau: {e}"))?;

    let src_sha = sha256_hex(raw_source.as_bytes());
    let mut staged_stock_dir: Option<PathBuf> = None;
    let mut stock_sha: Option<String> = None;
    if let Some(sd) = stock_dir.filter(|d| d.is_dir()) {
        let orig_stock = win_long_path(&sd.join(format!("{module_name}.lua_B")));
        if let Ok(b) = fs::read(&orig_stock) {
            stock_sha = Some(sha256_hex(&b));
            if needs_short_path(&sd.join(format!("{module_name}.lua_B"))) {
                let st_dir = tmp_root.join("st");
                let _ = fs::create_dir_all(&st_dir);
                let st_file = st_dir.join(format!("{module_name}.lua_B"));
                if fs::write(&st_file, &b).is_ok() {
                    staged_stock_dir = Some(st_dir);
                }
            } else {
                staged_stock_dir = Some(sd.to_path_buf());
            }
        }
    }

    let report = serde_json::json!({
        "summary": { "modules": 1 },
        "inputs": {},
        "results": [{
            "module": module_name,
            "outputDirectory": "m0",
            "sourceSha256": src_sha,
            "stockSha256": stock_sha,
            "edits": [],
            "attempts": []
        }],
        "errors": []
    });
    fs::write(
        tmp_root.join("report.json"),
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Failed writing temp report.json: {e}"))?;

    let mut cmd = silent_cmd(&sdk.renovice_lua_exe);
    cmd.current_dir(&sdk.root)
        .arg("run-passes")
        .arg("--stages")
        .arg(SEMANTIC_STAGES)
        .arg("--compiler-exe")
        .arg(&sdk.derecomp_exe)
        .arg("--in-place")
        .arg("--no-cache")
        .arg("--jobs")
        .arg("1");
    if let Some(ref sd) = staged_stock_dir {
        cmd.arg("--stock").arg(sd);
    }
    if sdk.u45_resolved_names.is_file() {
        cmd.env("RENOVICE_U45_RESOLVED_NAMES", &sdk.u45_resolved_names);
    }
    cmd.arg(&tmp_root);

    let out = cmd
        .output()
        .map_err(|e| format!("Failed running renovice-lua.exe: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let _ = fs::remove_dir_all(&tmp_root);
        return Err(format!(
            "Semantic pass failed (exit {:?}): {}{}",
            out.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    let result = fs::read_to_string(&readable_in)
        .map_err(|e| format!("Failed reading semantic result: {e}"))?;
    let out_io = win_long_path(out_sem_luau);
    if let Some(parent) = out_io.parent() {
        fs::create_dir_all(parent).ok();
    }
    fs::write(&out_io, &result)
        .map_err(|e| format!("Failed writing {}: {e}", out_sem_luau.display()))?;
    let _ = fs::remove_dir_all(&tmp_root);
    Ok(result)
}

/// Batch semanticize all raw `.luau` scripts into `sem_dir` using `renovice-lua.exe run-passes`.
pub fn semanticize_all(
    sdk: &SdkPaths,
    raw_dir: &Path,
    stock_dir: Option<&Path>,
    sem_dir: &Path,
    progress_done: &Arc<AtomicUsize>,
    progress_total: &Arc<AtomicUsize>,
) -> Result<(usize, String), String> {
    let mut raw_files: Vec<PathBuf> = fs::read_dir(win_long_path(raw_dir))
        .map_err(|e| format!("Failed reading {}: {e}", raw_dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("luau"))
                .unwrap_or(false)
        })
        .collect();
    raw_files.sort();
    if raw_files.is_empty() {
        return Err("No raw .luau files found. Run 'Extract & Decompile All' first.".into());
    }

    progress_done.store(0, Ordering::Relaxed);
    progress_total.store(raw_files.len(), Ordering::Relaxed);

    // Stage inside a short %TEMP% root with compact numeric folders ("m00000") so
    // deeply nested workspaces never hit Windows MAX_PATH (260).
    let run_dir = short_tmp_root().join(format!("b_{}", next_tmp_tag()));
    let _ = fs::remove_dir_all(&run_dir);
    fs::create_dir_all(&run_dir)
        .map_err(|e| format!("Failed creating {}: {e}", run_dir.display()))?;

    let mut eff_stock_dir: Option<PathBuf> = stock_dir.filter(|d| d.is_dir()).map(|d| d.to_path_buf());
    let need_stage_stock = eff_stock_dir
        .as_ref()
        .map(|d| d.as_os_str().len() >= 80)
        .unwrap_or(false);
    let staged_stock_root = if need_stage_stock {
        let st = run_dir.join("st");
        let _ = fs::create_dir_all(&st);
        eff_stock_dir = Some(st.clone());
        Some(st)
    } else {
        None
    };

    let mut rows = Vec::with_capacity(raw_files.len());
    let mut idx_to_module: Vec<(String, String)> = Vec::with_capacity(raw_files.len());
    for (idx, f) in raw_files.iter().enumerate() {
        let module = f
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if module.is_empty() {
            continue;
        }
        let short_od = format!("m{idx:05}");
        let mod_dir = run_dir.join(&short_od);
        fs::create_dir_all(&mod_dir).map_err(|e| format!("mkdir failed: {e}"))?;
        let text = fs::read_to_string(win_long_path(f)).map_err(|e| format!("read failed: {e}"))?;
        let src_sha = sha256_hex(text.as_bytes());
        fs::write(mod_dir.join("readable.luau"), &text)
            .map_err(|e| format!("write failed: {e}"))?;
        let stock_sha = stock_dir
            .map(|d| win_long_path(&d.join(format!("{module}.lua_B"))))
            .filter(|p| p.is_file())
            .and_then(|p| {
                let bytes = fs::read(&p).ok()?;
                if let Some(ref st_root) = staged_stock_root {
                    let dst = st_root.join(format!("{module}.lua_B"));
                    if fs::hard_link(&p, &dst).is_err() {
                        let _ = fs::write(&dst, &bytes);
                    }
                }
                Some(sha256_hex(&bytes))
            });
        rows.push(serde_json::json!({
            "module": module,
            "outputDirectory": short_od,
            "sourceSha256": src_sha,
            "stockSha256": stock_sha,
            "edits": [],
            "attempts": []
        }));
        idx_to_module.push((short_od, module));
        progress_done.fetch_add(1, Ordering::Relaxed);
    }

    let report = serde_json::json!({
        "summary": { "modules": rows.len() },
        "inputs": {},
        "results": rows,
        "errors": []
    });
    fs::write(
        run_dir.join("report.json"),
        serde_json::to_string(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Failed writing report.json: {e}"))?;

    let mut cmd = silent_cmd(&sdk.renovice_lua_exe);
    cmd.current_dir(&sdk.root)
        .arg("run-passes")
        .arg("--stages")
        .arg(SEMANTIC_STAGES)
        .arg("--compiler-exe")
        .arg(&sdk.derecomp_exe)
        .arg("--in-place");
    if let Some(ref sd) = eff_stock_dir {
        cmd.arg("--stock").arg(sd);
    }
    if sdk.u45_resolved_names.is_file() {
        cmd.env("RENOVICE_U45_RESOLVED_NAMES", &sdk.u45_resolved_names);
    }
    cmd.arg(&run_dir);

    let out = cmd
        .output()
        .map_err(|e| format!("Failed running renovice-lua.exe: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        let _ = fs::remove_dir_all(&run_dir);
        return Err(format!(
            "Batch semanticize failed (exit {:?}): {}{}",
            out.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    fs::create_dir_all(win_long_path(sem_dir)).ok();
    let mut copied = 0usize;
    for (short_od, module) in &idx_to_module {
        let src = run_dir.join(short_od).join("readable.luau");
        if let Ok(bytes) = fs::read(&src) {
            let dst = win_long_path(&sem_dir.join(format!("{module}.luau")));
            if fs::write(&dst, &bytes).is_ok() {
                copied += 1;
            }
        }
    }
    let _ = fs::remove_dir_all(&run_dir);

    let summary_tail = stdout
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ");
    Ok((copied, summary_tail))
}

pub struct RecompileResult {
    pub out_path: PathBuf,
    pub bytes: usize,
    pub sha256: String,
    pub content_key: String,
}

/// Recompile edited raw or semantic Luau source back into a game-ready U45/U44 `.lua_B`.
pub fn recompile_luau(
    sdk: &SdkPaths,
    source: &str,
    module_name: &str,
    stock_lua_b: Option<&Path>,
    out_recompiled_dir: &Path,
) -> Result<RecompileResult, String> {
    fs::create_dir_all(win_long_path(out_recompiled_dir))
        .map_err(|e| format!("Failed creating {}: {e}", out_recompiled_dir.display()))?;
    let tag = next_tmp_tag();
    let tmp_root = short_tmp_root();
    let tmp_src = tmp_root.join(format!("rc_{tag}.luau"));
    let tmp_out = tmp_root.join(format!("rc_{tag}.lua_B"));
    fs::write(&tmp_src, source).map_err(|e| format!("Failed writing temp source: {e}"))?;

    let is_u45 = detect_is_u45_source(source);
    let mode = if is_u45 {
        "recompile-u45"
    } else {
        "recompile-u44"
    };

    let stock_key = stock_lua_b
        .map(win_long_path)
        .filter(|p| p.is_file())
        .and_then(|p| fs::read(&p).ok())
        .map(|b| fnv1a64_hex(&b));

    let out = silent_cmd(&sdk.derecomp_exe)
        .current_dir(&sdk.root)
        .arg(mode)
        .arg(&tmp_src)
        .arg(&tmp_out)
        .output()
        .map_err(|e| format!("Failed running derecomp.exe: {e}"))?;
    let _ = fs::remove_file(&tmp_src);

    if !out.status.success() {
        let _ = fs::remove_file(&tmp_out);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "Recompile failed ({mode}, exit {:?}):\n{}\n{}",
            out.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    let compiled_bytes = fs::read(&tmp_out)
        .map_err(|e| format!("Failed reading compiled output: {e}"))?;
    let _ = fs::remove_file(&tmp_out);

    let key = stock_key.unwrap_or_else(|| fnv1a64_hex(&compiled_bytes));
    let final_path = out_recompiled_dir.join(format!("{key} ({module_name}).lua_B"));
    fs::write(win_long_path(&final_path), &compiled_bytes)
        .map_err(|e| format!("Failed saving {}: {e}", final_path.display()))?;

    Ok(RecompileResult {
        out_path: final_path,
        bytes: compiled_bytes.len(),
        sha256: sha256_hex(&compiled_bytes),
        content_key: key,
    })
}

/// Run the 3-gate stock parity check (CONST-ID / CFG-ID / DATAFLOW-ID) against stock `.lua_B`.
pub fn verify_parity(
    sdk: &SdkPaths,
    stock_lua_b: &Path,
    cand_lua_b: &Path,
) -> Result<(bool, String), String> {
    let stock_bytes = fs::read(win_long_path(stock_lua_b))
        .map_err(|e| format!("Failed reading {}: {e}", stock_lua_b.display()))?;
    let is_u45 = detect_is_u45_bytes(&stock_bytes);

    let use_short = needs_short_path(stock_lua_b) || needs_short_path(cand_lua_b);
    let (arg_stock, arg_cand, cleanup) = if use_short {
        let tag = next_tmp_tag();
        let root = short_tmp_root();
        let ts = root.join(format!("vs_{tag}.lua_B"));
        let tc = root.join(format!("vc_{tag}.lua_B"));
        let cand_bytes = fs::read(win_long_path(cand_lua_b))
            .map_err(|e| format!("Failed reading {}: {e}", cand_lua_b.display()))?;
        fs::write(&ts, &stock_bytes).map_err(|e| format!("Failed staging stock: {e}"))?;
        fs::write(&tc, &cand_bytes).map_err(|e| format!("Failed staging candidate: {e}"))?;
        (ts.clone(), tc.clone(), Some((ts, tc)))
    } else {
        (stock_lua_b.to_path_buf(), cand_lua_b.to_path_buf(), None)
    };

    let mut cmd = silent_cmd(&sdk.derecomp_exe);
    cmd.current_dir(&sdk.root)
        .arg("identity-all")
        .arg(&arg_stock)
        .arg(&arg_cand);
    if is_u45 {
        cmd.arg("--u45");
    } else {
        cmd.arg("--u44");
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed running derecomp identity-all: {e}"))?;
    if let Some((ts, tc)) = cleanup {
        let _ = fs::remove_file(ts);
        let _ = fs::remove_file(tc);
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let combined = if stderr.is_empty() {
        stdout
    } else if stdout.is_empty() {
        stderr
    } else {
        format!("{stdout}\n{stderr}")
    };
    Ok((out.status.success(), combined))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{auto_detect_warframe_dir, extract_stock_from_warframe};

    #[test]
    fn e2e_u45_extract_decompile_semantic_recompile_parity() {
        let sdk = SdkPaths::discover().expect("SdkPaths::discover failed");
        assert!(sdk.derecomp_exe.is_file(), "missing derecomp.exe");
        assert!(sdk.renovice_lua_exe.is_file(), "missing renovice-lua.exe");
        assert!(sdk.u45_resolved_names.is_file(), "missing u45_resolved_names.tsv");

        let wf_dir = auto_detect_warframe_dir().expect("Warframe directory not auto-detected");
        println!("Auto-detected Warframe: {}", wf_dir.display());

        let tmp = std::env::temp_dir().join("renovice_luau_sdk_e2e_test");
        let _ = fs::remove_dir_all(&tmp);
        let stock_dir = tmp.join("stock");
        let raw_dir = tmp.join("raw");
        let sem_dir = tmp.join("semantic");
        let recompiled_dir = tmp.join("recompiled");

        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        let ext = extract_stock_from_warframe(&wf_dir, &stock_dir, &done, &total)
            .expect("extract_stock_from_warframe failed");
        println!(
            "Extracted {} modules (v0e03={}, v0903={}, failed={}) in {}ms [build={}]",
            ext.extracted, ext.v0e03, ext.v0903, ext.failed, ext.elapsed_ms, ext.build_version
        );
        assert!(ext.extracted >= 5000, "expected >= 5000 modules, got {}", ext.extracted);
        assert_eq!(ext.failed, 0, "expected 0 extraction failures, got {}", ext.failed);

        let module = "Lotus_Powersuits_Necro_Abilities_CloneTheDead";
        let stock_file = stock_dir.join(format!("{module}.lua_B"));
        assert!(stock_file.is_file(), "missing extracted {}", stock_file.display());

        // 1. Raw decompile
        let raw_path = raw_dir.join(format!("{module}.luau"));
        let raw_src = decompile_single(&sdk, &stock_file, &raw_path).expect("decompile_single failed");
        assert!(raw_src.len() > 2000, "raw output unexpectedly small: {}", raw_src.len());
        let raw_name_hashes = raw_src.matches("Name__").count();
        println!("Raw decompile OK: {} bytes, {} Name__ hashes", raw_src.len(), raw_name_hashes);

        // 2. Semanticize
        let sem_path = sem_dir.join(format!("{module}.luau"));
        let sem_src = semanticize_single(&sdk, module, &raw_src, Some(&stock_dir), &sem_path)
            .expect("semanticize_single failed");
        assert!(sem_src.len() > 2000, "semantic output unexpectedly small: {}", sem_src.len());
        let sem_name_hashes = sem_src.matches("Name__").count();
        println!(
            "Semantic pass OK: {} bytes, {} remaining Name__ hashes (down from {})",
            sem_src.len(),
            sem_name_hashes,
            raw_name_hashes
        );
        assert!(
            sem_name_hashes < raw_name_hashes,
            "expected semantic pass to resolve Name__ hashes (raw={raw_name_hashes}, sem={sem_name_hashes})"
        );
        assert_ne!(raw_src, sem_src, "semantic output should differ from raw output");

        // 3. Recompile raw & verify 3-gate parity
        let rec_raw = recompile_luau(&sdk, &raw_src, module, Some(&stock_file), &recompiled_dir)
            .expect("recompile raw failed");
        assert!(rec_raw.out_path.is_file());
        let (pass_raw, msg_raw) = verify_parity(&sdk, &stock_file, &rec_raw.out_path)
            .expect("verify_parity raw failed");
        println!("Raw parity pass={pass_raw}: {msg_raw}");
        assert!(pass_raw, "Raw 3-gate parity failed: {msg_raw}");

        // 4. Recompile semantic & verify 3-gate parity
        let rec_sem = recompile_luau(&sdk, &sem_src, module, Some(&stock_file), &recompiled_dir)
            .expect("recompile semantic failed");
        assert!(rec_sem.out_path.is_file());
        let (pass_sem, msg_sem) = verify_parity(&sdk, &stock_file, &rec_sem.out_path)
            .expect("verify_parity semantic failed");
        println!("Semantic parity pass={pass_sem}: {msg_sem}");
        assert!(pass_sem, "Semantic 3-gate parity failed: {msg_sem}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn e2e_deep_long_path_module_over_260_chars() {
        let sdk = SdkPaths::discover().expect("SdkPaths::discover failed");
        let long_mod = "Lotus_Weapons_Thanotech_EntFistIncarnon_EntratiFistClawIncarnonEvolutions_EntratiFistClawIncarnonChallenges_EntratiFistClawIncarnonMatchChallengeB";
        let repo_stock = sdk
            .root
            .join("workspace")
            .join("stock")
            .join(format!("{long_mod}.lua_B"));
        if !win_long_path(&repo_stock).is_file() {
            return;
        }
        // Intentionally nest deeper than Windows MAX_PATH (260 chars)!
        let deep_root = std::env::temp_dir()
            .join("renovice_deep_long_path_regression_test_folder_segment_one")
            .join("nested_segment_two_making_total_over_280_chars");
        let _ = fs::remove_dir_all(win_long_path(&deep_root));
        let stock_dir = deep_root.join("stock");
        let raw_dir = deep_root.join("raw");
        let sem_dir = deep_root.join("semantic");
        let rec_dir = deep_root.join("recompiled");
        fs::create_dir_all(win_long_path(&stock_dir)).unwrap();

        let deep_stock = stock_dir.join(format!("{long_mod}.lua_B"));
        let deep_raw = raw_dir.join(format!("{long_mod}.luau"));
        let deep_sem = sem_dir.join(format!("{long_mod}.luau"));
        assert!(
            deep_raw.as_os_str().len() > 265,
            "expected path > 265 chars, got {}",
            deep_raw.as_os_str().len()
        );
        fs::copy(win_long_path(&repo_stock), win_long_path(&deep_stock)).unwrap();

        let raw_src = decompile_single(&sdk, &deep_stock, &deep_raw)
            .expect("decompile_single failed on >265-char path");
        assert!(win_long_path(&deep_raw).is_file());
        let sem_src = semanticize_single(&sdk, long_mod, &raw_src, Some(&stock_dir), &deep_sem)
            .expect("semanticize_single failed on >265-char path");
        assert!(win_long_path(&deep_sem).is_file());
        let rc = recompile_luau(&sdk, &sem_src, long_mod, Some(&deep_stock), &rec_dir)
            .expect("recompile_luau failed on >265-char path");
        let (pass, msg) = verify_parity(&sdk, &deep_stock, &rc.out_path)
            .expect("verify_parity failed on >265-char path");
        println!("Long-path ({} chars) parity pass={pass}: {msg}", deep_raw.as_os_str().len());
        assert!(pass, "long-path parity failed: {msg}");

        let _ = fs::remove_dir_all(win_long_path(&deep_root));
    }
}
