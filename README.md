<p align="center">
  <img src="public/app-icon.png" width="96" alt="NETVORO logo" />
</p>

<h1 align="center">NETVORO — Network Diagnostics &amp; Wi-Fi Heatmap</h1>

<p align="center">
  <strong>A cross-platform network troubleshooting toolkit — one codebase for Windows desktop and Android</strong><br/>
  Speed test · Outage diagnosis · DNS benchmark · LAN scan · NAT detection · Link test · Wi-Fi heatmap · Toolbox
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2ea44f.svg" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64%20%7C%20Android%207%2B-0e7490.svg" alt="Platforms" />
  <img src="https://img.shields.io/badge/Tauri-2-7c3aed.svg" alt="Tauri 2" />
  <img src="https://img.shields.io/badge/React-19-0891b2.svg" alt="React 19" />
  <img src="https://img.shields.io/badge/Rust-1.77%2B-b7410e.svg" alt="Rust" />
</p>

<p align="center">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#getting-started">Development</a>
</p>

---

**NETVORO** is an open-source network diagnostics tool built with **Tauri 2 + React 19 + Rust**. It wraps the everyday troubleshooting commands — ping, tracert, nslookup, telnet, arp, route, netstat — into one modern UI, and adds a real-bandwidth **link test** between two devices plus a floor-plan level **Wi-Fi heatmap**. In production builds the frontend assets are embedded into the executable and served through Tauri's custom protocol, so the app **does not depend on a local HTTP port or any remote web page**.

> [!NOTE]
> This is a personal / community open-source project and is **not** an official client of any third-party service. Speed tests and connectivity checks contact public test nodes, public DNS resolvers and popular websites — please do not hammer them.

## Download

Grab the latest build from [Releases](https://github.com/zhouheng2333-spec/NETVORO/releases) (current `v0.1.1`):

| Artifact | File | Requirements |
|------|------|----------|
| Windows portable | [`NETVORO.exe`](https://github.com/zhouheng2333-spec/NETVORO/releases/download/v0.1.1/NETVORO.exe) | No install, just run; Windows 10/11 x64 with WebView2 |
| Windows installer | [`NETVORO-Windows-x64-setup.exe`](https://github.com/zhouheng2333-spec/NETVORO/releases/download/v0.1.1/NETVORO-Windows-x64-setup.exe) | NSIS installer, bootstraps WebView2 when missing |
| Android | [`NETVORO-Android-arm64.apk`](https://github.com/zhouheng2333-spec/NETVORO/releases/download/v0.1.1/NETVORO-Android-arm64.apk) | Android 7.0+, arm64-v8a; debug-signed, intended for sideloading |

**Platform support**

| Platform | Supported | Notes |
|------|:----:|------|
| Windows 10 / 11 (64-bit) | ✅ | UI rendered by Microsoft Edge WebView2 |
| Windows 7 SP1 / 8.1 | ❌ | Microsoft ended WebView2 support for this combination |
| Windows Vista / XP, 32-bit Windows | ❌ | No WebView2, and only x64 builds are provided |
| Android 7.0+ (arm64-v8a) | ✅ | Runtime permissions: location / nearby Wi-Fi devices (for SSID and RSSI) |

## Features

**Desktop and mobile**

- **Speed test**: download / upload / latency / jitter / ISP & region; latency-based node selection, live throughput chart with peak and average; latency measured via TCP handshake to the node.
- **Connectivity**: grouped probes of popular domestic and international sites (Baidu, Tencent, Taobao, Bilibili, GitHub, Cloudflare, Google, …) with per-group reachability, average latency and a rating.
- **NAT detection**: follows RFC 5780 and measures mapping behavior (tests I/II/III using the `OTHER-ADDRESS` alternate endpoint) and filtering behavior (CHANGE-REQUEST) separately, then derives the NAT type (full cone / address restricted / port restricted / symmetric / blocked) together with mapping consistency, confidence, CGNAT detection and actionable advice.
- **Link test**: two devices on the same LAN discover each other with a 6-digit code (UDP broadcast) and measure real upload / download bandwidth, RTT and jitter over the `netvoro-tcp/2` protocol. Cancellable, port configurable, with an advanced mode for manual IP + port.
- **Wi-Fi heatmap**: import a floor plan → calibrate scale with two points → walk around and sample (SSID / BSSID / RSSI dBm) → IDW-interpolated coverage overlay. Optionally linked to the link test, which records real upload / download bandwidth per point and prints it right next to each point. Projects autosave, and the map exports as a full-resolution PNG (`Pictures\NETVORO` on Windows, `Pictures/NETVORO` in the Android gallery).
- **Settings**: UI language (follow system / 简体中文 / English, system default), theme (dark / Piano White), sampling interval, speed-test durations, DNS candidates and rounds.

**Windows desktop only**

- **Overview**: adapters, IPv4 / mask / gateway / DNS, link speed, Wi-Fi signal (dBm), traffic counters and link change events, sampled every second.
- **Outage diagnosis**: 12-layer automatic check (physical link → loopback → IP → DHCP → gateway → default route → ARP → DNS config → DNS resolution → upstream reachability → traceroute → abnormal connections) producing a root cause, an evidence chain and one-click fixes.
- **DNS benchmark**: parallel multi-round benchmarks of public resolvers, weighted by latency / jitter / loss, one-click apply to the system with read-back verification, restore of the previous configuration and cache flushing.
- **LAN scan**: enumerate live hosts in the subnet (IP, MAC, vendor, hostname, RTT, gateway / self markers) and infer AP client isolation; large subnets are trimmed automatically.
- **Toolbox**: continuous long ping with a live sample stream, traceroute, port check, DNS lookup, ARP table with conflict detection and cache flush, routing table, netstat connections filtered by state / port with process termination, DNS cache flush.
- **Elevated actions**: apply / restore system DNS, renew IP, flush ARP cache — with guidance when running without administrator rights.

> Mobile keeps only the pages that genuinely work on a mobile network: **speed test, connectivity, NAT detection, link test, Wi-Fi heatmap, settings**. Data that cannot be obtained (ICMP, MAC, reverse DNS) is left empty or downgraded to TCP probes — results are never fabricated.
>
> The UI ships in Simplified Chinese and English (system language by default) with dark and Piano White themes, switchable instantly in Settings.

## Screenshots

> Screenshots are rendered from the same frontend as the production build, with demo data.

### Desktop

**Overview** — wired / wireless adapter state, IP / gateway / DNS, Wi-Fi signal and link events

![Overview](docs/screenshots/01-overview.png)

**Outage diagnosis** — layered one-click check with root cause, evidence and fix suggestions

![Outage diagnosis](docs/screenshots/02-diagnose.png)

| Connectivity | DNS benchmark |
|:---:|:---:|
| ![Connectivity](docs/screenshots/03-connectivity.png) | ![DNS benchmark](docs/screenshots/04-dns.png) |

| LAN scan | NAT detection |
|:---:|:---:|
| ![LAN scan](docs/screenshots/05-lan.png) | ![NAT detection](docs/screenshots/06-nat.png) |

**Speed test** — live throughput chart, node selection and ISP / region

![Speed test](docs/screenshots/07-speed.png)

**Link test** — the local server shows a 6-digit code; the peer only needs to type it

| Server (showing the code) | Measured result |
|:---:|:---:|
| ![Link test server](docs/screenshots/08-linktest-server.png) | ![Link test result](docs/screenshots/09-linktest-result.png) |

**Wi-Fi heatmap** — switch between signal, upload and download bandwidth layers on the same floor plan

| Signal layer | Download bandwidth layer |
|:---:|:---:|
| ![Heatmap signal](docs/screenshots/10-heatmap-rssi.png) | ![Heatmap bandwidth](docs/screenshots/11-heatmap-bandwidth.png) |

**Toolbox** — continuous long ping and live netstat view (filter by state, kill by PID)

| Long ping | Connections (netstat) |
|:---:|:---:|
| ![Long ping](docs/screenshots/12-toolbox-ping.png) | ![netstat](docs/screenshots/13-toolbox-netstat.png) |

**Settings** — appearance & language, sampling interval, speed-test durations, DNS candidates

![Settings](docs/screenshots/14-settings.png)

### Android

<p align="center">
  <img src="docs/screenshots/15-mobile-speed.png" width="300" alt="Android speed test" />
  &nbsp;&nbsp;&nbsp;
  <img src="docs/screenshots/16-mobile-heatmap.png" width="300" alt="Android Wi-Fi heatmap" />
</p>

## How it works

![NETVORO architecture](docs/diagrams/architecture.svg)

**Layers**

- **Frontend** (`src/`): React 19 + TypeScript, one page per `views/` entry, all Tauri commands and events wrapped in `lib/ipc.ts`. Desktop uses a sidebar with a custom title bar, mobile uses bottom navigation — both share the same components and stylesheet.
- **IPC bridge**: `src-tauri/src/lib.rs` registers commands for the desktop and mobile branches; long-running tasks stream progress through events (`link://status`, `diagnose://progress`, `speed://progress`, `linktest://progress`, …) with cancel flags.
- **Rust backend** (`src-tauri/src/`): `commands.rs` is the command layer; `net/` holds all networking (adapter enumeration, link monitoring, diagnosis, connectivity probes, DNS benchmark, LAN scan, STUN, speed test, link test, toolbox, Wi-Fi, proxy resolution); `sys/` compiles on Windows only (DNS writes, elevation). Pure functions and protocol parsers are unit-tested (`cargo test --lib`, 91 tests).
- **Platform layer**: Windows calls IP Helper / WLAN API / registry through `windows-sys`; Android calls a Kotlin bridge `NetVoroNetwork.kt` (ConnectivityManager / WifiManager / MediaStore) over JNI.

### Link test protocol (netvoro-tcp/2)

![Link test protocol](docs/diagrams/linktest.svg)

Highlights:

- **Discovery**: the server answers UDP broadcast queries on port `45299` carrying the connection code and replies with `host:port` plus RTT; advanced mode can skip discovery and take a manual IP and port.
- **Latency**: `NPLINK/2 PING/PONG` sampled 5 times; RTT is the median, jitter the mean absolute difference between consecutive samples.
- **Upload**: the client streams length-prefixed frames `[len:u32be][payload]…[0]` and the server replies `DONE <bytes> <elapsed_ms>`; no reliance on TCP half-close, so it works across NAT, proxies and ADB tunnels.
- **Download**: the server streams for the declared duration and closes; the client derives throughput from bytes actually received.
- Bidirectional mode runs upload then download; up to 4 concurrent connections; every phase is cancellable and keeps partial results; it is **not** compatible with iperf3.

### Outage diagnosis flow

![Diagnosis flow](docs/diagrams/diagnose-flow.svg)

Each step returns `ok / warn / fail / skip` with its duration; results are aggregated into a root cause (`healthy` or a specific fault code), an evidence chain and executable fixes (renew IP, flush DNS, jump to the DNS benchmark or toolbox, re-run the diagnosis).

### Heatmap workflow

![Heatmap workflow](docs/diagrams/heatmap-workflow.svg)

Inverse distance weighting (IDW, `p = 2.5`, effective radius 3 m): the grid is computed on a low-resolution offscreen canvas, then upscaled and blended over the floor plan, leaving areas beyond the radius empty. The signal ramp goes from `-90 dBm` (red) to `-45 dBm` (green); the bandwidth ramp maps the current point range from red through yellow to green. Once linked to the link test, each point's real upload and download numbers are printed beside the point and included in the exported PNG.

## Getting started

**Requirements**: Node.js 20+, npm, Rust 1.77+ with Cargo; Android builds additionally need JDK 17, Android SDK (API 36) and the NDK.

```bash
npm install

npm run app:dev          # desktop dev mode
npm run build            # frontend only (tsc + vite)
npm run app:build        # Windows executable + NSIS installer
npm run android:build    # Android arm64 APK (needs JAVA_HOME / ANDROID_HOME / NDK_HOME)

cargo test --manifest-path src-tauri/Cargo.toml --lib   # Rust unit tests
```

**Project layout**

```text
src/                     React frontend
  views/                 one page per feature (overview / diagnose / connectivity / dns / lan / nat / speed / linktest / heatmap / toolbox / settings)
  components/            shared navigation and title bar
  lib/                   ipc.ts (Tauri wrappers), heatmap.ts (IDW + export), i18n.ts (zh/en copy), theme.ts, settings.ts, platform.ts
  styles/                app.css (dark / Piano White variables and responsive layout)
src-tauri/               Rust backend and bundling config
  src/commands.rs        Tauri command layer
  src/net/               network probing and protocols
  src/sys/               Windows-only: DNS writes, elevation
  gen/android/           Android project and Kotlin bridge NetVoroNetwork.kt
  tauri.conf.json        window and bundle configuration
docs/                    screenshots and diagrams used by the READMEs
public/                  app icon
```

## Notes

> [!WARNING]
> **Only run the link-test server on a trusted LAN** and shut it down when done. On first start Windows Firewall may prompt; if the connection is blocked, the peer will time out. Routers with AP client isolation prevent the two devices from reaching each other — that is an environment limitation.

> [!NOTE]
> Heatmap interpolation only illustrates coverage trends; it does not model wall materials and is not a professional site survey. Denser sampling gives a closer picture. Projects stay in the local app data directory and are never uploaded.

- **Speed-test nodes**: selection is based on the `speedtest.cn` node list with public mirrors and Cloudflare as fallbacks; degraded cases are reported explicitly. The speed-test client connects directly and ignores the system proxy.
- **NAT detection**: probes public STUN servers over raw UDP and never goes through the system HTTP proxy. However, TUN-mode proxies such as Clash or sing-box take over UDP at the routing layer, in which case the result reflects the proxy egress NAT rather than your own network — turn TUN off before re-testing.
- **Android signing**: release APKs are currently signed with a debug certificate and are meant for sideloading; use your own release keystore for distribution.
- **Privacy**: no telemetry is collected or uploaded; network probes only run on explicit user actions.

## Feedback

Found a bug or have an idea? Open an [issue](https://github.com/zhouheng2333-spec/NETVORO/issues). Before sending a PR, please make sure `npm run build` and `cargo test --manifest-path src-tauri/Cargo.toml --lib` both pass.

---

<p align="center">
  Released under the <a href="LICENSE">MIT License</a> · third-party notices in <a href="THIRD_PARTY_NOTICES.md">THIRD_PARTY_NOTICES.md</a><br/>
  “NETVORO” is used solely as the name of this project and is unrelated to any product or service sharing the name.
</p>