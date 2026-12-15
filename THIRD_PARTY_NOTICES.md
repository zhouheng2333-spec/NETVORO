# Third-Party Notices

NETVORO 自身代码以 MIT License 发布（见 `LICENSE`）。本项目在构建与运行时分发或依赖以下第三方组件，其版权归各自作者所有，并按其各自许可证使用。完整的依赖树与许可证文本可通过 `package-lock.json`、`src-tauri/Cargo.lock` 以及 `cargo metadata` / `node_modules/<pkg>/LICENSE*` 获取。

## 前端依赖（npm）

| 包 | 许可证 |
|----|--------|
| react | MIT |
| react-dom | MIT |
| @tauri-apps/api | Apache-2.0 OR MIT |
| vite | MIT |
| typescript | Apache-2.0 |
| @vitejs/plugin-react | MIT |
| oxlint | MIT |
| @tauri-apps/cli | Apache-2.0 OR MIT |

## Rust 依赖（Cargo.lock）

直接依赖：

| crate | 许可证 |
|-------|--------|
| tauri (2.x) | Apache-2.0 OR MIT |
| serde / serde_json | MIT OR Apache-2.0 |
| tokio | MIT |
| rand | MIT OR Apache-2.0 |
| reqwest | MIT OR Apache-2.0 |
| futures-util | MIT OR Apache-2.0 |
| aes | MIT OR Apache-2.0 |
| cbc | MIT OR Apache-2.0 |
| base64 | MIT OR Apache-2.0 |
| windows-sys | MIT OR Apache-2.0 |
| jni | MIT OR Apache-2.0 |
| ndk-context | MIT OR Apache-2.0 |

完整依赖约 456 个 crate，全部为宽松许可证（MIT、Apache-2.0、BSD、ISC、Zlib、Unicode-3.0、Unlicense、CC0 等）或 MPL-2.0，**不包含 GPL/AGPL/LGPL**。

采用 **MPL-2.0**（文件级弱 copyleft，均为未修改的传递依赖）的 crate：

- `cssparser`
- `cssparser-macros`
- `dtoa-short`
- `option-ext`
- `selectors`

## 平台运行时

- Windows 端界面由系统 Microsoft Edge WebView2 Runtime 渲染；运行时由系统或 NSIS 引导程序安装，未随本项目可执行文件再分发，受 Microsoft 软件许可约束。
- Android 端界面由系统 WebView 渲染；构建使用 Android SDK 与 Kotlin 标准库（Apache-2.0），未在仓库中再分发。

## 素材

- 应用图标（`public/app-icon.png` 及由它生成的 `src-tauri/icons/`、Android mipmap）为本项目自绘素材，随项目以 MIT License 发布。
- 界面图标为代码内联 SVG；界面字体使用系统字体，未内嵌第三方字体文件。
