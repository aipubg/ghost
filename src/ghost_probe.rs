//! Ghost probe: native system monitoring layer.
//!
//! Process and network probes built on native Windows APIs
//! — no kernel driver or admin rights required for
//! the read-only monitoring path:
//!
//! | Probe concept                       | Native equivalent used here                    |
//! |-------------------------------------|------------------------------------------------|
//! | process probe                       | ToolHelp32 snapshot + background poll          |
//! | network probe                       | GetExtendedTcpTable / GetExtendedUdpTable      |
//! | bind probe                          | IP Helper full connection table with PIDs      |
//! | probe maps                          | Arc<RwLock<HashMap>> + SQLite snapshot         |
//! | event output                        | tokio broadcast channel (ProbeEvent)            |
//! | socket state                        | per-connection state tracked in Map            |
//!
//! Exposes agent tools: `ghost_probe_process_list`, `ghost_probe_net_connections`,
//! `ghost_probe_watch_start`, `ghost_probe_watch_stop`, `ghost_probe_watch_events`,
//! `ghost_probe_resource_snapshot`, `ghost_probe_find_process`.

use anyhow::{bail, Context, Result};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, FALSE};
#[cfg(windows)]
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
#[cfg(windows)]
use windows::Win32::System::ProcessStatus::GetProcessMemoryInfo;
#[cfg(windows)]
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

// ── Data models ───────────────────────────────────────────────────────────────

/// A running process entry (mirrors ghost_probe process_create_notify_routine output).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessEntry {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub exe_path: String,
    pub threads: u32,
    pub memory_kb: u64,
    pub cpu_time_ms: u64,
    pub first_seen_ms: u64,
}

/// A TCP connection (mirrors ghost_probe sock_addr connect/accept context).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TcpConn {
    pub pid: u32,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub state: String,
}

/// A UDP endpoint (mirrors ghost_probe bind context).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UdpEndpoint {
    pub pid: u32,
    pub local_addr: String,
    pub local_port: u16,
}

/// An event fired by the background watcher (like bpf_perf_event_output).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeEvent {
    pub ts_ms: u64,
    pub kind: ProbeEventKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ProbeEventKind {
    ProcessCreated {
        pid: u32,
        name: String,
        exe_path: String,
    },
    ProcessExited {
        pid: u32,
        name: String,
    },
    NetConnNew {
        pid: u32,
        local: String,
        remote: String,
        proto: String,
    },
    NetConnClosed {
        pid: u32,
        local: String,
        remote: String,
    },
}

// ── Shared state (ghost_probe maps equivalent) ──────────────────────────────────────

struct MonitorState {
    processes: HashMap<u32, ProcessEntry>,
    tcp_conns: Vec<TcpConn>,
    udp_eps: Vec<UdpEndpoint>,
    events: Vec<ProbeEvent>, // ring buffer, capped at 2000
    last_snap: Instant,
}

static STATE: Lazy<Arc<RwLock<MonitorState>>> = Lazy::new(|| {
    Arc::new(RwLock::new(MonitorState {
        processes: HashMap::new(),
        tcp_conns: Vec::new(),
        udp_eps: Vec::new(),
        events: Vec::new(),
        last_snap: Instant::now() - Duration::from_secs(60),
    }))
});

static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn push_event(ev: ProbeEvent) {
    if let Ok(mut s) = STATE.write() {
        if s.events.len() >= 2000 {
            s.events.drain(..200);
        }
        s.events.push(ev);
    }
}

// ── Process snapshot (ghost_probe PROCESS_PROGRAM_TYPE equivalent) ──────────────────

/// Snapshot all running processes.
pub fn snapshot_processes() -> Result<Vec<ProcessEntry>> {
    #[cfg(not(windows))]
    return Ok(vec![]);

    #[cfg(windows)]
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .context("CreateToolhelp32Snapshot(PROCESS) failed")?;
        scopeguard::defer! { let _ = CloseHandle(snap); }

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        let mut procs = HashMap::new();
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szExeFile[..entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(260)],
                );
                let (exe_path, memory_kb, cpu_time_ms) = process_details(entry.th32ProcessID);

                procs.insert(
                    entry.th32ProcessID,
                    ProcessEntry {
                        pid: entry.th32ProcessID,
                        ppid: entry.th32ParentProcessID,
                        name: name.clone(),
                        exe_path,
                        threads: entry.cntThreads,
                        memory_kb,
                        cpu_time_ms,
                        first_seen_ms: now_ms(),
                    },
                );

                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }

        Ok(procs.into_values().collect())
    }
}

#[cfg(windows)]
unsafe fn process_details(pid: u32) -> (String, u64, u64) {
    use windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS;
    let path_flags = PROCESS_NAME_FORMAT(0);

    let handle = OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
        FALSE,
        pid,
    );
    let Ok(h) = handle else {
        return (String::new(), 0, 0);
    };
    scopeguard::defer! { let _ = CloseHandle(h); }

    // Executable path
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let exe_path = if QueryFullProcessImageNameW(
        h,
        path_flags,
        windows::core::PWSTR(buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok()
    {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    };

    // Memory
    let mut pmc = PROCESS_MEMORY_COUNTERS::default();
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let memory_kb = if GetProcessMemoryInfo(h, &mut pmc, pmc.cb).is_ok() {
        (pmc.WorkingSetSize / 1024) as u64
    } else {
        0
    };

    // CPU time (kernel + user)
    let (mut creation, mut exit, mut kernel, mut user) = (
        windows::Win32::Foundation::FILETIME::default(),
        windows::Win32::Foundation::FILETIME::default(),
        windows::Win32::Foundation::FILETIME::default(),
        windows::Win32::Foundation::FILETIME::default(),
    );
    let cpu_time_ms =
        if GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user).is_ok() {
            let k = (kernel.dwHighDateTime as u64) << 32 | kernel.dwLowDateTime as u64;
            let u = (user.dwHighDateTime as u64) << 32 | user.dwLowDateTime as u64;
            (k + u) / 10_000 // 100-ns units → ms
        } else {
            0
        };

    (exe_path, memory_kb, cpu_time_ms)
}

// ── Network snapshot (ghost_probe XDP / sock_addr / bind equivalent) ────────────────

/// All current TCP connections with PIDs.
pub fn snapshot_tcp() -> Result<Vec<TcpConn>> {
    #[cfg(not(windows))]
    return Ok(vec![]);

    #[cfg(windows)]
    {
        use std::net::{Ipv4Addr, Ipv6Addr};
        use windows::Win32::NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
            TCP_TABLE_OWNER_PID_ALL,
        };
        use windows::Win32::Networking::WinSock::AF_INET;

        // TCP v4
        let mut v4_buf: Vec<u8> = vec![0u8; 65536];
        let mut size = v4_buf.len() as u32;
        unsafe {
            let _ = GetExtendedTcpTable(
                Some(v4_buf.as_mut_ptr() as *mut _),
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            );
        }
        let mut conns = Vec::new();
        unsafe {
            let table = &*(v4_buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            let rows =
                std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
            for row in rows {
                conns.push(TcpConn {
                    pid: row.dwOwningPid,
                    local_addr: Ipv4Addr::from(u32::from_be(row.dwLocalAddr)).to_string(),
                    local_port: u16::from_be(row.dwLocalPort as u16),
                    remote_addr: Ipv4Addr::from(u32::from_be(row.dwRemoteAddr)).to_string(),
                    remote_port: u16::from_be(row.dwRemotePort as u16),
                    state: tcp_state_name(row.dwState),
                });
            }
        }

        // TCP v6 — using AF_INET6
        use windows::Win32::Networking::WinSock::AF_INET6;
        let mut v6_buf: Vec<u8> = vec![0u8; 131072];
        let mut size6 = v6_buf.len() as u32;
        unsafe {
            let _ = GetExtendedTcpTable(
                Some(v6_buf.as_mut_ptr() as *mut _),
                &mut size6,
                false,
                AF_INET6.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            );
            let table6 = &*(v6_buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
            let rows6 =
                std::slice::from_raw_parts(table6.table.as_ptr(), table6.dwNumEntries as usize);
            for row in rows6 {
                let la = Ipv6Addr::from(row.ucLocalAddr);
                let ra = Ipv6Addr::from(row.ucRemoteAddr);
                conns.push(TcpConn {
                    pid: row.dwOwningPid,
                    local_addr: la.to_string(),
                    local_port: u16::from_be(row.dwLocalPort as u16),
                    remote_addr: ra.to_string(),
                    remote_port: u16::from_be(row.dwRemotePort as u16),
                    state: tcp_state_name(row.dwState),
                });
            }
        }

        Ok(conns)
    }
}

/// All current UDP endpoints with PIDs.
pub fn snapshot_udp() -> Result<Vec<UdpEndpoint>> {
    #[cfg(not(windows))]
    return Ok(vec![]);

    #[cfg(windows)]
    {
        use std::net::Ipv4Addr;
        use windows::Win32::NetworkManagement::IpHelper::{
            GetExtendedUdpTable, MIB_UDP6TABLE_OWNER_PID, MIB_UDPTABLE_OWNER_PID,
            UDP_TABLE_OWNER_PID,
        };
        use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

        let mut v4_buf: Vec<u8> = vec![0u8; 65536];
        let mut size = v4_buf.len() as u32;
        unsafe {
            let _ = GetExtendedUdpTable(
                Some(v4_buf.as_mut_ptr() as *mut _),
                &mut size,
                false,
                AF_INET.0 as u32,
                UDP_TABLE_OWNER_PID,
                0,
            );
        }
        let mut eps = Vec::new();
        unsafe {
            let table = &*(v4_buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID);
            let rows =
                std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
            for row in rows {
                eps.push(UdpEndpoint {
                    pid: row.dwOwningPid,
                    local_addr: Ipv4Addr::from(u32::from_be(row.dwLocalAddr)).to_string(),
                    local_port: u16::from_be(row.dwLocalPort as u16),
                });
            }
        }

        // UDP v6
        let mut v6_buf: Vec<u8> = vec![0u8; 131072];
        let mut size6 = v6_buf.len() as u32;
        unsafe {
            let _ = GetExtendedUdpTable(
                Some(v6_buf.as_mut_ptr() as *mut _),
                &mut size6,
                false,
                AF_INET6.0 as u32,
                UDP_TABLE_OWNER_PID,
                0,
            );
            let table6 = &*(v6_buf.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID);
            let rows6 =
                std::slice::from_raw_parts(table6.table.as_ptr(), table6.dwNumEntries as usize);
            for row in rows6 {
                let la = std::net::Ipv6Addr::from(row.ucLocalAddr);
                eps.push(UdpEndpoint {
                    pid: row.dwOwningPid,
                    local_addr: la.to_string(),
                    local_port: u16::from_be(row.dwLocalPort as u16),
                });
            }
        }

        Ok(eps)
    }
}

fn tcp_state_name(state: u32) -> String {
    match state {
        1 => "CLOSED",
        2 => "LISTEN",
        3 => "SYN_SENT",
        4 => "SYN_RCVD",
        5 => "ESTABLISHED",
        6 => "FIN_WAIT1",
        7 => "FIN_WAIT2",
        8 => "CLOSE_WAIT",
        9 => "CLOSING",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "UNKNOWN",
    }
    .into()
}

// ── Background watcher (like ghost_probe program attachment) ────────────────────────

/// Start the background monitoring worker.
/// Polls processes + connections at ~1 s intervals and emits ProbeEvents.
pub fn start_watcher() {
    if WATCHER_RUNNING.swap(true, Ordering::SeqCst) {
        return; // already running
    }
    std::thread::Builder::new()
        .name("ghost-probe-watch".into())
        .spawn(watcher_loop)
        .expect("spawn ghost-probe-watch");
}

/// Stop the background watcher.
pub fn stop_watcher() {
    WATCHER_RUNNING.store(false, Ordering::SeqCst);
}

/// True while the watcher thread is running.
pub fn watcher_running() -> bool {
    WATCHER_RUNNING.load(Ordering::SeqCst)
}

fn watcher_loop() {
    let mut prev_pids: HashMap<u32, String> = HashMap::new();
    let mut prev_conns: Vec<(u32, String, String)> = Vec::new(); // (pid, local, remote)
    let interval = Duration::from_secs(1);

    while WATCHER_RUNNING.load(Ordering::SeqCst) {
        let ts = now_ms();

        // ── Processes ──
        if let Ok(procs) = snapshot_processes() {
            let cur_pids: HashMap<u32, String> =
                procs.iter().map(|p| (p.pid, p.name.clone())).collect();

            // Created
            for (pid, name) in &cur_pids {
                if !prev_pids.contains_key(pid) {
                    let exe = procs
                        .iter()
                        .find(|p| p.pid == *pid)
                        .map(|p| p.exe_path.clone())
                        .unwrap_or_default();
                    push_event(ProbeEvent {
                        ts_ms: ts,
                        kind: ProbeEventKind::ProcessCreated {
                            pid: *pid,
                            name: name.clone(),
                            exe_path: exe,
                        },
                    });
                }
            }
            // Exited
            for (pid, name) in &prev_pids {
                if !cur_pids.contains_key(pid) {
                    push_event(ProbeEvent {
                        ts_ms: ts,
                        kind: ProbeEventKind::ProcessExited {
                            pid: *pid,
                            name: name.clone(),
                        },
                    });
                }
            }
            prev_pids = cur_pids;

            // Update shared map
            if let Ok(mut st) = STATE.write() {
                st.processes = procs.into_iter().map(|p| (p.pid, p)).collect();
                st.last_snap = Instant::now();
            }
        }

        // ── TCP connections ──
        if let Ok(tcp) = snapshot_tcp() {
            let cur_conns: Vec<(u32, String, String)> = tcp
                .iter()
                .filter(|c| c.state == "ESTABLISHED")
                .map(|c| {
                    (
                        c.pid,
                        format!("{}:{}", c.local_addr, c.local_port),
                        format!("{}:{}", c.remote_addr, c.remote_port),
                    )
                })
                .collect();

            for (pid, local, remote) in &cur_conns {
                if !prev_conns
                    .iter()
                    .any(|(p, l, r)| p == pid && l == local && r == remote)
                {
                    push_event(ProbeEvent {
                        ts_ms: ts,
                        kind: ProbeEventKind::NetConnNew {
                            pid: *pid,
                            local: local.clone(),
                            remote: remote.clone(),
                            proto: "TCP".into(),
                        },
                    });
                }
            }
            for (pid, local, remote) in &prev_conns {
                if !cur_conns
                    .iter()
                    .any(|(p, l, r)| p == pid && l == local && r == remote)
                {
                    push_event(ProbeEvent {
                        ts_ms: ts,
                        kind: ProbeEventKind::NetConnClosed {
                            pid: *pid,
                            local: local.clone(),
                            remote: remote.clone(),
                        },
                    });
                }
            }
            prev_conns = cur_conns;

            if let Ok(mut st) = STATE.write() {
                st.tcp_conns = tcp;
            }
        }

        if let Ok(udp) = snapshot_udp() {
            if let Ok(mut st) = STATE.write() {
                st.udp_eps = udp;
            }
        }

        std::thread::sleep(interval);
    }
}

// ── Public query functions (agent tool backends) ──────────────────────────────

/// Full process list from the last snapshot (or a fresh one if >5 s stale).
pub fn process_list() -> Result<Vec<ProcessEntry>> {
    let stale = STATE
        .read()
        .map(|s| s.last_snap.elapsed() > Duration::from_secs(5))
        .unwrap_or(true);
    if stale {
        let procs = snapshot_processes()?;
        if let Ok(mut st) = STATE.write() {
            st.processes = procs.iter().map(|p| (p.pid, p.clone())).collect();
            st.last_snap = Instant::now();
        }
        return Ok(procs);
    }
    Ok(STATE.read().unwrap().processes.values().cloned().collect())
}

/// Find processes whose name or path contains `query` (case-insensitive).
pub fn find_process(query: &str) -> Result<Vec<ProcessEntry>> {
    let q = query.to_ascii_lowercase();
    let all = process_list()?;
    Ok(all
        .into_iter()
        .filter(|p| {
            p.name.to_ascii_lowercase().contains(&q) || p.exe_path.to_ascii_lowercase().contains(&q)
        })
        .collect())
}

/// Current TCP + UDP network connections.
pub fn net_connections() -> Result<serde_json::Value> {
    let tcp = snapshot_tcp()?;
    let udp = snapshot_udp()?;
    Ok(serde_json::json!({ "tcp": tcp, "udp": udp }))
}

/// Last `n` watcher events (like bpf_perf_event_output drain).
pub fn recent_events(n: usize) -> Vec<ProbeEvent> {
    STATE
        .read()
        .map(|s| {
            let ev = &s.events;
            ev.iter()
                .rev()
                .take(n)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        })
        .unwrap_or_default()
}

/// Resource snapshot: top processes by memory, plus net summary.
pub fn resource_snapshot() -> Result<serde_json::Value> {
    let mut procs = process_list()?;
    procs.sort_by(|a, b| b.memory_kb.cmp(&a.memory_kb));
    let top = procs.into_iter().take(20).collect::<Vec<_>>();
    let tcp_count = STATE.read().map(|s| s.tcp_conns.len()).unwrap_or(0);
    let udp_count = STATE.read().map(|s| s.udp_eps.len()).unwrap_or(0);
    Ok(serde_json::json!({
        "top_processes_by_memory": top,
        "tcp_connections": tcp_count,
        "udp_endpoints":   udp_count,
        "watcher_active":  watcher_running(),
    }))
}

// ── Agent tool specs & dispatch ───────────────────────────────────────────────

use crate::agent::provider::ToolSpec;
use serde_json::{json, Value};

fn s(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}

pub fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec { name: "ghost_probe_process_list".into(),
            description: "List all running processes with PID, name, path, memory and CPU time.".into(),
            input_schema: json!({ "type": "object", "properties": {
                "filter": s("Optional name/path substring to filter by")
            }, "required": [] }) },
        ToolSpec { name: "ghost_probe_net_connections".into(),
            description: "List current TCP connections and UDP endpoints with PIDs.".into(),
            input_schema: json!({ "type": "object", "properties": {
                "pid": { "type": "integer", "description": "Filter by PID (optional)" },
                "state": s("TCP state filter, e.g. ESTABLISHED (optional)")
            }, "required": [] }) },
        ToolSpec { name: "ghost_probe_watch_start".into(),
            description: "Start the background process/network watcher (fires events for new processes and connections).".into(),
            input_schema: json!({ "type": "object", "properties": {}, "required": [] }) },
        ToolSpec { name: "ghost_probe_watch_stop".into(),
            description: "Stop the background watcher.".into(),
            input_schema: json!({ "type": "object", "properties": {}, "required": [] }) },
        ToolSpec { name: "ghost_probe_watch_events".into(),
            description: "Return the most recent process/network events from the watcher (like bpf_perf_event_output).".into(),
            input_schema: json!({ "type": "object", "properties": {
                "last_n": { "type": "integer", "description": "Number of events (default 50)" }
            }, "required": [] }) },
        ToolSpec { name: "ghost_probe_resource_snapshot".into(),
            description: "Top processes by memory usage plus network connection counts.".into(),
            input_schema: json!({ "type": "object", "properties": {}, "required": [] }) },
        ToolSpec { name: "ghost_probe_find_process".into(),
            description: "Find running processes by name or path substring.".into(),
            input_schema: json!({ "type": "object", "properties": {
                "query": s("Name or path substring to search for")
            }, "required": ["query"] }) },
    ]
}

pub fn dispatch(tool: &str, input: &Value) -> Result<String> {
    match tool {
        "ghost_probe_process_list" => {
            let filter = input["filter"].as_str().unwrap_or("").trim();
            let procs = if filter.is_empty() {
                process_list()?
            } else {
                find_process(filter)?
            };
            if procs.is_empty() {
                return Ok("No processes found.".into());
            }
            let lines: Vec<String> = procs
                .iter()
                .map(|p| {
                    format!(
                        "PID {:6}  {:7} KB  {:6} ms CPU  {:30}  {}",
                        p.pid, p.memory_kb, p.cpu_time_ms, p.name, p.exe_path
                    )
                })
                .collect();
            Ok(format!("{} processes:\n{}", lines.len(), lines.join("\n")))
        }

        "ghost_probe_net_connections" => {
            let pid_filter = input["pid"].as_u64().map(|v| v as u32);
            let state_filter = input["state"].as_str().map(|s| s.to_ascii_uppercase());
            let val = net_connections()?;
            let mut tcp: Vec<TcpConn> = serde_json::from_value(val["tcp"].clone())?;
            let udp: Vec<UdpEndpoint> = serde_json::from_value(val["udp"].clone())?;
            if let Some(pid) = pid_filter {
                tcp.retain(|c| c.pid == pid);
            }
            if let Some(ref st) = state_filter {
                tcp.retain(|c| c.state == *st);
            }
            let tcp_lines: Vec<String> = tcp
                .iter()
                .map(|c| {
                    format!(
                        "TCP  PID {:6}  {} → {}  [{}]",
                        c.pid,
                        format!("{}:{}", c.local_addr, c.local_port),
                        format!("{}:{}", c.remote_addr, c.remote_port),
                        c.state
                    )
                })
                .collect();
            let udp_lines: Vec<String> = udp
                .iter()
                .take(50)
                .map(|e| format!("UDP  PID {:6}  {}:{}", e.pid, e.local_addr, e.local_port))
                .collect();
            Ok(format!(
                "TCP ({}):\n{}\nUDP ({}):\n{}",
                tcp_lines.len(),
                tcp_lines.join("\n"),
                udp.len(),
                udp_lines.join("\n")
            ))
        }

        "ghost_probe_watch_start" => {
            start_watcher();
            Ok("Probe watcher started. Use ghost_probe_watch_events to read events.".into())
        }

        "ghost_probe_watch_stop" => {
            stop_watcher();
            Ok("Watcher stopped.".into())
        }

        "ghost_probe_watch_events" => {
            let n = input["last_n"].as_u64().unwrap_or(50) as usize;
            let events = recent_events(n.min(500));
            if events.is_empty() {
                return Ok("No events yet. Use ghost_probe_watch_start first.".into());
            }
            let lines: Vec<String> = events
                .iter()
                .map(|e| match &e.kind {
                    ProbeEventKind::ProcessCreated { pid, name, .. } => {
                        format!("[+PROC] PID {pid}  {name}")
                    }
                    ProbeEventKind::ProcessExited { pid, name } => {
                        format!("[-PROC] PID {pid}  {name}")
                    }
                    ProbeEventKind::NetConnNew {
                        pid,
                        local,
                        remote,
                        proto,
                    } => format!("[+NET]  PID {pid}  {proto}  {local} → {remote}"),
                    ProbeEventKind::NetConnClosed { pid, local, remote } => {
                        format!("[-NET]  PID {pid}  {local} → {remote}")
                    }
                })
                .collect();
            Ok(format!("{} events:\n{}", lines.len(), lines.join("\n")))
        }

        "ghost_probe_resource_snapshot" => {
            let snap = resource_snapshot()?;
            Ok(serde_json::to_string_pretty(&snap)?)
        }

        "ghost_probe_find_process" => {
            let query = input["query"].as_str().unwrap_or("").trim();
            if query.is_empty() {
                bail!("`query` required");
            }
            let procs = find_process(query)?;
            if procs.is_empty() {
                return Ok(format!("No process matching '{query}'."));
            }
            Ok(procs
                .iter()
                .map(|p| {
                    format!(
                        "PID {:6}  PPID {:6}  {:7} KB  {}  {}",
                        p.pid, p.ppid, p.memory_kb, p.name, p.exe_path
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }

        _ => bail!("unknown ghost_probe tool: {tool}"),
    }
}
