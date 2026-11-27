# PathTrace

Windows 上的极简 traceroute 图形工具。TCP / UDP / ICMP 三种探测，单文件 exe，无外部依赖。

<sub>Minimal traceroute GUI for Windows — TCP/UDP/ICMP probes, single portable .exe. Windows 10/11 x64 · IPv4 only · requires administrator.</sub>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/ui-dark.png">
  <img src="docs/ui-light.png" alt="PathTrace 界面">
</picture>

---

## 为什么再造一个

| 工具 | 问题 |
|---|---|
| `tracert.exe` | 只有 ICMP 一种探测，不判断目标端口通不通，结果只能对着控制台逐跳读 |
| NextTrace / NTrace-core | 功能全家桶：IP 归属地库、AS 拓扑、MTR 模式、七八种输出格式、地图渲染。做一次路径追踪要背上整个 Go 生态和几十 MB 数据 |
| 各种 traceroute GUI 壳 | 大多只是拼命令行，或者依赖 WinPcap / Npcap 驱动做发包 |

PathTrace 只做一件事：**从我这台机器到目标，中间经过哪些路由器、每一跳多快。** 探测核心两千多行 Rust，release 版就是一个 exe。

不是 NTrace-core 的 fork，是从探测层开始的重写。

---

## 下载

到 [Releases](https://github.com/xinhaojin/PathTrace/releases) 下载 `PathTrace.exe`，双击即用。不用安装，不依赖 .NET / VC++ 运行库。

首次运行有三件事容易让人以为「这软件有问题」，其实都是预期行为：

- **弹 UAC**：TCP / UDP 探测需要 WinDivert 网络驱动，必须提权，原因见下文「[工作原理](#工作原理)」。
- **SmartScreen 提示「Windows 已保护你的电脑」**：exe 没有代码签名。点「更多信息」→「仍要运行」。
- **杀软报警**：WinDivert 是内核驱动 + 网络旁路，行为特征和抓包工具一致，被启发式规则命中很正常，加白即可（见「[已知限制](#已知限制)」）。

命令行版 `pathtrace-cli.exe` 在同一页面，0.5 MB，脚本和回归排查用。

只支持 Windows 10 / 11 x64，只做 IPv4。

---

## 使用

双击 `PathTrace.exe`，填目标，选协议，点「开始」。**在目标框或端口框里直接按 Enter 也会开始追踪。**

exe 是 **windows 子系统**，启动后只有界面窗口，没有控制台黑框；致命错误（OpenGL / DX12 / Vulkan 全挂）改用系统对话框提示，不会出现「双击了但什么都没发生」。

管理员权限走双层保障：清单里写死 `requireAdministrator`，进程创建时即提权；万一被某些启动器绕过清单，启动时还会用 `runas` 重新拉起自己（拒绝 UAC 则继续以当前权限运行，只是 TCP / UDP 探测会受限）。

目标可以直接填域名，程序内部做 DNS 解析。

---

## 特性

- **三种探测协议**：TCP（默认 443）、UDP（默认 33434 起、每个探测递增）、ICMP Echo
- **TCP 探测不需要发包驱动**：普通 socket + `IP_TTL` + 非阻塞 `connect()`，不伪造报文
- **逐跳并行**：每跳同时发 3 个探测，取平均 RTT
- **智能终止**：连续 N 跳无应答自动停，不会傻等到 30 跳（`N` 默认 6，设置里可调 1–20）
- **最多 30 跳**（设置里可改 1–64；CLI 用 `-m`，同一套范围与校验）。表格超出窗口高度时出现竖向滚动条，并**自动贴底**——追踪过程中新的一跳始终在最下方可见；手动往上滚会自动脱离吸附，滚回底部又重新贴上
- **端口连通性测试**：追踪结束后自动对目标端口做一次握手判定，结果为「端口开放 / 端口未开放 / 无应答 / 不可达」四种之一
- **一键复制报告**：纯文本，等宽对齐，直接贴进工单（按钮在界面底部右侧）
- **设置面板**（工具栏右上角齿轮）：最大跳数、连续无响应阈值、默认协议、主题四项，每项带一句说明；改完即生效并记住，重启沿用
- **跟随系统 / 浅色 / 深色三态主题**，原生标题栏也跟着一起变
- **中文界面**，单文件，双击即用

---

## 表格怎么读

五列：`HOP | 地址 | 收包 | 平均延迟 (ms) | 抖动`。要点只有四条：

- **条色只表达延迟**，按绝对阈值分档，跨次可比：`<10ms` 绿、`<50ms` 靛蓝、`<150ms` 橙、`≥150ms` 红。
- **状态不用条色表达**：到达目标的行整行变绿，中断跳整行变琥珀色，靠行底色、左侧竖条和文字色区分——否则会出现「橙条比蓝条短」这种颜色和长度互相打架的读法。
- **两根条都按平方根映射**，不是线性：线性尺下 1ms 只占 0.4px，等于看不见；开方后 1ms 有 10px 左右。上限按本次追踪的峰值自适应，只增不减。
- **抖动是相对抖动**（变异系数），`—` 表示有效样本不足 2 个。

公式、5ms 地板的来由、色阶为什么定在 8 / 18 / 40，都在 [docs/reading-the-table.md](docs/reading-the-table.md)。

> 文本报告（复制出来的那份）仍是 `Hop / IP / Avg / Recv` 四列，不含抖动。

---

## 设置

工具栏右上角的齿轮打开设置面板：最大跳数（1–64）、连续无响应跳数（1–20）、默认协议（启动时的初值，工具栏下拉仍可临时切换）、主题（跟随系统 / 浅色 / 深色）。改动即时生效，没有「确定 / 取消」。

四项都存进 `%APPDATA%\PathTrace\settings.ini`，重启沿用；删掉这个文件就恢复默认（30 跳 / 6 跳静默 / TCP / 跟随系统）。写盘失败（只读目录、杀软拦截）会静默忽略，功能不受影响。

---

## 命令行（可选）

`pathtrace-cli.exe` 是开发期回归用的，和 GUI 共用同一套探测核心：

```
pathtrace-cli trace 223.5.5.5                  # TCP 443
pathtrace-cli trace www.qq.com -p icmp          # ICMP，普通终端即可
pathtrace-cli trace 1.1.1.1 -p udp -P 33434     # UDP 指定固定目标端口
pathtrace-cli trace 8.8.8.8 -p tcp -P 53 -n 5   # 每跳 5 次探测
pathtrace-cli trace 8.8.8.8 -o result.txt       # 结果同时落盘
pathtrace-cli port-test 223.5.5.5 443           # 只测端口连通性
```

选项：`-p/--proto` `-P/--port` `-m/--max-hops` `-n/--probes` `-t/--timeout` `--max-silent` `-o/--save`。其中 `-m` 范围 1–64、`--max-silent` 范围 1–20，越界会提示并按边界值继续（与界面同一套校验）；`-t` 不指定时 TCP 用 1200ms、UDP / ICMP 用 1500ms。

TCP / UDP 要在管理员终端里跑（需要 WinDivert）；ICMP 走 `IcmpSendEcho`，和 `tracert` 同一条路，**不需要提权**。

---

## 工作原理

### ICMP 探测

走 `IcmpSendEcho`（iphlpapi），通过 `IP_OPTION_INFORMATION.Ttl` 设 TTL。中途路由器 TTL 归零后回 ICMP Time Exceeded，`IcmpSendEcho` 返回状态码 `IP_TTL_EXPIRED_TRANSIT (11013)`，从返回的 ICMP 报文里取源地址就是那一跳的 IP。这条路 `tracert.exe` 也在走，**不需要管理员**。

### TCP / UDP 探测

这是 Windows 上最容易踩坑的地方，有三道坎：

**第一道**：微软文档明确禁止通过 `SOCK_RAW` 发送 TCP 报文。所以 Linux 上那种「手工搓一个 SYN 塞进原始套接字」的做法在 Windows 上行不通。

**第二道**：但 `IP_TTL` 是 per-socket 的 IP 层选项，普通 TCP socket 也能设。于是思路是——用**真实**的 `connect()` 发 SYN，把 TTL 设成 1、2、3…，让沿途路由器在 IP 层把包丢掉并回 ICMP Time Exceeded。这个方案不需要伪造任何报文。

**第三道**（也是最坑的）：这个 ICMP 报文是回给「本机某个 TCP 连接」的，Windows 协议栈把它交给传输层处理后就丢掉了，**不会复制给原始套接字**——即使开了 `SIO_RCVALL` 混杂模式也拿不到。实测确认了这一点。

**解法**：用 [WinDivert](https://reqrypt.org/windivert.html) 在**网络层**做旁路抓包（`WINDIVERT_LAYER_NETWORK` + SNIFF 模式），只过滤 `inbound and icmp and (icmp.Type == 3 or icmp.Type == 11)`。抓到之后，从 ICMP 载荷里取出「原始 IP 头 + L4 前 8 字节」，用 `(协议, 源端口)` 匹配到自己刚发出的那个探测——每个探测都绑了唯一源端口，所以能精确对上。

所以准确的说法是：**TCP / UDP 探测本身不需要驱动，但要「看见」中途路由器回的拒绝报文，需要 WinDivert 驱动。**

WinDivert 的 dll 和 sys 被编进 exe，首次运行时释放到 `%LOCALAPPDATA%\PathTrace\windivert-2.2.2\`，之后每次启动零解压。这就是「单文件」的实现方式。

### 判定逻辑

| 收到的报文 | 判定 |
|---|---|
| ICMP Echo Reply，源=目标 | 到达目标 |
| TCP 三次握手成功 | 到达目标（端口通） |
| TCP RST / `connection refused` | 到达目标（主机在，端口关） |
| ICMP Time Exceeded | 中途一跳 |
| ICMP Port Unreachable（UDP） | 到达目标 |
| ICMP Host / Net Unreachable | 不可达 |

结论条刻意只给一行：先说端口层面发生了什么，再补断点，不加「通 / 不通」这类前缀——句子本身已经说清结果，好坏由左侧圆点和文字颜色表达。

| 场景 | 结论文字 | 颜色 |
|---|---|---|
| 端口握手成功 | `223.5.5.5:443 端口开放` | 绿 |
| 端口回 RST | `223.5.5.5:80 端口未开放` | 橙 |
| 端口无应答，路径有应答跳 | `15.34.97.182:13050 无应答 · 第 5 跳后中断` | 红 |
| 端口无应答，跳数预算用完 | `15.34.97.182:13050 无应答 · 30 跳内未到达` | 红 |
| 端口无应答，全程无回包 | `15.34.97.182:13050 无应答（全程无回包）` | 红 |
| 网络或主机不可达 | `15.34.97.182:443 不可达 · 第 3 跳后中断` | 红 |
| ICMP / UDP 到达目标 | `已到达目标` | 绿 |
| ICMP / UDP 提前中断 | `第 5 跳后中断` | 橙 |
| ICMP / UDP 跳数预算用完 | `30 跳内未到达目标` | 橙 |
| ICMP / UDP 全程无回包 | `全程无回包` | 红 |
| 手动停止 | `已手动停止，结果不完整` | 橙 |

中断跳的 IP 不在结论里重复写——表格里那一行本来就是橙色高亮的。同一个后缀在 TCP 下是红色、在 ICMP / UDP 下是橙色：前者已经确认端口连不上，后者只是中间路由器不回 ICMP，链路本身可能仍然可用。

---

## 已知限制

- **只有 IPv4**，不做 IPv6。
- **需要管理员权限**：安装 WinDivert 内核驱动必需。清单里写死 `requireAdministrator`，双击就弹 UAC。
- **很多 ISP 和企业网络不回中途路由器的 ICMP**。这种情况下换任何工具都只看得见第 1 跳（可以拿系统 `tracert` 对照验证，结果一样）。PathTrace 碰到这种情况会明确写出「第 N 跳后中断」，不会伪装成成功。
- **部分杀毒软件会对 WinDivert 报警**。它确实是内核驱动 + 网络旁路，行为特征和抓包工具一致，被启发式规则命中很正常，加白即可。驱动本身有数字签名。
- 仅支持 Windows 10 / 11 x64。

---

## 常见问题

**全是 `*`，是程序坏了吗？**

多数不是。很多路由器不回、或者限速回 ICMP Time Exceeded，路径照样是通的。先拿系统 `tracert` 打同一个目标对照：如果它也只看得到第 1 跳，那就是链路策略问题，换任何工具都一样。连续 N 跳没应答时 PathTrace 会提前收尾（`N` 默认 6，设置里可以调到 20，基本等于不提前收尾），不会让你干等满 30 跳。

**第 1 跳之后就全断？**

同上，也可能是探测包被丢。换协议再试：不少网络只放 TCP 443 出站，这时 TCP 模式能比 ICMP 走得更远；反过来，只放 ICMP 的网络要用 ICMP 模式。这就是默认提供三种协议的原因。

**双击没反应？**

最常见的原因是 UAC 被拒绝——清单要求提权，拒绝后进程会直接退出，看起来就是「什么都没发生」。其次是图形后端全挂（OpenGL / DX12 / Vulkan），这时会弹系统对话框说明原因。如果是从某个启动器里启动的，也可能被它吞掉了。

**要另外装 WinPcap / Npcap 吗？**

不用。WinDivert 的 dll 和 sys 已经编进 exe，首次运行释放到 `%LOCALAPPDATA%\PathTrace\windivert-2.2.2\`，之后不再解压。

**命令行能不能不弹 UAC？**

ICMP 模式可以：`pathtrace-cli trace 8.8.8.8 -p icmp` 不需要管理员。TCP / UDP 必须管理员，因为要看中间跳的报文只能靠 WinDivert，没有替代路径。

**支持 Win7 / 32 位 / ARM64 吗？**

都不支持，只有 Windows 10 / 11 x64。

---

## 构建

需要 Rust stable + MSVC 工具链 + Windows SDK（构建 GUI 时 `embed-resource` 要用 SDK 的 `rc.exe` 编译清单和图标）。

```bash
cargo build --release -p pathtrace-gui   # -> target/release/PathTrace.exe
cargo build --release -p pathtrace-cli   # -> target/release/pathtrace-cli.exe
```

发布配置：静态 CRT（`+crt-static`）、`lto = "fat"`、`codegen-units = 1`、`strip = "symbols"`、`opt-level = "z"`。产物不依赖 VCRUNTIME140.dll，拷到干净机器上直接能跑。

当前产物：

| 文件 | 体积 | 说明 |
|---|---|---|
| `PathTrace.exe` | 6.7 MB | GUI，含内嵌的 WinDivert |
| `pathtrace-cli.exe` | 0.5 MB | 命令行，同一套探测核心 |

`dist/` 目录是给分发出的拷贝（已在 `.gitignore` 里排除）。不放心二进制来源的话，按上面的命令自己编译，产物与 Release 完全一致。

> 注：release 用 `panic = "unwind"` 而不是 `abort`。收包线程和逐跳探测线程都是独立 spawn 的，abort 会让任意一个线程的 panic 直接终结整个进程，`join()` 的兜底也就失效了。代价约 1.7 MB，值得。

> 调试构建（`cargo build`）故意保留控制台子系统，方便看日志和 panic 信息；只有 release 是纯窗口。调试时若不想被 UAC 阻塞，可设环境变量 `PATHTRACE_NO_ELEVATE=1` 跳过主动提权（清单提权仍会生效）。

### 目录结构

```
crates/
  pathtrace-core/     探测核心，无 GUI 依赖
    model.rs          配置 / 结果 / 状态类型
    engine.rs         逐跳调度、并行探测、事件回调
    icmp.rs           ICMP Echo 探测
    tcp.rs            TCP SYN 探测（IP_TTL + 非阻塞 connect）
    udp.rs            UDP 探测
    icmp_listener.rs  原始套接字 / WinDivert 旁路收包 + 端口匹配
    windivert.rs      WinDivert 最小 FFI（动态加载，不静态链接）
    assets.rs         内嵌 WinDivert 资源的运行时释放
    portprobe.rs      端口连通性判定
    report.rs         文本报告渲染
    diag.rs           原始套接字能力自检
  pathtrace-cli/      命令行，调试与回归用
  pathtrace-gui/      egui 界面
    app.rs            状态机与三块区域的组装
    theme.rs          浅 / 深两套调色板与样式注册
    widgets.rs        自绘卡片、表格行、延迟 / 抖动条、齿轮与分段控件
    settings.rs       设置面板 + settings.ini 读写（纯函数，带单测）
    scale.rs          平方根比例尺（纯函数，带单测）
    font.rs           中文字体注入
    shot.rs           截图钩子（调试用，PATHTRACE_SHOT）
docs/
  reading-the-table.md  颜色与抖动的完整算法说明
```

---

## 许可

本项目代码 MIT，全文见 [LICENSE](LICENSE)。

捆绑的 WinDivert 采用 LGPLv3 / GPLv2 双许可（本项目按 **LGPLv3** 使用）。dll 与驱动**未做任何修改**，以独立文件形式在运行时释放并动态加载，不是静态链接进产物。许可证全文见 `crates/pathtrace-core/assets/LICENSE-WinDivert.txt`。
