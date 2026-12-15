<p align="center">
  <img src="public/app-icon.png" width="96" alt="NETVORO logo" />
</p>

<h1 align="center">NETVORO 网络诊断 + Wi-Fi 热力图工具</h1>

<p align="center">
  <strong>跨平台网络诊断工具箱 —— 一套代码同时覆盖 Windows 桌面端与 Android 手机端</strong><br/>
  测速 · 断网诊断 · DNS 优选 · 局域网扫描 · NAT 检测 · 链路实测 · Wi-Fi 热力图 · 工具箱
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2ea44f.svg" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64%20%7C%20Android%207%2B-0e7490.svg" alt="Platforms" />
  <img src="https://img.shields.io/badge/Tauri-2-7c3aed.svg" alt="Tauri 2" />
  <img src="https://img.shields.io/badge/React-19-0891b2.svg" alt="React 19" />
  <img src="https://img.shields.io/badge/Rust-1.77%2B-b7410e.svg" alt="Rust" />
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong>
</p>

<p align="center">
  <a href="#下载与安装">下载</a> ·
  <a href="#功能概览">功能</a> ·
  <a href="#界面截图">截图</a> ·
  <a href="#架构与原理">原理</a> ·
  <a href="#快速开始">开发</a>
</p>

---

**NETVORO** 是一款基于 **Tauri 2 + React 19 + Rust** 的开源网络诊断工具：把日常排障最常用的 ping / tracert / nslookup / telnet / arp / route / netstat 等能力整合成一套现代界面，并加入两台设备互测真实带宽的「链路实测」与户型图级别的「Wi-Fi 热力图」。前端资源在生产构建中内嵌进可执行文件，通过 Tauri 自定义协议加载，**不依赖本地 HTTP 端口或远程网页**。

> [!NOTE]
> 本项目为个人/社区开源工具，**不是**任何第三方服务的官方客户端。测速与连通性检测会访问公开测速节点、公共 DNS 与常见站点，请勿高频滥用。

## 下载与安装

前往 [Releases](https://github.com/zhouheng2333-spec/NETVORO/releases) 下载最新版本（当前 `v0.1.1`）：

| 产物 | 文件 | 适用环境 |
|------|------|----------|
| Windows 便携版 | [`NETVORO.exe`](https://github.com/zhouheng2333-spec/NETVORO/releases/download/v0.1.1/NETVORO.exe) | 免安装，双击运行；Windows 10/11 x64，需系统 WebView2 |
| Windows 安装包 | [`NETVORO-Windows-x64-setup.exe`](https://github.com/zhouheng2333-spec/NETVORO/releases/download/v0.1.1/NETVORO-Windows-x64-setup.exe) | NSIS 安装包，缺失 WebView2 时自动引导安装 |
| Android 版 | [`NETVORO-Android-arm64.apk`](https://github.com/zhouheng2333-spec/NETVORO/releases/download/v0.1.1/NETVORO-Android-arm64.apk) | Android 7.0+，arm64-v8a；调试证书签名，适合侧载测试 |

**系统兼容性**

| 系统 | 支持 | 说明 |
|------|:----:|------|
| Windows 10 / 11（64 位） | ✅ | UI 由系统 Microsoft Edge WebView2 渲染 |
| Windows 7 SP1 / 8.1 | ❌ | 微软已停止 WebView2 对该组合的支持，运行时无法更新 |
| Windows Vista / XP、32 位 Windows | ❌ | 无 WebView2，且当前仅提供 x64 构建 |
| Android 7.0+（arm64-v8a） | ✅ | 运行时权限：定位 / 附近 Wi-Fi 设备（用于读取 SSID 与 RSSI） |

## 功能概览

**桌面端与手机端共有**

- **网络测速**：下载 / 上传 / 延迟与抖动 / 归属地；按延迟自动优选节点，实时吞吐曲线与峰值、平均统计；延迟按 TCP 握手到节点测量。
- **连通性**：分组探测国内外常用站点与服务（百度、腾讯、淘宝、哔哩哔哩、GitHub、Cloudflare、Google 等），给出每组可达数、平均延迟与评级（优 / 良 / 一般 / 较差）。
- **NAT 检测**：按 RFC 5780 分别测量映射行为（Test I/II/III，用 `OTHER-ADDRESS` 备用地址）与过滤行为（CHANGE-REQUEST），再组合判定 NAT 类型（全锥形 / 地址受限 / 端口受限 / 对称 / 阻断），给出映射一致性、置信度、CGNAT 判断与可执行建议。
- **链路实测**：两台设备在同一局域网通过 6 位连接码互相发现（UDP 广播），用自有协议 `netvoro-tcp/2` 互测真实上传 / 下载带宽、RTT 与抖动，可取消、可改端口，支持高级模式直接填 IP + 端口。
- **Wi-Fi 热力图**：导入户型图 → 两点标定比例 → 走动采点（SSID / BSSID / RSSI dBm）→ IDW 插值热力覆盖；可联动链路实测为每个点位记录真实上下行带宽，点位旁直接标注上下行数值；工程自动保存；导出原始分辨率 PNG（Windows 保存至 `图片\NETVORO`，Android 保存至相册 `Pictures/NETVORO`）。
- **设置**：界面语言（跟随系统 / 简体中文 / English，默认跟随系统）、界面主题（深色 / 钢琴白）、刷新频率、测速上下行时长、DNS 候选与测试轮数。

**仅 Windows 桌面端**

- **网络总览**：网卡、IPv4 / 掩码 / 网关 / DNS、协商速率、Wi-Fi 信号（dBm）、承载流量与链路变化事件，每秒采样。
- **断网诊断**：12 层自动体检（物理链路 → 回环 → IP → DHCP → 网关 → 默认路由 → ARP → DNS 配置 → DNS 解析 → 上游连通 → 路由跟踪 → 异常连接），输出根因、证据链与一键修复建议。
- **DNS 优选**：对多个公共 DNS 并行多轮基准测试，按延迟 / 抖动 / 丢包加权评分排序，一键写入系统 DNS 并回读校验，可恢复修改前配置、刷新 DNS 缓存。
- **局域网扫描**：枚举同网段存活主机（IP、MAC、厂商、主机名、RTT、网关 / 本机标记），推测 AP 客户端隔离；大网段自动裁剪扫描范围。
- **工具箱**：持续长 Ping（带实时样本流）、路由跟踪、端口检测、DNS 查询、ARP 表与冲突检测 / 清缓存、路由表、网络连接（netstat）按状态 / 端口过滤与结束进程、刷新 DNS 缓存。
- **管理员能力**：写入 / 恢复系统 DNS、IP 续租、清空 ARP 缓存，普通权限时给出提权引导。

> 手机端只保留在移动网络上真实可用的页面：**测速、连通性、NAT 检测、链路实测、Wi-Fi 热力图、设置**。无法获取的数据（如 ICMP、MAC、反向 DNS）会留空或降级为 TCP 探测，不伪造结果。
>
> 界面支持简体中文 / English 双语（默认跟随系统语言），以及深色 / 钢琴白两套主题，可在设置页即时切换。

## 界面截图

> 以下截图由与生产构建一致的前端界面渲染，数据为演示数据。

### 桌面端

**网络总览** — 有线与无线网卡状态、IP / 网关 / DNS、Wi-Fi 信号与链路变化

![网络总览](docs/screenshots/01-overview.png)

**断网诊断** — 一键分层体检，给出根因、证据与修复建议

![断网诊断](docs/screenshots/02-diagnose.png)

| 连通性检测 | DNS 优选 |
|:---:|:---:|
| ![连通性](docs/screenshots/03-connectivity.png) | ![DNS 优选](docs/screenshots/04-dns.png) |

| 局域网扫描 | NAT 检测 |
|:---:|:---:|
| ![局域网扫描](docs/screenshots/05-lan.png) | ![NAT 检测](docs/screenshots/06-nat.png) |

**网络测速** — 实时吞吐曲线、节点优选与归属地

![网络测速](docs/screenshots/07-speed.png)

**链路实测** — 本机服务端显示 6 位连接码；对端输入连接码即可互测

| 服务端（显示连接码） | 实测结果 |
|:---:|:---:|
| ![链路实测服务端](docs/screenshots/08-linktest-server.png) | ![链路实测结果](docs/screenshots/09-linktest-result.png) |

**Wi-Fi 热力图** — 同一户型图可切换信号强度 / 上传 / 下载带宽图层

| 信号强度图层 | 下载带宽图层 |
|:---:|:---:|
| ![热力图信号强度](docs/screenshots/10-heatmap-rssi.png) | ![热力图下载带宽](docs/screenshots/11-heatmap-bandwidth.png) |

**工具箱** — 持续长 Ping 与 netstat 连接查看（支持按状态过滤、按 PID 结束进程）

| 持续长 Ping | 网络连接（netstat） |
|:---:|:---:|
| ![持续长 Ping](docs/screenshots/12-toolbox-ping.png) | ![netstat](docs/screenshots/13-toolbox-netstat.png) |

**设置** — 外观与语言（语言、深色 / 钢琴白主题）、刷新频率、测速时长与 DNS 候选

![设置](docs/screenshots/14-settings.png)

### 手机端（Android）

<p align="center">
  <img src="docs/screenshots/15-mobile-speed.png" width="300" alt="手机端网络测速" />
  &nbsp;&nbsp;&nbsp;
  <img src="docs/screenshots/16-mobile-heatmap.png" width="300" alt="手机端 Wi-Fi 热力图" />
</p>

## 架构与原理

![NETVORO 系统架构](docs/diagrams/architecture.svg)

**分层说明**

- **前端**（`src/`）：React 19 + TypeScript，按页面拆分 `views/`，通过 `lib/ipc.ts` 统一封装所有 Tauri 命令与事件；桌面端为侧栏 + 自绘标题栏，手机端为底部导航，共享同一套组件与样式。
- **IPC 桥**：`src-tauri/src/lib.rs` 在桌面 / 移动两个分支注册 Tauri 命令；耗时任务通过事件（`link://status`、`diagnose://progress`、`speed://progress`、`linktest://progress` 等）流式回传进度，并支持取消标记。
- **Rust 后端**（`src-tauri/src/`）：`commands.rs` 作为命令层；`net/` 放置全部网络能力（适配器枚举、链路监控、诊断、连接性探测、DNS 基准、局域网扫描、STUN、测速、链路实测、工具箱、Wi-Fi、代理解析）；`sys/` 仅 Windows 编译（DNS 写入、提权）。纯函数与协议解析逻辑带单元测试（`cargo test --lib`，91 项）。
- **平台层**：Windows 通过 `windows-sys` 调用 IP Helper / WLAN API / 注册表；Android 通过 JNI 调用 Kotlin 桥接 `NetVoroNetwork.kt`（ConnectivityManager / WifiManager / MediaStore）。

### 链路实测协议（netvoro-tcp/2）

![链路实测原理](docs/diagrams/linktest.svg)

要点：

- **发现**：服务端在 UDP `45299` 应答携带连接码的广播查询，返回 `host:port` 与 RTT；也可以直接用高级模式填写 IP 与端口。
- **延迟**：`NPLINK/2 PING/PONG` 采样 5 次，RTT 取中位数、抖动取相邻样本差绝对值均值。
- **上传**：客户端发送长度前缀帧 `[len:u32be][payload]…[0]`，服务端回 `DONE <bytes> <elapsed_ms>`；不依赖 TCP 半关闭，可穿过 NAT / 代理 / ADB 隧道。
- **下载**：服务端按声明时长连续发送，结束后关闭连接；客户端按实际接收字节与耗时计算速率。
- 双向模式按「先上传、后下载」顺序执行；最大并发连接 4；任意阶段可取消并保留部分结果；与 iperf3 **不兼容**。

### 断网诊断流程

![断网诊断流程](docs/diagrams/diagnose-flow.svg)

每一步返回 `ok / warn / fail / skip` 与耗时，最终汇总为根因判定（`healthy` 或具体故障码）、证据链与可执行修复动作（续租 IP、刷新 DNS、跳转 DNS 优选 / 工具箱、重新诊断）。

### Wi-Fi 热力图工作流

![Wi-Fi 热力图工作流](docs/diagrams/heatmap-workflow.svg)

采用反距离加权插值（IDW，`p = 2.5`，有效半径 3 m）：先在低分辨率离屏画布逐格计算，再放大平滑叠加到户型图上，超出半径的区域留空；信号色阶 `-90 dBm`（红）→ `-45 dBm`（绿），带宽色阶按本次点位区间红 → 黄 → 绿映射。联动链路实测后，每个点位的真实上下行带宽会直接标注在点位旁，可切换到带宽图层查看并随导出 PNG 一起输出。

## 快速开始

**环境要求**：Node.js 20+、npm、Rust 1.77+ 与 Cargo；Android 构建另需 JDK 17、Android SDK（API 36）与 NDK。

```bash
npm install

npm run app:dev          # 桌面端开发模式
npm run build            # 仅构建前端（tsc + vite）
npm run app:build        # 构建 Windows 可执行文件与 NSIS 安装包
npm run android:build    # 构建 Android arm64 APK（需配置 JAVA_HOME / ANDROID_HOME / NDK_HOME）

cargo test --manifest-path src-tauri/Cargo.toml --lib   # Rust 单元测试
```

**目录结构**

```text
src/                     React 前端
  views/                 各功能页面（总览 / 诊断 / 连通性 / DNS / 局域网 / NAT / 测速 / 链路实测 / 热力图 / 工具箱 / 设置）
  components/            导航栏、标题栏等公共组件
  lib/                   ipc.ts（Tauri 命令封装）、heatmap.ts（IDW 与导出）、i18n.ts（中英文案）、theme.ts（主题）、settings.ts、platform.ts
  styles/                app.css（深色 / 钢琴白主题变量与响应式布局）
src-tauri/               Rust 后端与打包配置
  src/commands.rs        Tauri 命令层
  src/net/               网络探测与协议实现
  src/sys/               Windows 专用：DNS 写入、提权
  gen/android/           Android 工程与 Kotlin 桥接 NetVoroNetwork.kt
  tauri.conf.json        窗口与打包配置
docs/                    README 使用的截图与原理图
public/                  应用图标
```

## 使用须知

> [!WARNING]
> **链路实测仅在可信局域网内开启服务端**，使用后请关闭；首次在 Windows 启动服务端时系统防火墙可能弹窗，如被拒绝，对端会连接超时。部分路由器开启 AP 客户端隔离时两端无法互访，属于网络环境限制。

> [!NOTE]
> 热力图插值结果只用于辅助判断 Wi-Fi 覆盖趋势，不建模墙体材质，也不代表专业勘测结论；采点越密越接近真实覆盖。工程数据保存在本机应用数据目录，不上传云端。

- **测速节点**：自动优选基于 `speedtest.cn` 节点列表，并准备公开镜像与 Cloudflare 作为回退；节点不可用时会在报告中标注降级原因。测速客户端直连，不套用系统代理。
- **NAT 检测**：使用裸 UDP 直连公共 STUN 服务器，不经过系统 HTTP 代理；但 Clash / sing-box 等 TUN 模式会在路由层接管 UDP，此时结论反映的是代理出口的 NAT 而非本地网络，建议检测时关闭 TUN 后复测。
- **Android 签名**：Release APK 目前使用调试证书签名，仅适合侧载测试；正式分发请替换为你自己的发布证书。
- **隐私**：应用不收集、不上报任何遥测数据；仅在用户主动操作时发起网络探测。

## 反馈与参与

遇到问题或有功能建议，欢迎在 [Issues](https://github.com/zhouheng2333-spec/NETVORO/issues) 反馈；提交 PR 前请先确认 `npm run build` 与 `cargo test --manifest-path src-tauri/Cargo.toml --lib` 均通过。

---

<p align="center">
  以 <a href="LICENSE">MIT License</a> 开源 · 第三方依赖许可见 <a href="THIRD_PARTY_NOTICES.md">THIRD_PARTY_NOTICES.md</a><br/>
  “NETVORO” 仅作为本项目名称使用，与任何其他同名产品或服务无关。
</p>