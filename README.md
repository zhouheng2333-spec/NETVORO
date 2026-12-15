# NETVORO 网络测试工具

面向 Windows 桌面端与 Android 手机端的网络诊断工具，基于 Tauri 2 + React 19 + Rust 构建。前端资源在生产构建中内嵌进可执行文件，不依赖本地 HTTP 端口或远程网页。

## 功能

- **总览**：网卡、IP/网关/DNS、Wi-Fi 信号强度（dBm）实时状态。
- **断网诊断**：自动分层排查（网卡 → 网关 → DNS → 外网连通性 → 代理），给出结论与修复建议。
- **工具箱**：Ping、Tracert、ARP、Netstat 等常用命令，统一编码与超时处理。
- **测速**：下载 / 上传 / 延迟综合测速，支持优选节点。
- **连接分析 / NAT 检测**：查看连接状态与 NAT 类型。
- **链路实测**：两台设备在同一网段下通过 6 位连接码互相发现，测量真实上下行带宽与 RTT。
- **Wi-Fi 热力图**：导入户型图 → 两点标定比例 → 走动采点（SSID / BSSID / RSSI）→ IDW 插值热力覆盖；可联动链路实测把每个点位的上传/下载带宽叠加到图上，支持导出 PNG。工程自动保存到应用数据目录。

## 目录结构

```
src/                 React 前端（views / components / lib / styles）
src-tauri/           Rust 后端（Tauri 命令、网络探测、平台适配）
src-tauri/gen/android/  Tauri 生成的 Android 工程（Kotlin 桥接在 NetVoroNetwork.kt）
public/              静态资源（应用图标）
```

## 环境要求

- Node.js 20+、npm
- Rust 1.77+ 与 Cargo
- Windows 10/11 x64（Windows 7/8.1 因 WebView2 已停止支持而无法运行；XP/Vista 不支持）
- Android 构建另需 JDK 17、Android SDK（API 36）与 NDK

## 开发与构建

```bash
npm install
npm run app:dev          # 桌面端开发模式
npm run build            # 仅构建前端（tsc + vite）
npm run app:build        # 构建 Windows 安装包与可执行文件

cargo test --manifest-path src-tauri/Cargo.toml --lib   # Rust 单元测试
```

Android（需配置好 `JAVA_HOME`、`ANDROID_HOME`、`NDK_HOME`）：

```bash
npm run android:build    # 构建 aarch64 APK
```

## 使用说明与免责声明

- 本项目为个人/社区开源工具，**不是**任何第三方服务的官方客户端。测速与连通性检测会向公开测速节点、公共 DNS 及常见网站发起网络请求，相关服务由其各自运营方提供并受其条款约束；请勿用于高频滥用或压力测试。
- 链路实测与热力图仅在用户主动操作时于本地/局域网内通信，工程数据保存在本机应用数据目录，不上传云端。
- 热力图插值结果仅用于辅助判断 Wi-Fi 覆盖趋势，不代表墙体衰减建模或专业勘测结论。
- 本软件按“现状”提供，不附带任何明示或暗示的担保。

## 商标与第三方声明

- “NETVORO”仅作为本项目名称使用，与任何其他同名产品或服务无关。
- 第三方依赖的许可信息见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 许可证

本项目代码以 [MIT License](LICENSE) 开源。
