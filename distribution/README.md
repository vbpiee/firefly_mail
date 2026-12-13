# M4 离线分发

## 构建

- macOS Universal 镜像：在 macOS 安装 `x86_64-apple-darwin` 和 `aarch64-apple-darwin`，然后在 `desktop` 运行 `npm run tauri -- build --target universal-apple-darwin --bundles dmg`。
- Windows x64 安装包：在 Windows 运行 `npm run tauri -- build --target x86_64-pc-windows-msvc --bundles nsis`。在 macOS 交叉构建时，安装 MSVC Rust 目标、LLVM、NSIS 与 cargo-xwin，并追加 `--runner cargo-xwin`。NSIS 会将 WebView2 Offline Installer 放入安装包。
- 离线核验页：安装 `desktop` 及 `distribution` 的锁定依赖，运行 `node distribution/build-verify.mjs release/m4/verify.html`。
- 生成并签署校验清单：运行 `node distribution/checksums.mjs release/m4 /安全位置/publisher-private.pem FILE...`。发布目录内只放公开密钥、签名、清单与交付文件。

## 安装与校验

1. 通过独立的可信渠道核对发布公钥指纹。仅拿到同一分发目录中的公钥与签名时，来源待核验。
2. 使用 OpenSSL 3 验证清单签名：

   ```sh
   openssl pkeyutl -verify -pubin -inkey publisher.pem -rawin -in SHA256SUMS.txt -sigfile SHA256SUMS.sig
   ```

3. 在 macOS 使用 `shasum -a 256 -c SHA256SUMS.txt`。在 Windows PowerShell 用 `Get-FileHash -Algorithm SHA256` 逐项核对。任何一项不匹配时停止安装。
4. 在 Windows 运行 NSIS 安装器。在 macOS 打开 DMG，将应用拖到「应用程序」后启动。测试包的清单签名与操作系统的分发签名独立。
5. 双击 `verify.html` 可离线计算核验信息。选择对方当面出示的名片照片，或粘贴 `FFCARD://` 字符串。

## 核验词第 1 版

指纹的第 5 至 8 个字节各生成一个双字词。每个字节的高 4 位索引 `春夏秋冬晨暮晴霜星月云雪风雨山海`，低 4 位索引 `灯舟竹石茶泉松桥帆羽叶花林钟铃谷`，均从零开始。此顺序固定。
