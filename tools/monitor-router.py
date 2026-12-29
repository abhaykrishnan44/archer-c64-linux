#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Lightweight Mac-side router stability monitor (ping, HTTP, optional SSH)."""
import argparse
import csv
import json
import re
import signal
import statistics
import subprocess
import sys
import time
import urllib.request

STOP = False


def _stop(_sig, _frame):
    global STOP
    STOP = True


def ping_ms(host, timeout_s=2):
    t0 = time.monotonic()
    p = subprocess.run(
        ["ping", "-c", "1", "-W", str(int(timeout_s * 1000)), host],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        return None
    m = re.search(r"time=([0-9.]+)\s*ms", p.stdout)
    return float(m.group(1)) if m else round((time.monotonic() - t0) * 1000, 2)


def http_get_ms(url, timeout_s=5):
    t0 = time.monotonic()
    try:
        with urllib.request.urlopen(url, timeout=timeout_s) as r:
            r.read()
            return r.status, round((time.monotonic() - t0) * 1000, 2), ""
    except Exception as e:
        return 0, round((time.monotonic() - t0) * 1000, 2), str(e)[:80]


def http_post_ms(url, body=b"{}", timeout_s=5):
    t0 = time.monotonic()
    req = urllib.request.Request(
        url, data=body, headers={"X-A8": "1"}, method="POST"
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout_s) as r:
            r.read()
            return r.status, round((time.monotonic() - t0) * 1000, 2), ""
    except Exception as e:
        return 0, round((time.monotonic() - t0) * 1000, 2), str(e)[:80]


def ssh_stats(user, host, timeout_s=5):
    cmd = (
        "cat /proc/uptime; cat /proc/loadavg; "
        "grep -E '^MemAvailable:' /proc/meminfo; "
        "cat /proc/swaps; "
        "ps | grep '[a]8 '; "
        "a8 status"
    )
    p = subprocess.run(
        [
            "ssh",
            "-o",
            f"ConnectTimeout={timeout_s}",
            "-o",
            "BatchMode=yes",
            f"{user}@{host}",
            cmd,
        ],
        capture_output=True,
        text=True,
        timeout=timeout_s + 5,
    )
    if p.returncode != 0:
        return None
    out = p.stdout
    info = {}
    lines = out.splitlines()
    if lines:
        try:
            info["uptime_s"] = float(lines[0].split()[0])
        except Exception:
            pass
    if len(lines) > 1:
        info["load1"] = lines[1].split()[0]
    m = re.search(r"MemAvailable:\s+(\d+)", out)
    if m:
        info["mem_avail_kb"] = int(m.group(1))
    m = re.search(r"zram0\s+\S+\s+\d+\s+(\d+)", out)
    info["zram_used_kb"] = int(m.group(1)) if m else 0
    m = re.search(r"^\s*\d+\s+\S+\s+(\d+)\s+\S+\s+/sbin/a8 core\b", out, re.M)
    if m:
        info["rss_core_kb"] = int(m.group(1))
    m = re.search(r"^\s*\d+\s+\S+\s+(\d+)\s+\S+\s+/sbin/a8 web\b", out, re.M)
    if m:
        info["rss_web_kb"] = int(m.group(1))
    for l in reversed(lines):
        if l.startswith("200 {"):
            try:
                d = json.loads(l.split(" ", 1)[1])
                info["cpu_pct"] = d.get("cpu")
                info["conns"] = d.get("conns")
                info["fw"] = d.get("firewall")
                break
            except Exception:
                pass
    return info


def pct(vals, p):
    if not vals:
        return None
    s = sorted(vals)
    idx = min(len(s) - 1, max(0, int(round((p / 100.0) * (len(s) - 1)))))
    return s[idx]


def summarize(rows, label):
    pings = [r["ping_ms"] for r in rows if r["ping_ms"] is not None]
    gets = [r["get_ms"] for r in rows if r["get_code"] == 200]
    apis = [r["api_ms"] for r in rows if r["api_code"] == 200]
    ping_fail = sum(1 for r in rows if r["ping_ms"] is None)
    get_fail = sum(1 for r in rows if r["get_code"] != 200)
    api_fail = sum(1 for r in rows if r["api_code"] != 200)
    get_slow = sum(1 for r in rows if r["get_code"] == 200 and r["get_ms"] > 500)
    api_slow = sum(1 for r in rows if r["api_code"] == 200 and r["api_ms"] > 500)
    mems = [r["mem_avail_kb"] for r in rows if r["mem_avail_kb"] is not None]
    cpus = [r["cpu_pct"] for r in rows if r["cpu_pct"] is not None]
    webs = [r["rss_web_kb"] for r in rows if r["rss_web_kb"] is not None]
    upts = [r["uptime_s"] for r in rows if r["uptime_s"] is not None]
    reboots = sum(1 for a, b in zip(upts, upts[1:]) if b < a)
    print(f"\n=== Monitor Summary ({label}, {len(rows)} samples) ===", flush=True)

    def fmt(name, vals, fails, slow=None):
        if not vals:
            print(f"{name:12s}: NO OK SAMPLES (failures={fails})", flush=True)
            return
        extra = f", slow>500ms={slow}" if slow is not None else ""
        print(
            f"{name:12s}: min={min(vals):.1f} p50={pct(vals,50):.1f} "
            f"p95={pct(vals,95):.1f} p99={pct(vals,99):.1f} max={max(vals):.1f} ms "
            f"(failures={fails}{extra})",
            flush=True,
        )

    fmt("ping", pings, ping_fail)
    fmt("GET /", gets, get_fail, get_slow)
    fmt("POST hello", apis, api_fail, api_slow)
    if cpus:
        print(
            f"CPU %       : min={min(cpus)} avg={statistics.mean(cpus):.1f} max={max(cpus)}",
            flush=True,
        )
    if mems:
        print(
            f"MemAvail kB : first={mems[0]} last={mems[-1]} min={min(mems)} "
            f"max={max(mems)} delta={mems[-1]-mems[0]:+d}",
            flush=True,
        )
    if webs:
        print(
            f"a8 web RSS  : first={webs[0]} last={webs[-1]} max={max(webs)} kB",
            flush=True,
        )
    if upts:
        print(
            f"Uptime      : {upts[0]:.0f}s -> {upts[-1]:.0f}s (reboots={reboots})",
            flush=True,
        )


def main():
    ap = argparse.ArgumentParser(description="Monitor router health from Mac")
    ap.add_argument("--host", default="192.168.1.1")
    ap.add_argument("--user", default="root")
    ap.add_argument("--duration", type=int, default=3600)
    ap.add_argument("--interval", type=int, default=10)
    ap.add_argument("--ssh-every", type=int, default=3)
    ap.add_argument("--no-ssh", action="store_true")
    ap.add_argument("--csv", default="")
    args = ap.parse_args()

    signal.signal(signal.SIGINT, _stop)
    signal.signal(signal.SIGTERM, _stop)

    cols = [
        "ts",
        "ping_ms",
        "get_code",
        "get_ms",
        "api_code",
        "api_ms",
        "uptime_s",
        "load1",
        "cpu_pct",
        "mem_avail_kb",
        "zram_used_kb",
        "rss_core_kb",
        "rss_web_kb",
        "conns",
        "err",
    ]
    f = open(args.csv, "w", newline="") if args.csv else None
    wr = csv.DictWriter(f, fieldnames=cols) if f else None
    if wr:
        wr.writeheader()
        f.flush()

    rows = []
    t_start = time.monotonic()
    n = 0
    print(
        f"Monitoring http://{args.host}/ every {args.interval}s for {args.duration}s "
        f"(ssh every {args.ssh_every * args.interval}s)...",
        flush=True,
    )
    while not STOP and (time.monotonic() - t_start) < args.duration:
        loop_t0 = time.monotonic()
        ts = time.strftime("%Y-%m-%d %H:%M:%S")
        pm = ping_ms(args.host)
        gc, gm, ge = http_get_ms(f"http://{args.host}/")
        ac, am, ae = http_post_ms(f"http://{args.host}/api/hello")
        err = "; ".join(x for x in (ge, ae) if x)
        ss = {}
        if not args.no_ssh and (n % args.ssh_every == 0):
            try:
                ss = ssh_stats(args.user, args.host) or {}
            except Exception as e:
                err = "; ".join(x for x in (err, f"ssh:{str(e)[:40]}") if x)
        row = {
            "ts": ts,
            "ping_ms": pm,
            "get_code": gc,
            "get_ms": gm,
            "api_code": ac,
            "api_ms": am,
            "uptime_s": ss.get("uptime_s"),
            "load1": ss.get("load1", ""),
            "cpu_pct": ss.get("cpu_pct"),
            "mem_avail_kb": ss.get("mem_avail_kb"),
            "zram_used_kb": ss.get("zram_used_kb"),
            "rss_core_kb": ss.get("rss_core_kb"),
            "rss_web_kb": ss.get("rss_web_kb"),
            "conns": ss.get("conns"),
            "err": err,
        }
        rows.append(row)
        if wr:
            wr.writerow(row)
            f.flush()
        # Log anomalies immediately and print a heartbeat every 5 minutes (30 samples)
        if pm is None or gc != 200 or ac != 200 or gm > 500 or am > 500 or err:
            print(
                f"[{ts}] WARN ping={pm} get={gc}/{gm}ms api={ac}/{am}ms "
                f"cpu={row['cpu_pct']} mem={row['mem_avail_kb']} err={err}",
                flush=True,
            )
        elif n % 30 == 0:
            print(
                f"[{ts}] OK #{n+1} ping={pm}ms get={gm}ms api={am}ms "
                f"cpu={row['cpu_pct']}% mem={row['mem_avail_kb']}kB",
                flush=True,
            )
        n += 1
        sleep_s = args.interval - (time.monotonic() - loop_t0)
        if sleep_s > 0 and not STOP:
            time.sleep(sleep_s)

    if f:
        f.close()
    summarize(rows, args.host)


if __name__ == "__main__":
    main()
