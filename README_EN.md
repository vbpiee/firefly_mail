# Firefly Mail · 萤火之光 (`v1.0.1`)

> **Languages & Guides**: [中文 README](README.md) · **English README** · [用户使用手册（中文）](USER_GUIDE.md)

**Firefly Mail (萤火之光)** is a completely offline, serverless, distributed **USB-relay community messaging desktop application**. For the latest system design, see the [v4.0 Architecture Document (ZH)](firefly_mail_architecture_v4.md) (archived baselines: [v3.2 Architecture Document](firefly_mail_architecture_v3.2.md) and [v3.1 Change Notes](firefly_mail_v3.1_changes.md); wire protocol `ffusb/3.1 · v=31`). It is built for personal learning, offline communication research, and extreme network-outage testing.

> Imagine a world where both the internet and radio communications have completely vanished, and people rely on USB drives passed hand-to-hand to exchange messages, post calls for help, and share updates—so family and friends separated by distance can still see one another. Let every volunteer node shine like a firefly in the dark, bringing a safe, dependable glimmer of connection. May Firefly Mail stay by your side—hope endures!

---

## Core Features

1. **End-to-End Hybrid Envelope Encryption (RFC 9180 HPKE + ChaCha20-Poly1305 + Ed25519)**
   - **Encrypted Direct Mail** (`DIRECT`, up to `20 MiB`) encrypts a **single shared payload** with a one-time symmetric Content Encryption Key (`CEK`) using `ChaCha20-Poly1305` (random 96-bit nonce), then wraps an 80-byte HPKE key envelope per recipient so multi-recipient messages do not multiply USB storage usage. The local SQLite vault uses `XChaCha20-Poly1305` with random 192-bit nonces.
   - **Public Mail** (`PUBLIC`, up to `2 MiB`) is routed to a dedicated **Public Square** (`公共广场`) readable and relayable by every node, separated into its own compose button to prevent accidental public posting.
2. **Two-Generation Atomic Commits, Tiered Capacity Budgeting, Anti-Starvation Round-Robin Dispatch & Anti-Sybil Admission (`ffusb/3.1`)**
   - USB synchronization uses `.staging/` → `gen_XXXXXX/` + `COMMIT.json` two-generation atomic commits. Sync runs asynchronously without freezing the UI, displays live progress, and reports exact **"Sent X, Received Y"** counts upon completion.
   - **Tiered Snapshot Caps & Anti-Starvation Round-Robin**: **Firefly USB** (`FIREFLY_NODE`) hard cap is `512 MiB` (default `256 MiB`); **Backbone USB** (`CORE_NODE`) hard cap and default cap are raised to **`2 GiB`** (switching a machine to **Backbone Node** displays a mandatory warning requiring at least **8 GB RAM**). When pending mail exceeds a drive's budget, lower-priority items are evicted safely and downgraded to `EVIDENCE` so delivery proofs remain intact. Backbone USBs also run **anti-starvation round-robin dispatch** (`core_dispatch_history`), ensuring multiple drives or repeated trips eventually carry every queued message even before receipts return, and automatically re-dispatching if one drive is lost in transit.
   - Strictly distinguishes **Owner Drives** (`归属盘`) from **Guest Drives** (`访客盘`); **never signs delivery receipts while locked**; quarantines individual poison messages as `UNDECRYPTABLE` / `SIGN_FAILED`; supports **same-machine multi-account signed delegation** for sharing a Firefly USB; and validates filesystems when initializing a **Backbone USB**, automatically rejecting **NTFS** and recommending **exFAT**.
3. **Multi-Account Local Isolation, Login Password Change & Terms Confirmation**
   - Shared computers isolate each local account's inbox, sent mail, drafts, read state, and personal contacts under separate encrypted vaults. Users can **change their login password** directly in Preferences (verifying the current password and new password strength, then atomically re-wrapping the master key without re-encrypting historical messages).
   - Account registration requires reading and checking agreement to the **Terms of Use & Disclaimer** (`使用协议与免责声明`), and the sidebar footer provides quick access to both **About** and **Terms & Disclaimer**.
   - Recommends **18-word Chinese paper mnemonics (128-bit seed with checksum)** as the primary identity backup; `.ffkey` encrypted backups enforce **≥ 12-character passphrases** wrapped with **Argon2id (64 MiB)**.
4. **Three-Way Offline Identity Verification (Anti-Misclick Flow)**
   - The Contact detail view lays out **Offline Identity Card** (with full-width left-aligned `FFCARD://` string and action buttons underneath the QR card) → **Personal Remarks** → **Offline Verification**.
   - Supports three independent confirmation paths: comparing a returned QR code photo, verifying a **20-character 100-bit VRF Confirmation Code** computed on a phone via the offline [verify.html](distribution/verify.html) page, or unlocking the **Short Code** + **4 Verification Words** in a large two-row in-person checklist—with persistent verification audit history.
5. **Transport Expiry & Future-Timestamp Protection**
   - Both composer and protocol enforce a maximum delivery TTL of **`14 days`** (`3 / 7 / 14` days + 12-hour grace window) and reject headers timestamped more than `+24 hours` into the future. Once all recipients sign receipts, relay ciphertexts are purged immediately while personal archives are retained permanently.
6. **Unified Media Preview & Local Recording**
   - Mail reader and composer support image zoom/pan/fullscreen, audio playback, video modal fullscreen, plain-text expansion, live remaining `MiB` capacity gauge, and camera/microphone selection with live audio level metering.

---

## Canonical Terminology (Glossary)

For contributors and developers, the table below maps the canonical Chinese UI terms, English equivalents, and wire-level protocol identifiers (wire enum literals are frozen for backwards compatibility):

| English Term | Canonical Chinese UI Term | Protocol Enum / Identifier | Meaning & Scope |
|---|---|---|---|
| **Backbone Node** | **骨干节点** | `node_role = "CORE_NODE"` | Community relay computer (requires ≥ 8 GB RAM); accepts and relays all unconfirmed mail across the network and can initialize/authorize Backbone USBs |
| **Firefly Node** | **萤火节点** | `node_role = "FIREFLY_NODE"` | Home/personal computer; handles only direct mail for locally bound/active identities plus public mail |
| **Backbone USB** | **骨干 U 盘** | `usb_type = "CORE_NODE"` | Full-relay transit drive between Backbone Nodes (up to `2 GiB`/snapshot; requires explicit admin authorization; NTFS blocked, exFAT recommended) |
| **Firefly USB** | **萤火 U 盘** | `usb_type = "FIREFLY_NODE"` | Regular relay drive carrying an explicit bound identity list (up to `512 MiB`/snapshot; supports owner account and same-machine signed delegation) |
| **Short Code** | **短码** | `FH-XXXX-XXXX` | Human-readable short ID derived from the first 32 bits of `pk_fp` |
| **Verification Words** | **核验词** | 4 two-character Chinese words | Derived from the next 32 bits of `pk_fp`; paired with the Short Code for 64-bit verbal in-person verification |
| **VRF Confirmation Code** | **VRF 确认码** | `VRF-XXXX-...` (20 chars) | 100-bit Crockford Base32 offline confirmation code derived from `SHA-256("FF_VERIFY31\0" \|\| pk_fp)` |
| **Encrypted Direct Mail** | **加密私信** | `recipient_type = "DIRECT"` | End-to-end HPKE-encrypted message for explicit recipients (up to `20 MiB` encoded) |
| **Public Mail** | **公共邮件** | `recipient_type = "PUBLIC"` | Cleartext broadcast locked to `"Public"` (up to `2 MiB` encoded) |
| **Public Square** | **公共广场** | UI public mailbox section | Sidebar folder displaying all unexpired Public Mail on the node |

---

## USB Filesystem Compatibility

| Filesystem | Windows | Linux | macOS | Recommended Usage |
|---|---|---|---|---|
| **exFAT** (**Recommended**) | Native R/W | Native R/W (modern kernel / `exfatprogs`) | Native R/W | **Preferred for both Firefly USB & Backbone USB**; driverless cross-platform support for 32 GB–128 GB+ drives |
| **FAT32** | Native R/W | Native R/W | Native R/W | Suitable for small ≤ 32 GB Firefly USBs (`ffusb/3.1` max single file is 128 MiB, well below FAT32's 4 GiB limit) |
| **NTFS** | Native R/W | Partial (dirty bit after unsafe eject forces read-only) | ❌ **Read-only natively; cannot write** | **Blocked for Backbone USB** (rejected at initialization with prompt to format as exFAT); only usable on Firefly USBs in Windows-only closed setups |

---

## Repository Structure

```text
├── LICENSE               # PolyForm Noncommercial License 1.0.0 (free non-commercial use only)
├── README.md             # Chinese README
├── README_EN.md          # English README (this document)
├── USER_GUIDE.md         # Concise Chinese end-user manual
├── src/                  # Rust core library: protocol.rs, media.rs (two-gen USB), node.rs / policy.rs / desktop.rs
├── examples/             # GUI acceptance fixture (m3_fixture.rs) & 4-node 16-day multi-hop/disaster/round-robin regression (four_node_regression.rs)
├── desktop/              # Tauri v2 + React 18 / TypeScript desktop app (macOS / Windows / Linux source build)
├── distribution/         # Offline mobile verifier (verify.html) & Ed25519 manifest signing tool (checksums.mjs)
├── test_vectors/         # Cross-platform cryptographic interoperability test vectors
├── validation/           # Unit test records, real WKWebView GUI acceptance logs, regression logs & reports
└── release/              # Offline release installers & signed checksum output directory (gitignored)
```

---

## Building, Linux Source Compilation & Testing

### Core Tests & Frontend Build

```sh
# 1. Run Rust core cryptography, storage isolation, round-robin dispatch & media tests
cargo test --locked --release

# 2. Run 4-node, 4-USB multi-hop delivery, lost-drive recovery & backbone round-robin regression
cargo run --example four_node_regression --locked --release

# 3. Run desktop backend tests and build the frontend bundle
cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked --release
npm --prefix desktop run build
```

### Building the Desktop Client from Source on Linux

Linux builds share the exact same `firefly.sqlite` database format and `ffusb/3.1` USB snapshot format as macOS and Windows clients for 100% cross-platform interoperability.

1. **Install system build and runtime dependencies**:
   - **Debian / Ubuntu**:
     ```sh
     sudo apt update
     sudo apt install -y build-essential curl wget file pkg-config libssl-dev \
       libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
       zenity
     ```
   - **Fedora / RHEL**:
     ```sh
     sudo dnf install -y gcc gcc-c++ pkgconfig openssl-devel \
       webkit2gtk4.1-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel \
       zenity
     ```
   - *Note*: The native folder picker invokes `zenity` (GNOME/general) or `kdialog` (KDE). In minimal environments without either dialog tool, click **"Manual path input…"** (`手动输入路径…`) on the USB Sync screen to enter the mount directory directly.
2. **Install toolchains and build**:
   - Install Rust (`rustup` 1.80+) and Node.js (20+ / npm):
     ```sh
     npm --prefix desktop ci
     npm --prefix desktop run tauri -- build
     ```
   - Compiled binaries and bundles (`.deb` / `.rpm` / `.AppImage`) are emitted under `desktop/src-tauri/target/release/bundle/`. Local data is stored at `~/.local/share/org.fireflymail.desktop/firefly.sqlite`.

For full verification results and offline release verification steps, see [validation/M4-rc1.5.md](validation/M4-rc1.5.md), the [v4.0 Architecture Document](firefly_mail_architecture_v4.md), and the `INSTALL.md` bundled inside each release package.

---

## Open-Source License & Disclaimer

- **License**: This repository and its release artifacts are licensed under the [**PolyForm Noncommercial License 1.0.0**](LICENSE) (`PolyForm-Noncommercial-1.0.0`). Anyone may freely use, study, modify, compile, and distribute this software for personal learning, research, testing, and non-profit purposes. **All commercial use, commercial integration, or paid distribution is strictly prohibited** without separate permission from the maintainer.
- **Disclaimer**: This software is provided solely for development learning, offline communication research, and network testing. Its cryptographic design and engineering implementation have **not** undergone an independent third-party security audit and are provided **"AS IS"** without warranty of any kind. Users bear sole responsibility for the confidentiality, integrity, and legal compliance of any information they transmit or store; the developer assumes no liability for any direct or indirect consequences.

---

## Security Model & Boundaries

- **Plaintext Routing Metadata**: Backbone Nodes and intermediate USB drives can observe envelope headers—including sender/recipient public key fingerprints, timestamps, message sizes, delivery receipts, and unsigned nicknames. Firefly Mail protects **message body and attachment confidentiality**, not traffic-analysis or social-graph anonymity.
- **Offline Brute-Force Resistance of Local Storage**: `firefly.sqlite` wraps each account's master key with Argon2id (64 MiB). UI login rate-limiting cannot stop offline brute-forcing if an attacker obtains the database file directly—use a **≥ 12-character high-entropy password** and enable full-disk encryption on your OS.
- **Identity Verification Rule**: Sender nicknames in headers are unauthenticated. Always trust your **local contact alias, Short Code, and three-way offline verification status** rather than display names alone.
