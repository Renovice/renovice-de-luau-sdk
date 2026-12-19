# RENOVICE DE Luau SDK (U45)

A standalone, shareable Warframe DE Luau toolchain & mini-Studio GUI (`RenoviceLuauSDK.exe`) supporting **Update 45 (`0e 03`, FNV seed `0xAED008B8`)** and **Update 44 (`09 03`, FNV seed `0x768E5ED0`)** bytecode containers.

It bundles **only** the Luau SDK (no runtime bootstrapper, no D3D12 viewer, no game files, and no OpenWF server code):
- **`RenoviceLuauSDK.exe`** — Stripped-down dark-theme Studio GUI for browsing, decompiling, semanticizing, editing, recompiling, and verifying Warframe Luau scripts.
- **`bin/derecomp.exe`** — Native DE Luau decompiler, recompiler, and 3-gate parity verifier (`CONST-ID`, `CFG-ID`, `DATAFLOW-ID` — 100.00% certified across the U45 stock corpus).
- **`bin/renovice-lua.exe`** — Verified Rust AST semantic naming & hash-resolution engine.
- **`shared/semantic-sdk/`** — 18,994 verified U45 `Name__<hex>` resolutions, native signatures, cross-module signatures, enums, and SWIG constants.
- **Pure-Rust cache extraction** — Reads `Cache.Windows\B.Font.{toc,cache}` directly via `oozextract` with zero proprietary DLL dependencies.

## Quick Start (GUI)

1. Double-click **`RenoviceLuauSDK.exe`**.
2. Check the **Warframe** path in the top bar (auto-detected on startup, or click **Browse** to point at your Warframe install folder).
3. Check the **Output** workspace path (defaults to `./workspace` right next to `RenoviceLuauSDK.exe`, or click **Browse** to pick any folder):
   - `workspace/stock/` — Extracted stock `.lua_B` modules + `manifest.json`
   - `workspace/raw/` — Raw bytecode-exact decompiled `.luau` files
   - `workspace/semantic/` — Semantically named + U45-hash-resolved `.luau` files
   - `workspace/recompiled/` — Game-ready recompiled `<contentKey> (<ModuleName>).lua_B` files
4. Click **Extract Stock Only** (~3s for all ~5,754 scripts; clicking any script in the tree decompiles it on demand) or **Extract & Decompile All**.
5. Click any script in the **Script Explorer** (filter by `All` / `Abilities` / `UI` / `Scripts` or search by name).
6. Toggle **`[✓] Semantic Mode`** in the editor toolbar to switch cleanly between:
   - **Unchecked:** Raw bytecode-exact DE Luau
   - **Checked:** Semantically named locals + resolved U45 hashes (still 100% recompilable!)
7. Edit any script (`Ctrl+S` to save, `Ctrl+F` to search), click **Recompile -> .lua_B** to build a game-ready U45 `.lua_B`, and click **Verify Parity** to run the 3-gate `CONST-ID` / `CFG-ID` / `DATAFLOW-ID` check against stock.
8. You can also click **Open .lua_B...** to inspect, semanticize, edit, and recompile any standalone `.lua_B` file directly.

## CLI Usage

Both native executables are standalone (Windows system DLLs only):

```powershell
# Raw bytecode-exact U45 decompile
.\bin\derecomp.exe decompile-mod-u45 .\workspace\stock\Lotus_Powersuits_Necro_Abilities_CloneTheDead.lua_B .\out.luau

# Recompile raw OR semantic Luau back into a game-ready U45 .lua_B
.\bin\derecomp.exe recompile-u45 .\out.luau .\rebuilt.lua_B

# 3-gate stock parity verification (CONST-ID + CFG-ID + DATAFLOW-ID)
.\bin\derecomp.exe identity-all .\workspace\stock\Lotus_Powersuits_Necro_Abilities_CloneTheDead.lua_B .\rebuilt.lua_B --u45
```

## Building the GUI App from Source

The GUI app in [`app/`](app/) is 100% standalone Rust (`eframe 0.31`, zero workspace path dependencies):

```powershell
cd app
cargo build --release
Copy-Item .\target\release\RenoviceLuauSDK.exe ..\RenoviceLuauSDK.exe -Force

# End-to-end live U45 test (extract + decompile + semanticize + recompile + 3-gate parity)
cargo test --release -- --nocapture
```

## Repository Map

| Path | Purpose |
|---|---|
| `RenoviceLuauSDK.exe` | Prebuilt standalone Windows x64 GUI application. |
| `app/` | Standalone Rust source for `RenoviceLuauSDK.exe`. |
| `bin/` | Prebuilt `derecomp.exe` (U45/U44 decompiler/recompiler) and `renovice-lua.exe` (semantic pass engine). |
| `shared/semantic-sdk/` | Verified U45 resolved symbol names (`18,994` hashes), native/cross-module signatures, enums, and SWIG constants. |
| `profiles/u45/` & `profiles/u44/` | U45 and U44 build profiles and name-hash maps. |
| `src/`, `data/`, `cert/`, `docs/` | Legacy/reference translator sources, fixtures, and research docs. |

## Licensing

No license has been selected for the RENOVICE source in this assembled repository. The bundled Luau components retain their upstream license in `third-party/luau/LICENSE.txt`; see `THIRD_PARTY_NOTICES.md`.
