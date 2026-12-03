<div align="center">

<img src="app/ui/assets/auler-logo.svg" width="72" height="72" alt="Auler logo" />

# Auler

**Lightweight, local-first semester timetable planner for university department offices.**

**English** | [한국어](README.ko.md)

[![Platform: Windows 11 x64](https://img.shields.io/badge/Platform-Windows%2011%20x64-0078D4?style=flat-square)](#download--install)
[![License: MIT](https://img.shields.io/badge/License-MIT-2EA44F?style=flat-square)](LICENSE)
[![Offline: Local-First](https://img.shields.io/badge/Offline-Local--First-4B5563?style=flat-square)](#why-auler)
[![Languages: EN / KO](https://img.shields.io/badge/Languages-English%20%7C%20%ED%95%9C%EA%B5%AD%EC%96%B4-6366F1?style=flat-square)](README.ko.md)

[Why Auler](#why-auler) · [Key Features](#key-features) · [Download & Install](#download--install) · [Quick Start](#quick-start) · [Optional AI](#optional-ai-assistance) · [Documentation](#documentation) · [Build from Source](#build-from-source)

</div>

<p align="center">
  <img src="docs/images/en-timetable.png" alt="Auler weekly timetable workbench showing Monday to Friday schedule grid, unassigned classes with conflict reasons, lock toggles, and candidate room alternatives" width="100%">
  <br>
  <em>Weekly timetable workbench — inspect conflicts, lock confirmed classes, run local auto-scheduling, and compare verified room alternatives side by side.</em>
</p>

---

## Why Auler

Planning a department's semester timetable usually means juggling spreadsheets, professor availability emails, shared classrooms, lab PC counts, and repeated manual edits right up to registration.

**Auler** is a desktop application built specifically for university department offices and academic coordinators:

- **Offline & No Sign-In Required** — Draft, validate, auto-schedule, and export completely offline on your PC. No cloud account, no server setup, and no mandatory login.
- **One File per Department (`.auler`)** — Courses, sections, rooms, equipment, constraints, drafts, and finalized versions live inside a single local workspace file that you control and can back up anytime.
- **Built-In Conflict Prevention & Clean Handover** — Catch overlapping instructors, seats, lab equipment shortages, breaks, and unconfirmed shared rooms before publishing. Lock read-only final versions and export print-ready PDFs, Excel workbooks, school submission CSVs, or handover JSON.
- **Fast & Lightweight Native Desktop App** — Built with Rust and [Slint](https://slint.dev) using a software renderer with no bundled browser engine (~21 MB private memory measured in release timetable view), so it runs smoothly on everyday office PCs.
- **Bilingual (English & Korean)** — Switch the interface language anytime from the top bar, and choose English or Korean when installing or exporting timetables.

---

## Key Features

### 1. Start Immediately — Local Workspace, Sample Data, or Backup

Open Auler and get straight to work without creating an account. Create a new `.auler` file for your department, reopen a saved workspace, explore a built-in fictional sample department (42 sections, 28 instructors, 12 rooms), or restore a verified `.auler-backup`.

<p align="center">
  <img src="docs/images/en-start.png" alt="Auler start screen with New workspace, Open existing workspace, Open sample department, Restore backup, and optional AI connections" width="88%">
</p>

### 2. Structured Catalogs & Safe Excel Import

Manage courses, sections, split meetings (such as `2+1` with per-meeting instructor, room type, and equipment overrides), instructors, student groups, rooms, equipment, and custom period tables directly in **Data**, or import from the standard XLSX template ([English](templates/auler-standard-v1.en.xlsx) / [Korean](templates/auler-standard-v1.ko.xlsx)).

Every import passes through **Review values**, displaying exact workbook coordinates (`file · sheet · row · cell`) next to the converted values. Only selected valid rows are applied, and existing workspace records absent from the spreadsheet are never silently removed.

<p align="center">
  <img src="docs/images/en-import-review.png" alt="Auler Excel import review screen comparing original workbook cells on the right with converted draft rows on the left" width="88%">
</p>

### 3. Constraints, Local Auto-Scheduling & Interactive Workbench

- **Hard, Soft & Pending Constraints** — Separate non-negotiable **Hard constraints** from weighted **Soft constraints** (`1–10`), and hold vague requests as **Pending confirmation** until verified. Record per-semester external schedule check dates for shared classrooms.
- **Manual & Keyboard Editing** — Drag cards onto the weekly grid or navigate with `Tab` to place meetings. The **Details** panel immediately explains seat counts, equipment availability, hard-constraint checks, and ranked **Alternatives**.
- **Lock & Auto-Schedule** — Lock already-confirmed placements, then run **Auto schedule** or **Reschedule** locally on your PC. Review the move summary, remaining unassigned meetings, and preserved locks before clicking **Apply to draft**.

### 4. Finalization, Multi-Format Export & Account-Protected Backups

- **Read-Only Finalized Versions** — Run **Validate & finalize** to resolve hard conflicts and acknowledge any preference warnings before locking a finalized version. Need a late change? Open a **correction draft** without overwriting history.
- **Flexible Outputs (`Export & Handover`)**:
  - **A4 PDF** — Print-ready weekly grids or lists (landscape/portrait, Korean or English) with built-in page preview.
  - **Excel (`.xlsx`)** — Clean timetable workbooks by year, instructor, room, or all sections.
  - **School Submission CSV** — Customizable column order, day/period codes, headers, and UTF-8 or CP949 encoding via a JSON profile ([guide](docs/school-submission.md)).
  - **Handover JSON** — Share the finalized timetable, catalog data, and approved constraints with the next coordinator while automatically excluding private notes, raw request memos, and tokens.
- **Verified Backup & Restore** — Save a full `.auler-backup` restricted to your Windows account. Restoring always writes to a new `.auler` path and checks database integrity and record counts before opening.

---

## Download & Install

### System Requirements

- **OS:** Windows 11 (64-bit / x64)
- **Permissions:** Installs for the current Windows user — **no administrator privileges required**
- **Network:** Works completely offline after download (internet is only needed if you opt in to ChatGPT)

### Install on Windows 11

1. Download the Windows installer `auler_<version>_x64-setup.exe` (for example, `auler_0.4.6_x64-setup.exe`) and its matching `.sha256` file from **[GitHub Releases](https://github.com/Lehwon/Auler/releases)**.
2. *(Recommended)* Verify the download checksum in PowerShell from your download folder:

   ```powershell
   Get-FileHash .\auler_*_x64-setup.exe -Algorithm SHA256
   ```

   Compare the output hash and filename against the `.sha256` file (letter case does not matter).

   > **Note:** Pre-release installers are unsigned, so Windows may show a publisher confirmation prompt when opening the installer.

3. Run the installer, select **English** or **Korean**, and complete setup.
4. Launch **Auler** from the Start menu.

The installer places `auler.exe`, the optional `auler-mcp.exe` bridge, documentation (`GUIDE.md`, `INSTALL.md`, `MCP.md`), and ready-to-use Excel/CSV templates in `%LOCALAPPDATA%\Auler\` (with templates under `%LOCALAPPDATA%\Auler\templates`).

- **Updating:** Save your work, close Auler, and run the newer installer. Reopen your `.auler` file afterward.
- **Uninstalling:** Go to Windows **Settings → Apps → Installed apps → Auler → Uninstall**. Your saved `.auler` workspaces and `.auler-backup` files remain safely on disk.

See the [Installation Guide](docs/install.md#english) for full details and installer build instructions.

---

## Quick Start

Follow these five steps to build and export a semester timetable:

1. **Create or open a department workspace**
   Launch **Auler** and choose **Start without AI** (you can connect AI later if needed). Click **Open sample department** to explore a fictional Computer Science term right away, or choose **New workspace** to set your department name, academic year/term, teaching days, daily period grid, and `.auler` file location.
2. **Prepare your catalog data**
   Go to **Data → Import → Save standard template** (or copy `auler-standard-v1.en.xlsx` from `%LOCALAPPDATA%\Auler\templates`), fill in courses, sections, instructors, rooms, and equipment, and open the file with **Choose XLSX file**. Check every row in **Review values** and click **Apply selected**. *(Tip: enter section codes like `01` as text in Excel to preserve leading zeros.)*
3. **Register required & preferred conditions**
   Open **Constraints** to add instructor, room, section, or student-group time restrictions as **Hard** or **Soft** constraints, confirm any **Pending** requests, and record external schedule check dates for shared rooms under **Data → Rooms & equipment**.
4. **Auto-schedule & fine-tune on the timetable**
   Switch to **Timetable**. Turn on **Lock** for classes whose time and room are fixed, click **Auto schedule** (or **Reschedule**), inspect the proposed changes, and click **Apply to draft**. Fine-tune individual meetings by dragging cards or selecting a slot in **Details** using the verified **Alternatives** list.
5. **Validate, finalize & export**
   Review any imported or AI-proposed drafts in **Review**, then click **Validate & finalize** to resolve required checks and create a read-only finalized version. Open **Export & Handover** to generate A4 PDFs, Excel files, school submission CSVs, or handover JSON—and save a `.auler-backup` under **Export & Handover → Backup & Restore**.

For a complete walkthrough, see the [User Guide](docs/user-guide.md#english).

---

## Optional AI Assistance

AI in Auler is **strictly optional** and designed around one rule: **AI proposes, a person approves, and the local scheduling engine validates.** External AI services can never directly modify or finalize a timetable.

<p align="center">
  <img src="docs/images/en-ai-preview.png" alt="Auler Confirm data to send screen showing cell range selection, column include and alias checkboxes, and local versus sent values preview" width="88%">
  <br>
  <em>Pre-send privacy confirmation — inspect exact cells, exclude sensitive columns, replace names with aliases, and view the raw JSON before anything leaves your PC.</em>
</p>

- **Built-In ChatGPT (`Settings → AI connections`)**
  Connect your own ChatGPT account to convert messy spreadsheets into review drafts, draft constraints from professor memos, explain placement conflicts, compare locally verified alternatives, or draft timetable notices and handover memos. Before sending workspace data, Auler opens **Confirm data to send** so you can narrow the cell range, exclude columns, replace identifying names with aliases (`Auler alias 1`, ...), automatically skip formulas/errors, and inspect the JSON payload. Credentials are stored in Windows Credential Manager, and workspace AI history can be turned off and cleared anytime.
- **External AI Agents via Local MCP (`auler-mcp.exe`)**
  Advanced users can connect local MCP clients such as **Claude Code** or **Codex** under the same Windows account via **Settings → AI connections → Open MCP settings**. You choose the exact semester and allowed categories (read reference data, validate converted input, submit review drafts). Every submission arrives in the **Review** inbox for manual approval. See the [MCP Setup Guide](docs/mcp.md#english).

---

## Documentation

| Document | Description |
|---|---|
| [한국어 README](README.ko.md) | Korean overview, installation, and quick start |
| [User Guide](docs/user-guide.md#english) | End-to-end semester workflow for department staff (EN / KO) |
| [Installation Guide](docs/install.md#english) | Windows 11 installation, SHA-256 verification, updates & packaging (EN / KO) |
| [School Submission CSV](docs/school-submission.md) | Configuring custom columns, day/period codes, and UTF-8 / CP949 CSV profiles |
| [MCP Setup Guide](docs/mcp.md#english) | Connecting Claude Code or Codex to a local workspace (EN / KO) |
| [Common Input Spec v1](docs/input-spec-v1.md) | `auler.input.v1` JSON schema & standard XLSX v1 format specification (KO) |
| [Contributing](CONTRIBUTING.md) | Development environment, test suite, and contribution workflow (EN / KO) |
| [Third-Party Licenses](THIRD-PARTY.md) | Complete list of open-source components and license notices |

---

## Build from Source

**Prerequisites:** Windows 11 x64, Rust stable (pinned in `rust-toolchain.toml`), and Visual Studio Build Tools (C++ workload + Windows SDK).

```powershell
# Run the desktop app (debug)
cargo run --locked -p auler

# Build release binaries (GUI + local MCP bridge)
cargo build --release --locked -p auler -p auler-mcp

# Run the CLI validator & auto-scheduler on the fictional 42-section sample
cargo run --release -p auler-cli -- samples/reference.json

# Run unit, UI snapshot, and translation tests
cargo test --workspace --locked
```

To build the Windows NSIS installer (`target/windows-installer/auler_<version>_x64-setup.exe` + `.sha256`):

```powershell
cargo install cargo-packager --version 0.11.8 --locked --root target/tools/cargo-packager
./tools/package-windows.ps1
```

**Repository layout:** `app/` (Slint desktop UI), `crates/auler-domain` (domain model & input validation), `crates/auler-store` (SQLite `.auler` workspace, drafts & final versions), `crates/auler-io` (XLSX import and PDF/XLSX/CSV/JSON export), `crates/auler-engine` (constraint checking & local solver), `crates/auler-mcp` (local MCP bridge), `crates/auler-cli` (command-line solver), `crates/auler-samples` (sample & template generator), `templates/`, and `samples/`.

See [CONTRIBUTING.md](CONTRIBUTING.md) for code style, fixture regeneration, and testing details.

---

## License

- **Author:** [Lehwon](https://github.com/Lehwon)
- **License:** [MIT License](LICENSE)
- **Built with:** Rust, [Slint](https://slint.dev) (used under the Slint Royalty-free License 2.0, attributed on the app's **About** page), and Win32 API bindings ([windows-sys](https://github.com/microsoft/windows-rs)).
- **Third-Party Notices:** See [THIRD-PARTY.md](THIRD-PARTY.md) (also available inside Auler under **About**).
