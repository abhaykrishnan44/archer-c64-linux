#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Multi-device router soak test: concurrent HTTP/API, DNS/Adblock queries, ping, and SSH telemetry."""
import argparse
import concurrent.futures
import csv
import json
import random
import re
import signal
import socket
import statistics
import struct
import subprocess
import time
import urllib.request

STOP = False

NORMAL_DOMAINS = [
    "example.com",
    "cloudflare.com",
    "github.com",
    "wikipedia.org",
    "kernel.org",
    "rust-lang.org",
]
AD_DOMAINS = [
    "doubleclick.net",
    "googlesyndication.com",
    "google-analytics.com",
    "adservice.google.com",
    "ads.yahoo.com",
    "pagead2.googlesyndication.com",
]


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


def http_req(url, post=False, timeout_s=5):
    t0 = time.monotonic()
    try:
        if post:
            req = urllib.request.Request(
                url, data=b"{}", headers={"X-A8": "1"}, method="POST"
            )
        else:
            req = urllib.request.Request(url)
        with urllib.request.urlopen(req, timeout=timeout_s) as r:
            r.read()
            return r.status, round((time.monotonic() - t0) * 1000, 2)
    except Exception:
        return 0, round((time.monotonic() - t0) * 1000, 2)


def dns_query(server, domain, timeout_s=2.0):
    """Send a UDP A query; return (ok, blocked, rtt_ms)."""
    tid = random.randint(0, 65535)
    q = struct.pack(">HHHHHH", tid, 0x0100, 1, 0, 0, 0)
    for label in domain.split("."):
        q += bytes([len(label)]) + label.encode("ascii")
    q += b"\x00\x00\x01\x00\x01"
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(timeout_s)
    t0 = time.monotonic()
    try:
        s.sendto(q, (server, 53))
        data, _ = s.recvfrom(512)
        rtt = round((time.monotonic() - t0) * 1000, 2)
        if len(data) < 12:
            return False, False, rtt
        rcode = data[3] & 0x0F
        ancount = struct.unpack(">H", data[6:8])[0]
        if rcode == 3:
            return True, True, rtt
        # Check for 0.0.0.0 block response
        blocked = b"\x00\x01\x00\x01" in data[12:] and data.endswith(b"\x00\x04\x00\x00\x00\x00")
        return ancount > 0 or rcode == 0, blocked, rtt
    except Exception:
        return False, False, round((time.monotonic() - t0) * 1000, 2)
    finally:
        s.close()


def ssh_stats(user, host, timeout_s=5):
    cmd = (
        "cat /proc/uptime; cat /proc/loadavg; "
        "grep -E '^MemAvailable:' /proc/meminfo; "
        "cat /proc/swaps; "
        "ps | grep -E '[a]8 |[d]nsmasq'; "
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
                dns = d.get("dns") or {}
                info["dns_names"] = dns.get("names")
                info["dns_blocked"] = dns.get("blocked")
                info["dns_tls"] = dns.get("tls")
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


def main():
    ap = argparse.ArgumentParser(description="Multi-device router soak test")
    ap.add_argument("--host", default="192.168.5.1")
    ap.add_argument("--user", default="root")
    ap.add_argument("--duration", type=int, default=3600)
    ap.add_argument("--interval", type=int, default=10)
    ap.add_argument("--clients", type=int, default=4, help="Concurrent HTTP/API workers")
    ap.add_argument("--dns-burst", type=int, default=6, help="DNS queries per cycle (0 to disable)")
    ap.add_argument("--ssh-every", type=int, default=3)
    ap.add_argument("--csv", default="soak-results.csv")
    args = ap.parse_args()

    signal.signal(signal.SIGINT, _stop)
    signal.signal(signal.SIGTERM, _stop)

    cols = [
        "ts", "ping_ms", "http_ok", "http_fail", "http_max_ms", "http_slow",
        "dns_ok", "dns_fail", "dns_ad_blocked", "dns_ad_total", "dns_max_ms",
        "uptime_s", "load1", "cpu_pct", "mem_avail_kb", "zram_used_kb",
        "rss_core_kb", "rss_web_kb", "conns", "dns_names", "dns_tls",
    ]
    rows = []
    all_http, all_dns = [], []
    t_start = time.monotonic()
    n = 0

    with open(args.csv, "w", newline="") as f:
        wr = csv.DictWriter(f, fieldnames=cols)
        wr.writeheader()
        f.flush()
        print(
            f"Soak testing http://{args.host}/ for {args.duration}s "
            f"(every {args.interval}s, {args.clients} HTTP workers, {args.dns_burst} DNS/cycle)...",
            flush=True,
        )
        while not STOP and (time.monotonic() - t_start) < args.duration:
            t0 = time.monotonic()
            ts = time.strftime("%Y-%m-%d %H:%M:%S")
            pm = ping_ms(args.host)

            # Simulate multiple browser/app clients hitting static + API endpoints concurrently
            targets = [
                (f"http://{args.host}/", False),
                (f"http://{args.host}/app.js", False),
                (f"http://{args.host}/app.css", False),
                (f"http://{args.host}/api/hello", True),
            ]
            work = [targets[i % len(targets)] for i in range(args.clients)]
            with concurrent.futures.ThreadPoolExecutor(max_workers=args.clients) as ex:
                hres = list(ex.map(lambda t: http_req(t[0], t[1]), work))
            h_ok = sum(1 for c, _ in hres if c == 200)
            h_fail = len(hres) - h_ok
            h_ms = [ms for _, ms in hres]
            h_slow = sum(1 for c, ms in hres if c == 200 and ms > 500)
            all_http.extend(ms for c, ms in hres if c == 200)

            # DNS + Adblock burst
            d_ok = d_fail = ad_blk = ad_tot = 0
            d_ms = []
            if args.dns_burst > 0:
                doms = [
                    random.choice(AD_DOMAINS if i % 2 else NORMAL_DOMAINS)
                    for i in range(args.dns_burst)
                ]
                with concurrent.futures.ThreadPoolExecutor(max_workers=min(4, args.dns_burst)) as ex:
                    dres = list(ex.map(lambda d: (d, dns_query(args.host, d)), doms))
                for d, (ok, blk, rtt) in dres:
                    d_ms.append(rtt)
                    if ok:
                        d_ok += 1
                        all_dns.append(rtt)
                    else:
                        d_fail += 1
                    if d in AD_DOMAINS:
                        ad_tot += 1
                        if blk:
                            ad_blk += 1

            ss = {}
            if n % args.ssh_every == 0:
                try:
                    ss = ssh_stats(args.user, args.host) or {}
                except Exception:
                    pass

            row = {
                "ts": ts,
                "ping_ms": pm,
                "http_ok": h_ok,
                "http_fail": h_fail,
                "http_max_ms": max(h_ms) if h_ms else "",
                "http_slow": h_slow,
                "dns_ok": d_ok,
                "dns_fail": d_fail,
                "dns_ad_blocked": ad_blk,
                "dns_ad_total": ad_tot,
                "dns_max_ms": max(d_ms) if d_ms else "",
                "uptime_s": ss.get("uptime_s"),
                "load1": ss.get("load1", ""),
                "cpu_pct": ss.get("cpu_pct"),
                "mem_avail_kb": ss.get("mem_avail_kb"),
                "zram_used_kb": ss.get("zram_used_kb"),
                "rss_core_kb": ss.get("rss_core_kb"),
                "rss_web_kb": ss.get("rss_web_kb"),
                "conns": ss.get("conns"),
                "dns_names": ss.get("dns_names"),
                "dns_tls": ss.get("dns_tls"),
            }
            rows.append(row)
            wr.writerow(row)
            f.flush()

            if pm is None or h_fail > 0 or h_slow > 0 or d_fail > 0:
                print(
                    f"[{ts}] WARN ping={pm} http={h_ok}/{len(hres)} max={max(h_ms):.0f}ms "
                    f"dns={d_ok}/{d_ok+d_fail} adblk={ad_blk}/{ad_tot} "
                    f"cpu={row['cpu_pct']} mem={row['mem_avail_kb']}",
                    flush=True,
                )
            elif n % 30 == 0:
                print(
                    f"[{ts}] OK #{n+1} ping={pm}ms http_max={max(h_ms):.1f}ms "
                    f"dns_max={max(d_ms) if d_ms else 0:.1f}ms adblk={ad_blk}/{ad_tot} "
                    f"cpu={row['cpu_pct']}% mem={row['mem_avail_kb']}kB names={row['dns_names']}",
                    flush=True,
                )
            n += 1
            rem = args.interval - (time.monotonic() - t0)
            if rem > 0 and not STOP:
                time.sleep(rem)

    pings = [r["ping_ms"] for r in rows if r["ping_ms"] is not None]
    mems = [r["mem_avail_kb"] for r in rows if r["mem_avail_kb"] is not None]
    cpus = [r["cpu_pct"] for r in rows if r["cpu_pct"] is not None]
    webs = [r["rss_web_kb"] for r in rows if r["rss_web_kb"] is not None]
    upts = [r["uptime_s"] for r in rows if r["uptime_s"] is not None]
    h_fails = sum(r["http_fail"] for r in rows)
    h_slows = sum(r["http_slow"] for r in rows)
    d_fails = sum(r["dns_fail"] for r in rows)
    ad_b = sum(r["dns_ad_blocked"] for r in rows)
    ad_t = sum(r["dns_ad_total"] for r in rows)
    reboots = sum(1 for a, b in zip(upts, upts[1:]) if b < a)

    print(f"\n=== Soak Test Summary ({args.host}, {len(rows)} cycles) ===")
    if pings:
        print(f"ping        : min={min(pings):.1f} p50={pct(pings,50):.1f} p95={pct(pings,95):.1f} max={max(pings):.1f} ms (loss={sum(1 for r in rows if r['ping_ms'] is None)})")
    if all_http:
        print(f"HTTP/API    : p50={pct(all_http,50):.1f} p95={pct(all_http,95):.1f} p99={pct(all_http,99):.1f} max={max(all_http):.1f} ms (fails={h_fails}, slow>500ms={h_slows})")
    if all_dns:
        print(f"DNS         : p50={pct(all_dns,50):.1f} p95={pct(all_dns,95):.1f} p99={pct(all_dns,99):.1f} max={max(all_dns):.1f} ms (fails={d_fails}, ad_blocked={ad_b}/{ad_t})")
    if cpus:
        print(f"CPU %       : min={min(cpus)} avg={statistics.mean(cpus):.1f} max={max(cpus)}")
    if mems:
        print(f"MemAvail kB : first={mems[0]} last={mems[-1]} min={min(mems)} max={max(mems)} delta={mems[-1]-mems[0]:+d}")
    if webs:
        print(f"a8 web RSS  : first={webs[0]} last={webs[-1]} max={max(webs)} kB")
    if upts:
        print(f"Uptime      : {upts[0]:.0f}s -> {upts[-1]:.0f}s (reboots={reboots})")
    print(f"CSV saved   : {args.csv}")


if __name__ == "__main__":
    main()
