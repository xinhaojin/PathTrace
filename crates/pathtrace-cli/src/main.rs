//! 调试与回归用 CLI。GUI 与它共用同一套探测核心。

use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use pathtrace_core::engine::{run_trace, CancelToken};
use pathtrace_core::model::{
    clamp_max_hops, clamp_max_silent, HopResult, ProbeStatus, Protocol, TraceConfig, TraceEvent,
    MAX_HOPS_DEFAULT, MAX_HOPS_MAX, MAX_HOPS_MIN, MAX_SILENT_DEFAULT, MAX_SILENT_MAX,
    MAX_SILENT_MIN,
};
use pathtrace_core::portprobe::test_port;
use pathtrace_core::report::{conclusion, format_hop_line, render_report};
use pathtrace_core::util;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return ExitCode::from(2);
    }
    let result = match args[0].as_str() {
        "trace" => cmd_trace(&args[1..]),
        "port-test" => cmd_port_test(&args[1..]),
        "spike" => cmd_spike(&args[1..]),
        "listen" => cmd_listen(&args[1..]),
        "diag" => cmd_diag(&args[1..]),
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        other => {
            eprintln!("未知命令：{other}");
            usage();
            Err(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(()) => ExitCode::from(1),
    }
}

fn usage() {
    println!(
        "PathTrace CLI {}\n\
         \n\
         用法：\n\
         \x20 PathTrace-cli trace <主机/IP> [选项]\n\
         \x20 PathTrace-cli port-test <主机/IP> <端口> [--timeout 毫秒]\n\
         \x20 PathTrace-cli spike <tcp|udp|icmp> <主机/IP> [--port 端口]\n\
         \n\
         选项：\n\
         \x20 -p, --proto <tcp|udp|icmp>   探测协议（默认 tcp）\n\
         \x20 -P, --port <端口>            目的端口（TCP 默认 443，UDP 默认 33434 起）\n\
         \x20 -m, --max-hops <跳数>        最大跳数（默认 {MAX_HOPS_DEFAULT}，{MAX_HOPS_MIN}-{MAX_HOPS_MAX}）\n\
         \x20 -t, --timeout <毫秒>         单探测超时（默认按协议）\n\
         \x20 -n, --probes <次数>          每跳探测次数（默认 3）\n\
         \x20 --max-silent <跳数>          连续无应答即停止的阈值（默认 {MAX_SILENT_DEFAULT}，{MAX_SILENT_MIN}-{MAX_SILENT_MAX}）",
        env!("CARGO_PKG_VERSION")
    );
}

/// 解析跳数类参数：数字则夹紧到合法范围（越界时提示一句并按边界值跑），
/// 非数字返回 `None` 并打印原因。范围与 GUI 共用 core 里的常量。
fn clamped_param(raw: &str, clamp: fn(u32) -> u8, min: u8, max: u8, what: &str) -> Option<u8> {
    let v: u32 = match raw.trim().parse() {
        Ok(v) => v,
        Err(_) => {
            eprintln!("{what}无效：{raw}（需 {min}-{max} 之间的整数）");
            return None;
        }
    };
    let got = clamp(v);
    if got as u32 != v {
        eprintln!("{what} {v} 超出 {min}-{max}，按 {got} 处理");
    }
    Some(got)
}

struct Opts {
    host: String,
    proto: Protocol,
    port: u16,
    max_hops: u8,
    probes: u8,
    timeout: Option<Duration>,
    save: Option<String>,
    max_silent: u8,
}

fn parse_opts(args: &[String], default_proto: Protocol) -> Result<Opts, ()> {
    let mut opts = Opts {
        host: String::new(),
        proto: default_proto,
        port: 0,
        max_hops: MAX_HOPS_DEFAULT,
        probes: 3,
        timeout: None,
        save: None,
        max_silent: MAX_SILENT_DEFAULT,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-p" | "--proto" => {
                i += 1;
                let v = args.get(i).ok_or(())?;
                opts.proto = Protocol::parse(v).ok_or_else(|| {
                    eprintln!("未知协议：{v}");
                })?;
            }
            "-P" | "--port" => {
                i += 1;
                opts.port = args.get(i).and_then(|v| v.parse().ok()).ok_or_else(|| {
                    eprintln!("端口无效");
                })?;
            }
            "-m" | "--max-hops" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
                    eprintln!("最大跳数无效");
                })?;
                opts.max_hops = clamped_param(
                    raw,
                    clamp_max_hops,
                    MAX_HOPS_MIN,
                    MAX_HOPS_MAX,
                    "最大跳数",
                )
                .ok_or(())?;
            }
            "-n" | "--probes" => {
                i += 1;
                opts.probes = args.get(i).and_then(|v| v.parse().ok()).ok_or_else(|| {
                    eprintln!("探测次数无效");
                })?;
            }
            "-t" | "--timeout" => {
                i += 1;
                let ms: u64 = args.get(i).and_then(|v| v.parse().ok()).ok_or_else(|| {
                    eprintln!("超时无效");
                })?;
                opts.timeout = Some(Duration::from_millis(ms));
            }
            "-o" | "--save" => {
                i += 1;
                opts.save = Some(args.get(i).ok_or(())?.clone());
            }
            "--max-silent" => {
                i += 1;
                // 这一项历史上就是「非法值静默回落默认」，为了不改变脚本的退出码，
                // 现在只在回落的同时把原因打到 stderr。
                opts.max_silent = args
                    .get(i)
                    .and_then(|raw| {
                        clamped_param(
                            raw,
                            clamp_max_silent,
                            MAX_SILENT_MIN,
                            MAX_SILENT_MAX,
                            "静默跳数",
                        )
                    })
                    .unwrap_or(MAX_SILENT_DEFAULT);
            }
            _ => {
                if opts.host.is_empty() {
                    opts.host = a.to_string();
                } else {
                    eprintln!("多余参数：{a}");
                    return Err(());
                }
            }
        }
        i += 1;
    }
    if opts.host.is_empty() {
        eprintln!("缺少目标主机");
        return Err(());
    }
    Ok(opts)
}

fn build_config(opts: &Opts) -> Result<TraceConfig, ()> {
    let target = match util::resolve_ipv4(&opts.host) {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("{e}");
            return Err(());
        }
    };
    let mut cfg = TraceConfig::new(opts.host.clone(), target, opts.proto);
    if opts.port != 0 {
        cfg.port = opts.port;
    }
    cfg.max_hops = opts.max_hops;
    cfg.probes_per_hop = opts.probes;
    cfg.max_consecutive_silent = opts.max_silent;
    if let Some(t) = opts.timeout {
        cfg.probe_timeout = t;
    }
    Ok(cfg)
}

fn cmd_trace(args: &[String]) -> Result<(), ()> {
    let opts = parse_opts(args, Protocol::Tcp)?;
    let cfg = build_config(&opts)?;
    let save = opts.save.clone();
    emit_trace(&cfg, true, false, save.as_deref())
}

fn cmd_spike(args: &[String]) -> Result<(), ()> {
    let proto = args.first().and_then(|s| Protocol::parse(s)).ok_or_else(|| {
        eprintln!("spike 需要协议参数：tcp | udp | icmp");
    })?;
    let mut rest: Vec<String> = args[1..].to_vec();
    rest.push("-m".into());
    rest.push("6".into());
    rest.push("-n".into());
    rest.push("1".into());
    let opts = parse_opts(&rest, proto)?;
    let cfg = build_config(&opts)?;

    println!("=== spike: {} ===", cfg.protocol.as_str());
    println!(
        "管理员权限：{}",
        if util::is_elevated() { "是" } else { "否" }
    );
    println!(
        "本地源地址：{}",
        util::local_ip_for(cfg.target)
            .map(|ip| ip.to_string())
            .unwrap_or_else(|e| format!("<未知: {e}>"))
    );
    emit_trace(&cfg, false, true, opts.save.as_deref())?;
    Ok(())
}

fn emit_trace(
    cfg: &TraceConfig,
    run_port_test: bool,
    verbose: bool,
    save: Option<&str>,
) -> Result<(), ()> {
    println!(
        "目标 {}  协议 {}  端口 {}  超时 {}ms",
        cfg.target,
        cfg.protocol.as_str(),
        cfg.effective_port(),
        cfg.probe_timeout.as_millis()
    );
    println!("{:>3}  {:<20}  {:>7}  Recv", "Hop", "IP", "Avg(ms)");

    let cancel = CancelToken::new();
    let mut stdout = std::io::stdout();
    let summary = match run_trace(cfg, &cancel, |ev| {
        let TraceEvent::Hop(hop) = ev;
        print_hop_line(&hop);
        if verbose {
            let detail: Vec<String> = hop
                .statuses
                .iter()
                .zip(hop.rtts.iter())
                .zip(hop.notes.iter())
                .map(|((st, rtt), note)| {
                    let rtt = rtt
                        .map(|d| format!("{:.2}ms", d.as_secs_f64() * 1000.0))
                        .unwrap_or_else(|| "-".into());
                    match note {
                        Some(n) => format!("{} {rtt} ({n})", status_label(*st)),
                        None => format!("{} {rtt}", status_label(*st)),
                    }
                })
                .collect();
            println!("      └ {}", detail.join(" | "));
        }
        let _ = stdout.flush();
    }) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("追踪失败：{e}");
            return Err(());
        }
    };

    let port_result = if run_port_test && cfg.protocol == Protocol::Tcp {
        let r = test_port(cfg.target, cfg.effective_port(), Duration::from_secs(3));
        Some(r)
    } else {
        None
    };

    println!();
    println!("{}", conclusion(cfg, &summary, port_result.as_ref()));

    println!("\n--- 报告 ---");
    print!("{}", render_report(cfg, &summary, port_result.as_ref()));

    if let Some(path) = save {
        let mut text = format!(
            "PathTrace 诊断日志\n管理员权限：{}\n本地源地址：{}\n\n",
            if util::is_elevated() { "是" } else { "否" },
            util::local_ip_for(cfg.target)
                .map(|ip| ip.to_string())
                .unwrap_or_else(|e| format!("<未知: {e}>"))
        );
        text.push_str(&render_report(cfg, &summary, port_result.as_ref()));
        text.push_str("\n--- 每跳诊断 ---\n");
        for hop in &summary.hops {
            let details: Vec<String> = hop
                .statuses
                .iter()
                .zip(hop.rtts.iter())
                .zip(hop.notes.iter())
                .map(|((st, rtt), note)| {
                    let rtt = rtt
                        .map(|d| format!("{:.2}ms", d.as_secs_f64() * 1000.0))
                        .unwrap_or_else(|| "-".into());
                    let from = hop
                        .addr
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| "*".into());
                    match note {
                        Some(n) => format!("{from} {} {rtt} ({n})", status_label(*st)),
                        None => format!("{from} {} {rtt}", status_label(*st)),
                    }
                })
                .collect();
            text.push_str(&format!("hop {:>2}: {}\n", hop.hop, details.join(" | ")));
        }
        match std::fs::write(path, text) {
            Ok(()) => println!("\n报告已写入：{path}"),
            Err(e) => eprintln!("\n写入报告失败：{e}"),
        }
    }
    Ok(())
}

fn print_hop_line(hop: &HopResult) {
    println!("{}", format_hop_line(hop));
}

fn status_label(st: ProbeStatus) -> &'static str {
    match st {
        ProbeStatus::EchoReply => "EchoReply",
        ProbeStatus::TimeExceeded => "TTL超时",
        ProbeStatus::Connected => "握手成功",
        ProbeStatus::Refused => "被拒绝",
        ProbeStatus::Unreachable => "不可达",
        ProbeStatus::Timeout => "超时",
        ProbeStatus::Cancelled => "已取消",
    }
}

/// 诊断：抓取并打印所有到达的 ICMP 报文（需要管理员权限）。
fn cmd_listen(args: &[String]) -> Result<(), ()> {
    let secs: u64 = args
        .first()
        .filter(|a| !a.starts_with('-'))
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let save = args
        .iter()
        .position(|a| a == "-o" || a == "--save")
        .and_then(|i| args.get(i + 1))
        .cloned();

    println!(
        "抓取 ICMP 报文 {} 秒（管理员：{}）…",
        secs,
        if util::is_elevated() { "是" } else { "否" }
    );
    let bind_ip = args
        .iter()
        .position(|a| a == "--bind")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<std::net::Ipv4Addr>().ok())
        .unwrap_or(std::net::Ipv4Addr::UNSPECIFIED);
    println!("绑定地址：{bind_ip}");
    let include_all = args.iter().any(|a| a == "--all");
    let mut lines: Vec<String> = Vec::new();
    let r = pathtrace_core::icmp_listener::listen_dump(
        bind_ip,
        Duration::from_secs(secs),
        include_all,
        |p| {
        let line = p.to_string();
        println!("{line}");
        lines.push(line);
    });
    if let Err(e) = r {
        let msg = format!("监听失败：{}", util::describe_os_error(&e));
        eprintln!("{msg}");
        if let Some(path) = &save {
            let _ = std::fs::write(path, format!("{msg}\n已收到 {} 条", lines.len()));
        }
        return Err(());
    }
    println!("共收到 {} 个 ICMP 报文", lines.len());
    if let Some(path) = save {
        let body = if lines.is_empty() {
            "（未收到任何 ICMP 报文）".to_string()
        } else {
            lines.join("\n")
        };
        let _ = std::fs::write(path, body);
    }
    Ok(())
}

/// 诊断：同一进程内发 ICMP 并抓包，判断原始套接字接收能力。
fn cmd_diag(args: &[String]) -> Result<(), ()> {
    let host = args.first().ok_or_else(|| {
        eprintln!("diag 需要目标地址");
    })?;
    let target = util::resolve_ipv4(host).map_err(|e| {
        eprintln!("{e}");
    })?;
    let save = args
        .iter()
        .position(|a| a == "-o" || a == "--save")
        .and_then(|i| args.get(i + 1))
        .cloned();

    let rcvall = args.iter().any(|a| a == "--rcvall");
    println!(
        "原始 ICMP 自检：目标 {target}（管理员：{}，RCVALL：{}）",
        if util::is_elevated() { "是" } else { "否" },
        if rcvall { "开" } else { "关" }
    );
    let outcome = if rcvall {
        pathtrace_core::diag::diag_raw_icmp_rcvall(target, 3)
    } else {
        pathtrace_core::diag::diag_raw_icmp(target, 3)
    };
    let text = match outcome {
        Ok(rep) => {
            let mut t = format!(
                "绑定地址: {}\nIcmpSendEcho 成功: {}/3\n原始套接字捕获: {} 个报文\n",
                rep.bind_ip,
                rep.echo_ok,
                rep.captured.len()
            );
            for p in &rep.captured {
                t.push_str(&format!("  {p}\n"));
            }
            t.push_str(if rep.echo_ok > 0 && rep.captured.is_empty() {
                "结论: 系统禁止原始套接字接收 ICMP（或无 ICMP 到达本机）\n"
            } else if !rep.captured.is_empty() {
                "结论: 原始套接字接收正常\n"
            } else {
                "结论: 目标无应答，无法判断\n"
            });
            t
        }
        Err(e) => format!("自检失败：{}\n", util::describe_os_error(&e)),
    };
    print!("{text}");
    if let Some(path) = save {
        let _ = std::fs::write(path, &text);
    }
    Ok(())
}

fn cmd_port_test(args: &[String]) -> Result<(), ()> {    let host = args.first().ok_or_else(|| {
        eprintln!("port-test 需要主机参数");
    })?;
    let port: u16 = args
        .get(1)
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| {
            eprintln!("port-test 需要有效端口");
        })?;
    let mut timeout = Duration::from_secs(3);
    if let Some(pos) = args.iter().position(|a| a == "--timeout" || a == "-t") {
        if let Some(ms) = args.get(pos + 1).and_then(|v| v.parse::<u64>().ok()) {
            timeout = Duration::from_millis(ms);
        }
    }
    let target = util::resolve_ipv4(host).map_err(|e| {
        eprintln!("{e}");
    })?;
    println!("端口测试 {target}:{port}（超时 {}ms）", timeout.as_millis());
    let r = test_port(target, port, timeout);
    println!("结论：{}", r.conclusion(target, port));
    println!("详情：{}", r.detail);
    Ok(())
}
