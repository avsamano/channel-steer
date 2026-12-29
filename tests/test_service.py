"""End to end over real HTTP, with a stand-in Dispatcharr using its response shapes."""
import json, os, tempfile, threading, time, unittest, unittest.mock, urllib.request
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from channel_steer import app

IDS = {n: f"00000000-0000-4000-8000-00000000000{i}" for i, n in enumerate(["ESPN", "SKY", "TSN", "HGTV", "HIDDEN"])}
now = datetime.now(timezone.utc)
GUIDE = {"ESPN": ("NFL Football", "Buffalo Bills at New England Patriots", 0), "SKY": ("Live NFL: Bills @ Patriots", "", -30),
         "TSN": ("NFL on TSN", "Buffalo vs New England", -20), "HGTV": ("House Hunters", "Boise", 0),
         "HIDDEN": ("NFL Football", "Bills at Patriots", 0)}

class Fake(BaseHTTPRequestHandler):
    active, broken, calls = {}, False, []
    def log_message(self, *a): pass
    def send(self, obj, code=200):
        body = json.dumps(obj).encode(); self.send_response(code)
        self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body)))
        self.end_headers(); self.wfile.write(body)
    def do_GET(self):
        base = f"http://{self.headers['Host']}"
        if self.path.startswith("/proxy/ts/stream/"):
            Fake.calls.append(self.path); return self.send({"opened": self.path})
        if self.path == "/hdhr/discover.json":
            return self.send({"BaseURL": base + "/hdhr", "LineupURL": base + "/hdhr/lineup.json", "TunerCount": 3})
        if self.path == "/hdhr/lineup.json":
            return self.send([{"GuideNumber": str(i), "GuideName": n, "URL": f"{base}/proxy/ts/stream/{u}?output_format=mpegts"}
                              for i, (n, u) in enumerate(IDS.items()) if n != "HIDDEN"])
        if Fake.broken: return self.send({"error": "x"}, 500)
        if self.headers.get("X-API-Key") != "k": return self.send({}, 403)
        if self.path == "/proxy/ts/status":
            rows = [{"channel_id": IDS[n], "state": s, "client_count": c} for n, (s, c) in Fake.active.items()]
            return self.send({"channels": rows + [{"channel_id": "abc123hash", "state": "active", "client_count": 1}], "count": 1})
        self.send({}, 404)
    def do_POST(self):
        ids = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["channel_uuids"]
        out = []
        for n, u in IDS.items():
            if u in ids:
                t, s, off = GUIDE[n]; st = now + timedelta(minutes=off)
                out.append({"channel_uuid": u, "title": t, "sub_title": s, "description": "",
                            "start_time": st.isoformat().replace("+00:00", "Z"), "end_time": (st + timedelta(hours=3)).isoformat()})
        self.send(out)

class Service(unittest.TestCase):
    def setUp(self):
        Fake.active, Fake.broken, Fake.calls = {}, False, []
        self.up = ThreadingHTTPServer(("127.0.0.1", 0), Fake); threading.Thread(target=self.up.serve_forever, daemon=True).start()
        os.environ.update(DISPATCHARR_URL=f"http://127.0.0.1:{self.up.server_port}", DISPATCHARR_API_KEY="k",
                          MODE="steer", DATA_DIR=tempfile.mkdtemp())
        self.cfg = app.Config(); api = app.Dispatcharr(self.cfg); self.st = app.Steerer(self.cfg, api)
        self.srv = ThreadingHTTPServer(("127.0.0.1", 0), app.make_handler(self.cfg, api, self.st))
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.srv.server_port}"
    def tearDown(self):
        for s in (self.up, self.srv): s.shutdown(); s.server_close()
    def get(self, path): return json.load(urllib.request.urlopen(self.base + path))
    def tune(self, name):
        """Take the link from the lineup and follow it, like Jellyfin."""
        url = next(c["URL"] for c in self.get("/hdhr/lineup.json") if c["GuideName"] == name)
        self.assertTrue(url.startswith(self.base))
        opened = json.load(urllib.request.urlopen(url))["opened"]
        self.assertTrue(opened.endswith("?output_format=mpegts"))
        return next(n for n, u in IDS.items() if u in opened)
    def age(self, seconds):
        self.st.last = {k: (t - seconds, v) for k, (t, v) in self.st.last.items()}
        self.st.pending = {k: t - seconds for k, t in self.st.pending.items()}

    def test_device_links_point_here(self):
        d = self.get("/hdhr/discover.json")
        self.assertEqual((d["BaseURL"], d["LineupURL"]), (self.base + "/hdhr", self.base + "/hdhr/lineup.json"))
    def test_steers_same_game(self):
        Fake.active = {"ESPN": ("active", 1)}
        self.assertEqual(self.tune("SKY"), "ESPN"); self.assertEqual(self.tune("TSN"), "ESPN")
    def test_other_show_untouched(self):
        Fake.active = {"ESPN": ("active", 1)}
        self.assertEqual(self.tune("HGTV"), "HGTV")
    def test_dying_or_empty_channel_ignored(self):
        Fake.active = {"ESPN": ("stopping", 1), "TSN": ("active", 0)}
        self.assertEqual(self.tune("SKY"), "SKY")
    def test_channel_outside_lineup_ignored(self):
        Fake.active = {"HIDDEN": ("active", 1)}
        self.assertEqual(self.tune("SKY"), "SKY")
    def test_two_people_at_kickoff(self):
        self.assertEqual(self.tune("ESPN"), "ESPN"); self.assertEqual(self.tune("SKY"), "ESPN")
    def test_pick_twice_gives_exact_channel(self):
        Fake.active = {"ESPN": ("active", 1)}
        self.assertEqual(self.tune("SKY"), "ESPN")
        self.assertEqual(self.tune("SKY"), "ESPN")   # instant player retry: same answer
        self.age(30); self.assertEqual(self.tune("SKY"), "SKY")
        self.age(2); self.assertEqual(self.tune("SKY"), "SKY")   # retry of the override sticks
    def test_failures_tune_normally(self):
        Fake.active, Fake.broken = {"ESPN": ("active", 1)}, True
        self.assertEqual(self.tune("SKY"), "SKY")
    def test_log_mode_moves_nobody(self):
        self.cfg.mode = "log"; Fake.active = {"ESPN": ("active", 1)}
        self.assertEqual(self.tune("SKY"), "SKY")
        self.assertTrue(self.st.history[0]["matched"])
        page = urllib.request.urlopen(self.base + "/").read().decode(); self.assertIn("same NFL game", page)
    def test_on_now_page_groups_the_game(self):
        page = urllib.request.urlopen(self.base + "/on-now").read().decode()
        self.assertEqual(page.count("<h3>"), 1); self.assertEqual(page.count("<li>"), 3); self.assertNotIn("House Hunters", page)


class Settings(unittest.TestCase):
    def config(self, **env):
        with unittest.mock.patch.dict(os.environ, env, clear=True):
            return app.Config()
    def test_url_is_required(self):
        with self.assertRaisesRegex(SystemExit, "DISPATCHARR_URL isn't set"):
            self.config(DISPATCHARR_URL="")
    def test_blank_values_use_defaults(self):
        cfg = self.config(DISPATCHARR_URL="http://tv:9191/", MODE="", LINEUP_PATH="", NEVER_STEER="")
        self.assertEqual((cfg.public, cfg.mode, cfg.lineup_path, cfg.never), ("http://tv:9191", "log", "/hdhr/lineup.json", []))
