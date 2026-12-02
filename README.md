# Codex Context Dashboard（Codex 桌面版標題列儀表 ＋ 本機用量面板）

[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-blue.svg)](#安裝與使用)
[![Locale](https://img.shields.io/badge/Locale-繁體中文%20(zh--TW)-brightgreen.svg)](#功能特色)
[![Built with](https://img.shields.io/badge/Built%20with-Rust%20%2B%20Win32-orange.svg)](#自行編譯)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)

專為 **Windows 版 OpenAI Codex Desktop** 打造的輕量原生標題列儀表板與本機 Token 用量分析工具——風格參考 Antigravity Context Meter，**完全不修改 Codex 核心檔案、不怕官方更新洗掉**。

---

## ✨ 功能特色

### 1. 標題列精簡條（原生貼附 Codex 右上角）
- **抗鋸齒圓環視覺**：32-bit BGRA 4× 超取樣抗鋸齒圓環＋離屏雙緩衝，**零閃爍**。
- **支援一般視窗與最大化**：自動修正 Windows 最大化邊框裁切與前景層級，切去其他程式時不遮擋。
- **一眼掌握關鍵指標**：
  - 🟢 **5 小時配額環（`5h`）**與 **1 週配額環（`7d`）**（透過本機 `codex app-server` 讀取真實剩餘百分比，低於 20% 變黃、10% 變紅）。
  - ◐ **目前對話上下文占用率（`%`）**（自動追蹤最新活躍會話的 `last_token_usage / model_context_window`）。
  - ⚡ **即時生成速度（`tok/s`）**（依本機對話時間戳即時推算）。
  - 📊 **累計處理 Token（如 `601.5M`）**：點擊直接開啟完整用量儀表板！
  - `>_ CLI`：一鍵在目前專案目錄啟動 Codex CLI 終端機。
  - `⋮`（或右鍵）：切換紫／藍／綠主題強調色。

### 2. Antigravity 風格暗黑繁中用量儀表板（點擊標題列開啟）
- **4 張核心 KPI 卡片**：累計（Total）／今日（Today）／本月（Month）／年度（Year）Token 總量、請求次數與等效參考 API 費用（`USD / HK$ / NT$`）。
- **快取效率分析條**：新輸入未快取、快取讀取、總輸入含快取、輸出、推理 Token 明細與**快取讀取占比 %**。
- **GitHub 風格紫色 Token 活動熱力圖**：支援年度／近 90 天／近 30 天切換，滑鼠懸停看明細，點擊格子查看當日完整 Token 結構。
- **依模型統計 & 會話紀錄分頁**：查看各模型（如 `gpt-6-sol`、`gpt-5.4` 等）Token 占比、快取命中率與每個專案會話的上下文占用率。
- **100% 本機離線運算**：增量偏移讀取 `~/.codex/sessions` 與 `~/.codex/archived_sessions`，不回傳任何資料至第三方伺服器，也不讀取或保存你的登入憑證。

---

## 🚀 安裝與使用

### 方式一：免安裝攜帶版（Portable）
從 [Releases](https://github.com/wuzkkavin/codex-context-dashboard/releases) 下載最新 Windows x64 ZIP，解壓後直接點兩下執行 `codex-titlebar-meter.exe`。

### 方式二：一鍵正式安裝（開機自動啟動＋Windows 解除安裝入口）
解壓後**直接點兩下 `點兩下安裝.bat`**（或在終端機執行下方指令）：

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

解除安裝（點兩下 **`點兩下解除安裝.bat`**，或從 Windows「已安裝的應用程式」移除，或執行）：

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
```

---

## 🛠️ 自行編譯

需要 Windows 10/11 x64 與 Rust stable：

```powershell
cargo test
cargo build --release
```

輸出檔案位於 `target\release\codex-titlebar-meter.exe`。

---

## 🙏 上游專案致謝與授權

- 本專案基於開源專案 [configcrate/codex-titlebar-meter](https://github.com/configcrate/codex-titlebar-meter)（MIT License）延伸開發，保留並強化了原本透過本機 `codex app-server` 讀取真實額度的核心架構，並新增防閃爍雙緩衝、最大化視窗相容、台灣繁體中文語系、抗鋸齒圓環 UI、本機 JSONL 增量 Token／上下文／速度分析引擎與嵌入式用量儀表板。
- 視覺設計靈感參考社群專案 [elviscjn-cjn/antigravity-context-viewer](https://github.com/elviscjn-cjn/antigravity-context-viewer)。
- 採 [MIT License](./LICENSE) 授權；與 OpenAI 無官方隸屬關係。

---

©Copyright WUZK Studio.
