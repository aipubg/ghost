"""Ghost's two Python helpers: what this PC is busy with, and stopping programs.

ghost.exe imports this file and calls `system_monitor` or `process_cleanup`
(run_python_helper in src/agent/tools.rs). Both need psutil.
"""
import os
import time

try:
    import psutil
    PSUTIL_AVAILABLE = True
except ImportError:
    PSUTIL_AVAILABLE = False

# ── Real-time System Monitoring (psutil) ──────────────────────────────────────
# Processes a cleanup never stops: Windows itself, its security software, and Ghost.
_PROTECTED_PROCESSES = {
    "system", "system idle process", "registry", "memory compression", "secure system",
    "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe",
    "lsaiso.exe", "svchost.exe", "dwm.exe", "fontdrvhost.exe", "sihost.exe", "ctfmon.exe",
    "explorer.exe", "spoolsv.exe", "audiodg.exe", "msmpeng.exe", "nissrv.exe",
    "securityhealthservice.exe", "ghost.exe",
}


def _cpu_sample(seconds: float = 0.5):
    """The whole PC's CPU % and each process's share of it over `seconds`, as Task Manager
    shows them. psutil's first reading of a process is always 0.0, so it takes two."""
    procs = []
    for p in psutil.process_iter(["pid"]):
        if p.info["pid"] == 0:  # "System Idle Process" is idle time, not a program
            continue
        try:
            p.cpu_percent(None)
            procs.append(p)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    psutil.cpu_percent(None)
    time.sleep(seconds)
    total = psutil.cpu_percent(None)
    cores = psutil.cpu_count(logical=True) or 1
    shares = {}
    for p in procs:
        try:
            shares[p.pid] = p.cpu_percent(None) / cores
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    return total, shares


def system_monitor(limit: int = 10) -> str:
    if not PSUTIL_AVAILABLE:
        return "psutil is not installed in this environment. Run: pip install psutil"
    try:
        limit = max(1, min(int(limit or 10), 50))
        cpu_pct, shares = _cpu_sample(0.5)
        cpu_count = psutil.cpu_count(logical=True)
        mem = psutil.virtual_memory()

        procs = []
        for p in psutil.process_iter(['pid', 'name', 'memory_info', 'status']):
            # "System Idle Process" is idle time, not a program; this check itself is not news.
            if p.info['pid'] in (0, os.getpid()):
                continue
            mem_info = p.info.get('memory_info')
            procs.append({
                "pid": p.info['pid'],
                "name": p.info.get('name') or "<unknown>",
                "cpu": shares.get(p.info['pid'], 0.0),
                "mem_mb": (mem_info.rss / (1024 * 1024)) if mem_info else 0.0,
                "status": p.info.get('status') or "",
            })

        gb = 1024 ** 3
        lines = [
            "=== System Resources ===",
            f"CPU: {cpu_pct}% across {cpu_count} logical cores",
            f"Memory: {mem.used / gb:.2f} GB / {mem.total / gb:.2f} GB ({mem.percent}% used, {mem.available / gb:.2f} GB free)",
        ]
        # Every drive, not only the one Ghost happens to run from.
        for part in psutil.disk_partitions(all=False):
            if "cdrom" in part.opts or not part.fstype:
                continue
            try:
                d = psutil.disk_usage(part.mountpoint)
            except OSError:
                continue
            drive = part.mountpoint.rstrip("\\") or part.mountpoint
            lines.append(f"Disk {drive} {d.used / gb:.2f} GB / {d.total / gb:.2f} GB ({d.percent}% used, {d.free / gb:.2f} GB free)")

        table = [f"{'PID':<8} {'Name':<28} {'CPU %':<8} {'RAM (MB)':<10} {'Status'}",
                 f"{'-'*8} {'-'*28} {'-'*8} {'-'*10} {'-'*10}"]

        def rows(items):
            return [f"{p['pid']:<8} {p['name'][:27]:<28} {p['cpu']:<8.1f} {p['mem_mb']:<10.1f} {p['status']}" for p in items]

        busy = sorted((p for p in procs if p['cpu'] >= 0.1), key=lambda x: x['cpu'], reverse=True)[:limit]
        lines += ["", "=== Top Resource Consuming Processes: CPU (share of the whole PC) ==="]
        lines += (table + rows(busy)) if busy else ["No program is using the CPU noticeably right now."]
        lines += ["", "=== Top Resource Consuming Processes: memory ==="]
        lines += table + rows(sorted(procs, key=lambda x: x['mem_mb'], reverse=True)[:limit])
        return "\n".join(lines)
    except Exception as e:
        return f"System monitor error: {e}"

# ── Automated Background Process Cleanup ──────────────────────────────────────
def process_cleanup(
    target: str = "",
    max_mem_mb: float = None,
    max_cpu: float = None,
    kill_orphans: bool = False,
    force: bool = False
) -> str:
    if not PSUTIL_AVAILABLE:
        return "psutil is not installed in this environment. Run: pip install psutil"

    target = (target or "").strip()
    want = target.lower()
    if not (target or max_mem_mb or max_cpu or kill_orphans):
        return "Nothing to clean: give a process name or PID, a memory or CPU limit, or kill_orphans."

    cleaned = []
    reclaimed_bytes = 0
    # Not conhost.exe: the program that opened a console often exits while the console
    # (and what runs in it) lives on, so a "dead parent" says nothing about it.
    orphan_names = {"chromedriver.exe", "msedgedriver.exe", "winappdriver.exe"}
    # CPU takes two readings: the first one psutil gives for a process is always 0.0.
    shares = _cpu_sample(0.5)[1] if max_cpu else {}
    me = os.getpid()
    ghost_pids = {g.info['pid'] for g in psutil.process_iter(['pid', 'name']) if (g.info.get('name') or "").lower() == "ghost.exe"}

    for p in psutil.process_iter(['pid', 'name', 'status', 'memory_info', 'ppid']):
        try:
            p_name = (p.info['name'] or "").lower()
            p_pid = p.info['pid']
            p_mem = (p.info['memory_info'].rss / (1024 * 1024)) if p.info.get('memory_info') else 0.0
            p_cpu = shares.get(p_pid, 0.0)

            # Windows itself, its security software and Ghost are never stopped.
            if p_pid in (0, 4, me) or p_name in _PROTECTED_PROCESSES:
                continue
            # A name or PID narrows every other rule to that program ("chrome over 500 MB"),
            # instead of adding every other program over the limit.
            # The whole program name ("chrome" or "chrome.exe"), not any name containing it:
            # "note" must not also stop notepad++ and OneNote.
            if target and not (p_name in (want, want + ".exe") or str(p_pid) == target):
                continue

            reasons = []
            if target and not (max_mem_mb or max_cpu or kill_orphans):
                reasons.append(f"matched filter '{target}'")
            # A limit with no name is for the user's programs, not the ones Ghost runs on
            # (its voice, its window, its plugins).
            ours = not target and p.info.get('ppid') in ghost_pids
            if max_mem_mb and not ours and p_mem > float(max_mem_mb):
                reasons.append(f"memory ({p_mem:.1f} MB) > limit ({max_mem_mb} MB)")
            if max_cpu and not ours and p_cpu > float(max_cpu):
                reasons.append(f"CPU ({p_cpu:.1f}%) > limit ({max_cpu}%)")
            if kill_orphans and p_name in orphan_names:
                try:
                    parent = psutil.Process(p.info['ppid'])
                    if not parent.is_running() or parent.status() == psutil.STATUS_ZOMBIE:
                        reasons.append("parent process is dead/zombie")
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    reasons.append("parent process no longer exists")

            if reasons:
                rss = p.info['memory_info'].rss if p.info.get('memory_info') else 0
                if force:
                    p.kill()
                else:
                    p.terminate()
                cleaned.append(f"• Terminated {p.info['name']} (PID {p_pid}): {', '.join(reasons)}")
                reclaimed_bytes += rss
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue

    if not cleaned:
        return "Cleanup protocol completed: no matching or rogue processes found."

    return (
        f"Cleanup Protocol Succeeded:\n" +
        "\n".join(cleaned) +
        f"\n\nReclaimed approximately {reclaimed_bytes / (1024 * 1024):.2f} MB of RAM."
    )
