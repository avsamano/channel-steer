"""channel-steer: sits between Jellyfin and Dispatcharr's HDHomeRun output.

It serves Dispatcharr's lineup with stream links pointing at itself. When one is
opened it answers with a redirect to Dispatcharr: normally the same channel, or
an already-active channel showing the same broadcast. Video never passes through.
"""
import collections
import html
import json
import logging
import os
import re
import threading
import time
import urllib.error
import urllib.request
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

from .matcher import Listing, matchup, norm, same_broadcast

log = logging.getLogger("channel-steer")
STREAM = re.compile(r"^/proxy/ts/stream/([0-9a-fA-F-]{36})/?$")
JOINABLE = {"active", "waiting_for_clients", "connecting", "initializing", "buffering"}


def setting(name, default=""):
    """Blank counts as unset, since Docker apps often pass empty variables."""
    return os.environ.get(name, "").strip() or default


def flag(name, default):
    return setting(name, default).lower() in ("1", "true", "yes", "on")


class Config:
    def __init__(self):
        self.internal = setting("DISPATCHARR_URL").rstrip("/")
        if not self.internal:
            raise SystemExit("DISPATCHARR_URL isn't set. Use Dispatcharr's address, like http://my-server:9191")
        if not self.internal.startswith(("http://", "https://")):
            raise SystemExit("DISPATCHARR_URL must start with http:// or https://")
        self.public = setting("DISPATCHARR_PUBLIC_URL", self.internal).rstrip("/")
        self.api_key = setting("DISPATCHARR_API_KEY")
        self.mode = setting("MODE", "log").lower()
        if self.mode not in ("log", "steer"):
            raise SystemExit("MODE must be 'log' or 'steer'")
        self.lineup_path = "/" + setting("LINEUP_PATH", "/hdhr/lineup.json").lstrip("/")
        self.tolerance = int(setting("START_TOLERANCE_MINUTES", "75"))
        self.separate_4k = flag("SEPARATE_4K", "true")
        self.match_shows = flag("MATCH_SHOWS", "true")
        self.override = int(setting("OVERRIDE_SECONDS", "120"))
        self.never = [norm(x) for x in setting("NEVER_STEER").split(",") if norm(x)]
        self.timeout = float(setting("LOOKUP_TIMEOUT", "3"))
        self.port = int(setting("PORT", "9292"))
        self.data = setting("DATA_DIR", "/data")


class Dispatcharr:
    def __init__(self, cfg):
        self.cfg = cfg
        self.names, self.names_at = {}, 0

    def call(self, path, body=None, timeout=None):
        req = urllib.request.Request(self.cfg.internal + path,
                                     data=None if body is None else json.dumps(body).encode())
        req.add_header("Accept", "application/json")
        if body is not None:
            req.add_header("Content-Type", "application/json")
        if path.startswith(("/api/", "/proxy/")) and self.cfg.api_key:
            req.add_header("X-API-Key", self.cfg.api_key)
        with urllib.request.urlopen(req, timeout=timeout or self.cfg.timeout) as res:
            return json.load(res)

    def learn(self, lineup):
        found = {}
        for ch in lineup:
            m = STREAM.match(urlsplit(ch.get("URL", "")).path)
            if m:
                found[m.group(1).lower()] = ch.get("GuideName") or ""
        self.names, self.names_at = found, time.time()

    def lineup(self, wanted):
        age = time.time() - self.names_at
        if age > 3600 or (wanted not in self.names and age > 60):
            self.learn(self.call(self.cfg.lineup_path))
        return self.names

    def active(self):
        out = {}
        for ch in self.call("/proxy/ts/status").get("channels", []):
            try:
                cid = str(uuid.UUID(ch["channel_id"]))
            except (ValueError, KeyError, TypeError):
                continue  # stream previews use a hash, not a channel UUID
            if ch.get("client_count", 0) > 0 and ch.get("state") in JOINABLE:
                out[cid] = ch
        return out

    def programs(self, ids, timeout=None):
        rows = self.call("/api/epg/current-programs/", {"channel_uuids": list(ids)}, timeout)
        return {r["channel_uuid"].lower(): r for r in rows}


class Steerer:
    PENDING = 15      # a channel we just sent someone to may not be in the status yet
    SAME_TUNE = 10    # repeat requests this close together are one tune (player retries)

    def __init__(self, cfg, api):
        self.cfg, self.api = cfg, api
        self.lock = threading.Lock()
        self.pending = {}
        self.last = {}       # wanted channel -> (time, target)
        self.history = collections.deque(maxlen=200)

    def choose(self, wanted):
        """Return the channel to open. Any failure means the one asked for."""
        wanted = wanted.lower()
        with self.lock:
            now = time.time()
            try:
                target, reason, match = self._decide(wanted, now)
            except Exception as exc:  # fail open: TV must keep working
                log.warning("lookup failed, tuning normally: %s", exc)
                target, reason, match = wanted, f"lookup failed ({exc}), tuned normally", None
            final = target if self.cfg.mode == "steer" else wanted
            previous = self.last.get(wanted)
            if not (previous and now - previous[0] < self.SAME_TUNE and previous[1] == target):
                self.last[wanted] = (now, target)
                self._record(wanted, match, reason, target != wanted)
            self.pending[final] = now
            return final

    def _decide(self, wanted, now):
        previous = self.last.get(wanted)
        if previous and previous[1] != wanted:
            age = now - previous[0]
            if self.SAME_TUNE <= age < self.cfg.override:
                return wanted, "picked twice, so giving the exact channel", None
        elif previous and now - previous[0] < self.SAME_TUNE:
            return wanted, "retry", None

        active = self.api.active()
        for cid, at in list(self.pending.items()):
            if now - at > self.PENDING:
                del self.pending[cid]
            else:
                active.setdefault(cid, {"client_count": 0})
        if wanted in active:
            return wanted, "already active, stream shared", None
        if not active:
            return wanted, "nothing else is playing", None

        names = self.api.lineup(wanted)
        name = names.get(wanted, "")
        if any(n in norm(name) for n in self.cfg.never):
            return wanted, "channel is on the NEVER_STEER list", None
        # Only steer to channels that are in the lineup Jellyfin was given.
        candidates = [c for c in active if c in names and not any(n in norm(names[c]) for n in self.cfg.never)]
        if not candidates:
            return wanted, "no eligible active channel", None
        candidates.sort(key=lambda c: -active[c].get("client_count", 0))

        programs = self.api.programs([wanted, *candidates])
        mine = Listing.from_api(name, programs.get(wanted))
        why = []
        for cid in candidates:
            other = Listing.from_api(names[cid], programs.get(cid))
            same, reason = same_broadcast(mine, other, self.cfg.tolerance, self.cfg.separate_4k, self.cfg.match_shows)
            if same:
                return cid, reason, cid
            why.append(f"{names[cid]}: {reason}")
        return wanted, "; ".join(why[:6]), None

    def _record(self, wanted, match, reason, matched):
        names = self.api.names
        row = {"time": datetime.now(timezone.utc).isoformat(timespec="seconds"), "mode": self.cfg.mode,
               "picked": names.get(wanted) or wanted, "matched": matched,
               "active_channel": names.get(match) if match else None, "reason": reason}
        self.history.appendleft(row)
        verb = ("STEERED" if self.cfg.mode == "steer" else "WOULD STEER") if matched else "normal"
        log.info("%s | %s%s | %s", verb, row["picked"], f" -> {row['active_channel']}" if match else "", reason)
        try:
            path = os.path.join(self.cfg.data, "decisions.jsonl")
            if os.path.exists(path) and os.path.getsize(path) > 5_000_000:
                os.replace(path, path + ".1")
            with open(path, "a", encoding="utf-8") as fh:
                fh.write(json.dumps(row) + "\n")
        except OSError as exc:
            log.warning("could not write decision log: %s", exc)


def find_groups(cfg, api):
    """Scan everything on now and group channels that would be treated as one."""
    api.learn(api.call(cfg.lineup_path, timeout=60))
    ids, programs = list(api.names), {}
    for i in range(0, len(ids), 300):
        programs.update(api.programs(ids[i:i + 300], timeout=60))
    buckets = collections.defaultdict(list)
    for cid in ids:
        item = Listing.from_api(api.names[cid], programs.get(cid))
        if any(n in norm(item.channel) for n in cfg.never):
            continue
        buckets["games" if matchup(item) else norm(item.title)].append(item)
    groups = []
    for items in buckets.values():
        found = []
        for item in items:
            for group in found:
                same, why = same_broadcast(group["items"][0], item, cfg.tolerance, cfg.separate_4k, cfg.match_shows)
                if same:
                    group["items"].append(item)
                    group["why"] = why
                    break
            else:
                found.append({"items": [item], "why": ""})
        groups += [g for g in found if len(g["items"]) > 1]
    return sorted(groups, key=lambda g: -len(g["items"])), len(ids), len(programs)


PAGE = """<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width">
<meta http-equiv=refresh content=30><title>channel-steer</title><style>
:root{color-scheme:light dark}body{font:15px/1.5 system-ui;margin:2rem auto;max-width:1000px;padding:0 1rem}
table{border-collapse:collapse;width:100%%}td,th{text-align:left;padding:.5rem;border-bottom:1px solid #8885;vertical-align:top}
.hit{background:#2a92}</style><h1>channel-steer</h1><p>%s</p><p><a href=/on-now>Scan the guide for matches on now</a></p>
<table><tr><th>Time<th>Picked<th>Active match<th>Why</tr>%s</table>
<script>document.querySelectorAll("time").forEach(t=>t.textContent=new Date(t.dateTime).toLocaleString())</script>"""


def make_handler(cfg, api, steerer):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        server_version = "channel-steer"

        def log_message(self, fmt, *args):
            log.debug(fmt, *args)

        def reply(self, code, body=b"", ctype="text/plain; charset=utf-8", headers=None):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        def do_HEAD(self):
            self.do_GET()

        def do_GET(self):
            url = urlsplit(self.path)
            query = f"?{url.query}" if url.query else ""
            stream = STREAM.match(url.path)
            if stream:
                wanted = stream.group(1)
                # HEAD is only a content-type probe, not someone tuning in.
                target = wanted if self.command == "HEAD" else steerer.choose(wanted)
                return self.reply(302, headers={"Location": f"{cfg.public}/proxy/ts/stream/{target}{query}"})
            if url.path.startswith("/hdhr/") and url.path.endswith((".json", ".xml")):
                return self.device(url.path + query)
            if url.path == "/healthz":
                return self.reply(200, b"ok")
            if url.path == "/":
                return self.page()
            if url.path == "/on-now":
                return self.on_now()
            self.reply(404, b"not found")

        def on_now(self):
            try:
                groups, total, listed = find_groups(cfg, api)
            except Exception as exc:
                log.exception("guide scan failed")
                return self.reply(502, f"Could not read the guide: {exc}".encode())
            out = "".join(
                f"<h3>{html.escape(g['why'])}</h3><ul>" + "".join(
                    f"<li><b>{html.escape(i.channel)}</b>: {html.escape(' - '.join(x for x in (i.title, i.sub_title) if x))}"
                    for i in g["items"]) + "</ul>" for g in groups) or "<p>No matching channels right now."
            head = (f"<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>On now</title>"
                    f"<style>:root{{color-scheme:light dark}}body{{font:15px/1.5 system-ui;margin:2rem auto;max-width:900px;padding:0 1rem}}</style>"
                    f"<h1>Same broadcast, on now</h1><p>{total} channels, {listed} with guide data for this moment. "
                    f"Each group below would share one stream. <a href='/'>Decision log</a></p>")
            self.reply(200, (head + out).encode(), "text/html; charset=utf-8")

        def device(self, path):
            """Pass Dispatcharr's device files through with addresses changed to ours."""
            try:
                with urllib.request.urlopen(cfg.internal + path, timeout=60) as res:
                    text, ctype = res.read().decode(), res.headers.get("Content-Type", "application/json")
            except (urllib.error.URLError, OSError) as exc:
                log.error("Dispatcharr did not answer %s: %s", path, exc)
                return self.reply(502, b"Dispatcharr is not reachable")
            host = self.headers.get("Host") or f"localhost:{cfg.port}"
            text = re.sub(r"https?://[^/\"<\s]+(?=/(?:hdhr|proxy/ts/stream)\b)", lambda _: f"http://{host}", text)
            self.reply(200, text.encode(), ctype)

        def page(self):
            rows = "".join(
                f"<tr class={'hit' if r['matched'] else 'no'}><td><time datetime='{r['time']}'>{r['time']}</time>"
                f"<td>{html.escape(r['picked'])}<td>{html.escape(r['active_channel'] or '')}<td>{html.escape(r['reason'])}</tr>"
                for r in list(steerer.history))
            state = ("Log only: nobody is being moved. Highlighted rows are what it would have done."
                     if cfg.mode == "log" else "Steering is on. Highlighted rows were moved to the active channel.")
            self.reply(200, (PAGE % (state, rows)).encode(), "text/html; charset=utf-8")
    return Handler


def self_check(api):
    for label, call in (("lineup", lambda: api.learn(api.call(api.cfg.lineup_path, timeout=60))),
                        ("active streams", api.active),
                        ("guide", lambda: api.programs(list(api.names)[:1]))):
        try:
            call()
            log.info("check: %s ok", label)
        except Exception as exc:
            hint = " (is DISPATCHARR_API_KEY an admin user's key?)" if "401" in str(exc) or "403" in str(exc) else ""
            log.error("check: %s FAILED: %s%s", label, exc, hint)


def main():
    logging.basicConfig(level=setting("LOG_LEVEL", "INFO").upper(), format="%(asctime)s %(levelname)s %(message)s")
    cfg = Config()
    api = Dispatcharr(cfg)
    log.info("mode=%s dispatcharr=%s stream links=%s", cfg.mode, cfg.internal, cfg.public)
    threading.Thread(target=self_check, args=(api,), daemon=True).start()
    server = ThreadingHTTPServer(("", cfg.port), make_handler(cfg, api, Steerer(cfg, api)))
    server.daemon_threads = True
    server.serve_forever()
