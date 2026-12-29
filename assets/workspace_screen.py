"""Run on a private Xvfb display in the workspace VM. Only stdout carries replies."""
import io
import json
import os
from pathlib import Path
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time

# A guest may have Playwright in a virtual environment and Pillow from Ubuntu.
sys.path.append("/usr/lib/python3/dist-packages")
from PIL import ImageDraw, ImageGrab

BROWSER = sys.argv[1] == "browser"
QUIET = dict(stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
WIDTH, HEIGHT = 1280, 800


def reply(data):
    if not isinstance(data, bytes):
        data = json.dumps(data, ensure_ascii=False).encode()
    sys.stdout.buffer.write(struct.pack(">I", len(data)) + data)
    sys.stdout.buffer.flush()


def xdo(*args, text=None):
    return subprocess.run(
        ["xdotool", *map(str, args)], input=(text or "").encode(),
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True, timeout=8,
    ).stdout.decode(errors="replace")


def shot():
    return ImageGrab.grab(xdisplay=os.environ["DISPLAY"])


def frame():
    screen = shot()
    position = xdo("getmouselocation", "--shell")
    x, y = [int(v) for v in re.findall(r"^[XY]=(\d+)$", position, re.M)]
    ImageDraw.Draw(screen).polygon(
        [(x, y), (x + 2, y + 18), (x + 7, y + 12), (x + 15, y + 11)],
        fill="#232323", outline="white",
    )
    data = io.BytesIO()
    screen.save(data, "JPEG", quality=78)
    return data.getvalue()


def desktop_text():
    data = io.BytesIO()
    shot().save(data, "PNG")
    report = subprocess.run(
        ["tesseract", "stdin", "stdout", "--psm", "11", "tsv"],
        input=data.getvalue(), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        timeout=7, check=True, env=dict(os.environ, OMP_THREAD_LIMIT="1"),
    ).stdout.decode(errors="replace")
    words = []
    for line in report.splitlines()[1:]:
        fields = line.split("\t", 11)
        if len(fields) == 12 and fields[11].strip():
            x, y, w, h = map(int, fields[6:10])
            words.append([x + w // 2, y + h // 2, fields[11][:128]])
    return {"words_at_xy": words[:300]}


def active_page(context):
    for page in reversed(context.pages):
        if page.evaluate("document.hasFocus()"):
            return page
    return context.pages[-1]


def inspect_page(page):
    # Skip form values, URL queries, cookies and storage.
    return page.evaluate("""() => ({
        title: document.title.slice(0, 200),
        site: location.origin,
        text: (document.body?.innerText || '').slice(0, 6000),
        controls: Array.from(document.querySelectorAll(
            'a[href],button,select,textarea,input,[role=button],[contenteditable=true]'
        )).filter(e => e.getClientRects().length).slice(0, 80).map(e => [
            e.tagName.toLowerCase(), e.type || '',
            (e.getAttribute('aria-label') || e.labels?.[0]?.innerText ||
             e.placeholder || e.innerText || e.title || '').trim().slice(0, 100)
        ])
    })""")


def act(req, context):
    action = req["action"]
    if action == "frame":
        return frame()
    if action == "inspect":
        return inspect_page(active_page(context)) if context else desktop_text()
    if action == "navigate" and context:
        active_page(context).goto(req["value"], wait_until="commit", timeout=6000)
    elif action == "select" and context:
        page = active_page(context)
        value = req["value"]
        target = page.get_by_label(value, exact=True)
        if not target.count():
            target = page.get_by_placeholder(value, exact=True)
        if not target.count():
            target = page.get_by_text(value, exact=True)
        target.click(timeout=1800)
    elif action in ("move", "down", "up", "click", "scroll"):
        args = ["mousemove", req["x"], req["y"]]
        if action == "scroll":
            amount = req["delta"]
            args += ["click", "--repeat", abs(amount), "--delay", "12", 5 if amount > 0 else 4]
        elif action != "move":
            args += [{"down": "mousedown", "up": "mouseup", "click": "click"}[action], req.get("button", 1)]
        xdo(*args)
    elif action == "key":
        xdo("key", "--clearmodifiers", req["value"])
    elif action == "type":
        # Never put user text on the command line.
        xdo("type", "--clearmodifiers", "--delay", "1", "--file", "-", text=req["value"])
    elif action == "reset":
        xdo("mouseup", 1, "mouseup", 2, "mouseup", 3)
    else:
        raise ValueError()
    return {"ok": True}


def run():
    if os.geteuid() == 0:
        return
    for tool in ("xdotool", "openbox", "xterm", "tesseract"):
        if not shutil.which(tool):
            return
    with tempfile.TemporaryDirectory(prefix="kk-screen-") as folder:
        rc = Path(folder) / "rc.xml"
        rc.write_text('<openbox_config xmlns="http://openbox.org/3.4/rc">'
                      '<applications><application class="*"><maximized>yes</maximized>'
                      '</application></applications></openbox_config>')
        wm = subprocess.Popen(["openbox", "--config-file", str(rc)], **QUIET)
        terminal = driver = browser = context = None
        try:
            time.sleep(0.25)
            if BROWSER:
                from playwright.sync_api import sync_playwright
                driver = sync_playwright().start()
                browser = driver.firefox.launch(headless=False, timeout=20000)
                context = browser.new_context(no_viewport=True)
                page = context.new_page()
                page.set_content("""<title>Workspace browser</title><style>
                body{font:18px system-ui;background:#f4f2ec;color:#29261b;display:grid;
                place-items:center}main{max-width:34em}h1{font-weight:550}
                </style><main><h1>Workspace browser</h1>
                <p>Enter a web address in the toolbar above.</p>
                <p>This temporary Firefox profile closes with the session.</p></main>""")
            else:
                terminal = subprocess.Popen(["xterm", "-title", "Workspace terminal", "-fa",
                    "Monospace", "-fs", "14", "-bg", "#202222", "-fg", "#f4f2ec",
                    "-e", "/bin/bash", "--noprofile", "--norc", "-i"],
                    env=dict(os.environ, HISTFILE="/dev/null"), **QUIET)
            shot()
            reply({"ready": True})
            for line in sys.stdin.buffer:
                if wm.poll() is not None or (browser and not browser.is_connected()):
                    break
                try:
                    result = act(json.loads(line), context)
                except Exception:
                    # Browser errors can include page text and addresses.
                    result = {"error": True}
                reply(result)
        finally:
            if terminal and terminal.poll() is None:
                terminal.terminate()
            if wm.poll() is None:
                wm.terminate()
            if browser:
                browser.close()
            if driver:
                driver.stop()


if __name__ == "__main__":
    signal.signal(signal.SIGHUP, lambda *_: sys.exit(0))
    run()
