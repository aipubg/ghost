"""Checks Ghost's two Python helpers (ghost.py). Stops no program."""

import sys
from pathlib import Path

# Add the project root to sys.path
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import ghost


def test_system_monitor():
    print("\n--- 1. Testing system_monitor ---")
    res = ghost.system_monitor(limit=5)
    assert "CPU:" in res, "CPU info missing"
    assert "Memory:" in res, "Memory info missing"
    assert "Disk" in res, "Disk info missing"
    assert "Top Processes" in res or "Top Resource" in res, "Top processes missing"
    assert "System Idle Process" not in res, "idle time listed as a program"
    assert "memory ===" in res, "memory ranking missing"
    print("✓ system_monitor output verified:")
    print("\n".join(res.splitlines()[:6]))


def test_process_cleanup():
    print("\n--- 2. Testing process_cleanup ---")
    # Safe dry run / non-destructive check
    res = ghost.process_cleanup(target="non_existent_process_12345", force=False)
    assert "no matching or rogue processes found" in res or "Summary:" in res
    print(f"✓ process_cleanup response: {res.strip()}")

    # Memory limit check without force
    res_mem = ghost.process_cleanup(max_mem_mb=9999999.0, force=False)
    assert "no matching or rogue processes found" in res_mem or "Summary:" in res_mem
    print(f"✓ process_cleanup high threshold response: {res_mem.strip()}")


if __name__ == "__main__":
    test_system_monitor()
    test_process_cleanup()
    print("\nBoth helpers work.")
