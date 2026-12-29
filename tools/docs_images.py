"""Makes the pictures in the README and docs from the program's own pages.

It runs channel-steer against a stand-in for Dispatcharr with a made-up lineup.
Needs a release build, Playwright, and Chrome:  python tools/docs_images.py
"""
import json
import os
import subprocess
import tempfile
import threading
import time
import urllib.request
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
PROXY_FREE = urllib.request.build_opener(urllib.request.ProxyHandler({}))
GAME = "Buffalo Bills at New England Patriots"
# Channel, title, subtitle, start in minutes from the usual, and details.
GUIDE = [
    ("Sports One", "NFL Football", GAME, 0, {"is_live": True}),
    ("Sports Two UK", "Live NFL: Buffalo @ New England", "", -30, {}),
    ("Channel 4 Boston", "NFL Football: Bills at Patriots", "", 0, {"is_live": True}),
    ("Football Replay TV", "NFL Football", GAME, 0, {"is_previously_shown": True}),
    ("Comedy East", "Friends", "", 0, {"season": 5, "episode": 14}),
    ("Comedy West", "Friends", "", 0, {"season": 5, "episode": 14}),
    ("Rerun Channel", "Friends", "", 0, {"season": 5, "episode": 15}),
    ("Family TV", "Friends", "", 0, {}),
    ("Channel 7", "Local News", "", 0, {"is_live": True}),
    ("Channel 9", "Local News", "", 0, {"is_live": True}),
    ("Home Channel", "House Hunters", "A Cabin in the Woods", 0, {}),
]
IDS = [f"0000000a-0000-4000-8000-0000000000{i:02}" for i in range(len(GUIDE))]
NOW = datetime.now(timezone.utc)
playing = ["Sports One", "Comedy East"]


def program(i):
    _, title, sub, offset, extra = GUIDE[i]
    start = NOW - timedelta(minutes=20) + timedelta(minutes=offset)
    return {"id": i + 1, "channel_uuid": IDS[i], "title": title, "sub_title": sub, "start_time": start.isoformat(),
            "end_time": (start + timedelta(minutes=180)).isoformat(), **extra}


class Fake(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, value):
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        base = f"http://{self.headers['Host']}"
        if self.path == "/hdhr/lineup.json":
            self.answer([{"GuideName": g[0], "URL": f"{base}/proxy/ts/stream/{i}"} for g, i in zip(GUIDE, IDS)])
        elif self.path == "/proxy/ts/status":
            self.answer({"channels": [{"channel_id": i, "state": "active", "client_count": 1, "clients": []}
                                      for g, i in zip(GUIDE, IDS) if g[0] in playing]})
        elif self.path.startswith("/api/epg/programs/"):
            self.answer(program(int(self.path.rstrip("/").split("/")[-1]) - 1))
        else:
            self.answer({"opened": self.path})

    def do_POST(self):
        wanted = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["channel_uuids"]
        self.answer([program(i) for i, cid in enumerate(IDS) if cid in wanted])


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    at = "http://127.0.0.1:9797"
    with tempfile.TemporaryDirectory() as data:
        env = {**os.environ, "DISPATCHARR_URL": f"http://127.0.0.1:{server.server_port}", "MODE": "steer",
               "PORT": "9797", "DATA_DIR": data}
        app = subprocess.Popen([ROOT / "target/release/channel-steer"], env=env)
        try:
            for _ in range(50):
                try:
                    PROXY_FREE.open(at + "/healthz")
                    break
                except OSError:
                    time.sleep(0.1)
            for name in ["Channel 7", "Family TV", "Rerun Channel", "Comedy West", "Football Replay TV", "Sports Two UK"]:
                channel = IDS[[g[0] for g in GUIDE].index(name)]
                PROXY_FREE.open(f"{at}/proxy/ts/stream/{channel}")
                # A channel someone just opened counts as playing for 15 seconds.
                time.sleep(16)
            with sync_playwright() as p:
                browser = p.chromium.launch(executable_path=os.environ.get("CHROME", "/usr/bin/google-chrome"))
                page = browser.new_page(viewport={"width": 1000, "height": 400}, device_scale_factor=2)
                for path, name in (("/", "decisions"), ("/on-now", "on-now")):
                    page.goto(at + path)
                    # The same times every run, so a picture only changes when the page does.
                    page.evaluate("""document.querySelectorAll('time').forEach(
                        (t, i) => t.textContent = `1/3/2027, 1:${20 - i}:00 PM`)""")
                    page.evaluate("""document.querySelectorAll('small').forEach(
                        t => t.textContent = t.textContent.replace(/started \\d\\d:(\\d\\d)/, 'started 13:00'))""")
                    page.screenshot(path=ROOT / f"docs/images/{name}.png", full_page=True)
                browser.close()
        finally:
            app.terminate()
            app.wait()


main()
