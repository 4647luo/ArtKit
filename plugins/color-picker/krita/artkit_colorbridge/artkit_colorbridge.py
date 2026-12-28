# SPDX-License-Identifier: GPL-3.0-or-later
"""ArtKit Color Bridge for Krita.

Exposes a tiny token-protected HTTP server on 127.0.0.1 so the ArtKit desktop
app can read and write Krita's foreground/background colour while Krita keeps
running.  All libkis calls are marshalled onto Krita's GUI thread.

Discovery file (Windows): %LOCALAPPDATA%\\ArtKit\\krita_bridge_<pid>.json
Endpoints (header X-ArtKit-Token required):
  GET  /ping   -> liveness + whether a document view is open (cached)
  GET  /color  -> current foreground/background as #RRGGBB (cached, 16 ms)
  POST /set    -> {"op":"fg|bg|both|swap","fg":"#RRGGBB","bg":"#RRGGBB"}
"""

import atexit
import hmac
import json
import os
import secrets
import threading
import time
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from krita import Extension, Krita, ManagedColor

try:
    from PyQt5.QtCore import QObject, QTimer, Qt, pyqtSignal
    from PyQt5.QtGui import QColor
except ImportError:  # Krita 6 / Qt6
    from PyQt6.QtCore import QObject, QTimer, Qt, pyqtSignal
    from PyQt6.QtGui import QColor

try:
    _QUEUED = Qt.ConnectionType.QueuedConnection
except AttributeError:  # PyQt5
    _QUEUED = Qt.QueuedConnection

PLUGIN_VERSION = "1.2.1"
TOKEN_HEADER = "X-ArtKit-Token"
DEFAULT_SNAP = {"fg": "#000000", "bg": "#FFFFFF", "active": 0}


def _state_dir():
    base = os.environ.get("LOCALAPPDATA") or os.path.expanduser("~/.local/share")
    path = os.path.join(base, "ArtKit")
    try:
        os.makedirs(path, exist_ok=True)
    except OSError:
        path = os.path.join(os.path.expanduser("~"), ".artkit")
        try:
            os.makedirs(path, exist_ok=True)
        except OSError:
            pass
    return path


def _hex_of(qcolor):
    return "#{:02X}{:02X}{:02X}".format(qcolor.red(), qcolor.green(), qcolor.blue())


def _clamp_byte(value):
    return max(0, min(255, int(round(float(value) * 255.0))))


def _qcolor_of_managed(managed, view):
    """Convert a ManagedColor to the QColor shown on the canvas."""
    if managed is None:
        return QColor(0, 0, 0)
    canvas = None
    try:
        if view is not None:
            canvas = view.canvas()
    except Exception:
        canvas = None
    if canvas is not None:
        try:
            q = managed.colorForCanvas(canvas)
            if q is not None and q.isValid():
                return q
        except Exception:
            pass
    # componentsOrdered() is RGBA in every colour space (unlike components(),
    # whose byte order is BGRA on little-endian U8 documents).
    try:
        comps = managed.componentsOrdered()
        if comps is not None and len(comps) >= 3:
            return QColor(_clamp_byte(comps[0]), _clamp_byte(comps[1]), _clamp_byte(comps[2]))
    except Exception:
        pass
    try:
        q = managed.toQColor()
        if q is not None and q.isValid():
            return q
    except Exception:
        pass
    return QColor(0, 0, 0)


def _hex_distance(a, b):
    """Max per-channel difference between two #RRGGBB strings (255 on parse error)."""
    try:
        ac = [int(a[i : i + 2], 16) for i in (1, 3, 5)]
        bc = [int(b[i : i + 2], 16) for i in (1, 3, 5)]
        return max(abs(x - y) for x, y in zip(ac, bc))
    except Exception:
        return 255


class _MainThreadInvoker(QObject):
    """Runs callables on the Qt GUI thread from the HTTP worker threads."""

    _job = pyqtSignal(object)
    preview_queued = pyqtSignal()

    def __init__(self):
        super().__init__()
        self._job.connect(self._run, _QUEUED)

    def _run(self, job):
        job()

    def call(self, fn, timeout=2.0):
        done = threading.Event()
        cancelled = threading.Event()
        box = {}

        def job():
            try:
                # The HTTP caller already returned TimeoutError: never let a queued /set
                # apply a colour after the backend has reported failure.
                if cancelled.is_set():
                    return
                box["value"] = fn()
            except Exception as exc:  # noqa: BLE001 - report back to HTTP caller
                box["error"] = str(exc)
                box["trace"] = traceback.format_exc()
            finally:
                done.set()

        self._job.emit(job)
        if not done.wait(timeout):
            cancelled.set()
            raise TimeoutError("Krita is busy; please retry")
        if "error" in box:
            raise RuntimeError(box["error"])
        return box["value"]


class ArtKitColorBridge(Extension):
    def __init__(self, parent):
        super().__init__(parent)
        self._token = secrets.token_hex(24)
        self._lock = threading.Lock()
        self._snap = dict(DEFAULT_SNAP)
        self._has_view = False
        self._server = None
        self._server_thread = None
        self._invoker = None
        self._timer = None
        self._preview_timer = None
        self._pending_preview = None
        # 预览代次：/cancel 或 /set 递增；已在 Qt 线程排队/取色中的旧预览在代次不匹配时
        # 直接丢弃，避免取消/确认之后旧预览颜色又落到画布前景色。
        self._preview_gen = 0
        # True while one queued notification is already on its way to the Qt GUI thread;
        # prevents HTTP preview bursts from flooding the Qt event queue.
        self._preview_notified = False
        self._discovery_path = None
        self._started = False

    # ---- Extension lifecycle -------------------------------------------------
    def setup(self):
        self._invoker = _MainThreadInvoker()
        self._invoker.preview_queued.connect(self._schedule_preview, _QUEUED)
        self._timer = QTimer()
        self._timer.setInterval(16)
        self._timer.timeout.connect(self._sample)
        self._timer.start()
        # Latest-value preview queue: a lightweight GUI-thread timer applies at most one
        # pending foreground colour every ~4 ms; HTTP /preview never waits for Qt.
        self._preview_timer = QTimer()
        self._preview_timer.setSingleShot(True)
        self._preview_timer.setInterval(4)
        self._preview_timer.timeout.connect(self._apply_preview_on_main)
        # Let Krita finish constructing its main window before opening the socket.
        QTimer.singleShot(0, self._start_server)

    def createActions(self, window):
        # Nothing to add to Tools > Scripts; the bridge starts automatically.
        pass

    # ---- Krita GUI thread helpers -------------------------------------------
    @staticmethod
    def _active_view():
        try:
            app = Krita.instance()
            win = app.activeWindow() if app is not None else None
            if win is None:
                return None
            view = win.activeView()
            if view is None:
                return None
            # The welcome/recovery screens can expose a view without a document;
            # writing colours to it is a silent no-op, so require a real canvas.
            try:
                if view.document() is None or view.canvas() is None:
                    return None
            except Exception:
                pass
            return view
        except Exception:
            return None

    def _sample(self):
        try:
            view = self._active_view()
            if view is None:
                with self._lock:
                    self._has_view = False
                return
            fg = _hex_of(_qcolor_of_managed(view.foregroundColor(), view))
            bg = _hex_of(_qcolor_of_managed(view.backgroundColor(), view))
            with self._lock:
                self._snap = {"fg": fg, "bg": bg, "active": 0}
                self._has_view = True
        except Exception:
            with self._lock:
                self._has_view = False

    def _queue_preview(self, payload):
        """Latest-value single slot. Called from HTTP worker; never touches Qt directly."""
        if not isinstance(payload, dict) or str(payload.get("op") or "fg").lower() != "fg":
            raise RuntimeError("实时预览仅支持前景色")
        fg = str(payload.get("fg") or "").strip().upper()
        if len(fg) != 7 or not fg.startswith("#") or any(c not in "0123456789ABCDEF" for c in fg[1:]):
            raise RuntimeError("颜色格式无效: %s" % fg)
        with self._lock:
            self._pending_preview = fg  # overwrite previous pending value, no backlog
            should_notify = not self._preview_notified
            if should_notify:
                self._preview_notified = True
        if should_notify and self._invoker is not None:
            self._invoker.preview_queued.emit()
        return {"ok": True, "queued": True, "fg": fg}

    def _schedule_preview(self):
        # Runs on Qt GUI thread via queued signal. Do not restart an active timer, otherwise
        # a continuous 60 Hz stream would postpone applying colours indefinitely.
        if self._preview_timer is not None and not self._preview_timer.isActive():
            self._preview_timer.start(4)

    def _apply_preview_on_main(self):
        with self._lock:
            fg = self._pending_preview
            self._pending_preview = None
            self._preview_notified = False
            gen = self._preview_gen
        if not fg:
            return
        try:
            view = self._active_view()
            if view is None:
                return
            q = QColor(fg)
            if not q.isValid():
                return
            canvas = view.canvas()
            # Hold the lock across the generation check and the one GUI write so /cancel and
            # /set (which bump the generation under the same lock) cannot interleave.
            with self._lock:
                if gen != self._preview_gen:
                    return
                view.setForeGroundColor(ManagedColor.fromQColor(q, canvas))
                snap = dict(self._snap)
                snap["fg"] = fg
                snap["active"] = 0
                self._snap = snap
                self._has_view = True
        except Exception:
            pass

    def _apply_on_main(self, payload):
        # Final confirmation always wins: discard any queued preview and invalidate any
        # preview that already captured its colour but has not written to the view yet.
        with self._lock:
            self._pending_preview = None
            self._preview_notified = False
            self._preview_gen += 1
        view = self._active_view()
        if view is None:
            raise RuntimeError("Krita 没有打开的画布，请先打开或新建一张画布")
        op = str(payload.get("op") or "fg").strip().lower()
        fg_s = payload.get("fg") or payload.get("color")
        bg_s = payload.get("bg")

        def parse(value, label):
            if not value:
                raise RuntimeError("缺少%s颜色" % label)
            q = QColor(str(value))
            if not q.isValid():
                raise RuntimeError("颜色格式无效: %s" % value)
            return q

        expected = {}
        if op == "swap":
            cur_fg = _qcolor_of_managed(view.foregroundColor(), view)
            cur_bg = _qcolor_of_managed(view.backgroundColor(), view)
            fg_q, bg_q = QColor(cur_bg), QColor(cur_fg)
            expected = {"fg": _hex_of(fg_q), "bg": _hex_of(bg_q)}
        elif op == "fg":
            fg_q, bg_q = parse(fg_s, "前景"), None
            expected = {"fg": _hex_of(fg_q)}
        elif op == "bg":
            fg_q, bg_q = None, parse(bg_s or fg_s, "背景")
            expected = {"bg": _hex_of(bg_q)}
        elif op == "both":
            fg_q = parse(fg_s, "前景")
            bg_q = parse(bg_s or fg_s, "背景")
            expected = {"fg": _hex_of(fg_q), "bg": _hex_of(bg_q)}
        else:
            raise RuntimeError("不支持的写入方式: %s" % op)

        canvas = view.canvas()
        if fg_q is not None:
            view.setForeGroundColor(ManagedColor.fromQColor(fg_q, canvas))
        if bg_q is not None:
            view.setBackGroundColor(ManagedColor.fromQColor(bg_q, canvas))

        rb_fg = _hex_of(_qcolor_of_managed(view.foregroundColor(), view))
        rb_bg = _hex_of(_qcolor_of_managed(view.backgroundColor(), view))
        with self._lock:
            self._snap = {"fg": rb_fg, "bg": rb_bg, "active": 0}
            self._has_view = True

        verified = True
        for key, want in expected.items():
            got = rb_fg if key == "fg" else rb_bg
            # Allow a 2/255 rounding tolerance for managed color-space conversion.
            if _hex_distance(want, got) > 2:
                verified = False
        return {
            "ok": True,
            "verified": verified,
            "fg": rb_fg,
            "bg": rb_bg,
            "active": 0,
            "changed": sorted(expected.keys()),
            "message": "Krita 颜色已写入并回读一致" if verified else "Krita 颜色已写入，但回读不一致",
        }

    def _set_colors(self, payload):
        if self._invoker is None:
            raise RuntimeError("Krita 桥接尚未就绪")
        return self._invoker.call(lambda: self._apply_on_main(payload), timeout=2.0)

    # ---- Cached payloads for HTTP handlers ----------------------------------
    def _ping_payload(self):
        with self._lock:
            has_view = self._has_view
        try:
            version = str(Krita.instance().version())
        except Exception:
            version = ""
        return {
            "ok": True,
            "pid": os.getpid(),
            "version": version,
            "pluginVersion": PLUGIN_VERSION,
            "hasView": has_view,
        }

    def _color_payload(self):
        with self._lock:
            has_view = self._has_view
            snap = dict(self._snap)
        if not has_view:
            return {"ok": False, "error": "no_view", "message": "Krita 没有打开的画布"}
        try:
            version = str(Krita.instance().version())
        except Exception:
            version = ""
        snap.update({"ok": True, "version": version})
        return snap

    # ---- HTTP server --------------------------------------------------------
    def _start_server(self):
        if self._started:
            return
        self._started = True
        bridge = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt, *args):
                return

            def _send(self, code, obj):
                data = json.dumps(obj, ensure_ascii=False).encode("utf-8")
                try:
                    self.send_response(code)
                    self.send_header("Content-Type", "application/json; charset=utf-8")
                    self.send_header("Content-Length", str(len(data)))
                    self.send_header("Connection", "keep-alive")
                    self.end_headers()
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def _authorized(self):
                supplied = self.headers.get(TOKEN_HEADER, "")
                return hmac.compare_digest(supplied, bridge._token)

            def do_GET(self):
                if not self._authorized():
                    self._send(403, {"ok": False, "error": "forbidden"})
                    return
                path = self.path.split("?", 1)[0]
                if path == "/ping":
                    self._send(200, bridge._ping_payload())
                elif path == "/color":
                    self._send(200, bridge._color_payload())
                else:
                    self._send(404, {"ok": False, "error": "not_found"})

            def do_POST(self):
                if not self._authorized():
                    self._send(403, {"ok": False, "error": "forbidden"})
                    return
                path = self.path.split("?", 1)[0]
                if path not in ("/set", "/preview", "/cancel"):
                    self._send(404, {"ok": False, "error": "not_found"})
                    return
                if path == "/cancel":
                    # Keep-alive 连接上必须把请求体读干净，否则残留字节会污染下一条请求。
                    try:
                        length = int(self.headers.get("Content-Length") or 0)
                        if 0 < length <= 65536:
                            self.rfile.read(length)
                    except Exception:
                        pass
                    with bridge._lock:
                        bridge._pending_preview = None
                        bridge._preview_notified = False
                        # Invalidate a preview that already captured its colour and is queued
                        # for / waiting on the GUI thread, not just the unread single slot.
                        bridge._preview_gen += 1
                    self._send(200, {"ok": True, "cancelled": True})
                    return
                try:
                    length = int(self.headers.get("Content-Length") or 0)
                    if length < 0 or length > 65536:
                        raise ValueError("payload too large")
                    raw = self.rfile.read(length) if length else b"{}"
                    payload = json.loads(raw.decode("utf-8") or "{}")
                    if not isinstance(payload, dict):
                        raise ValueError("payload must be a JSON object")
                except Exception as exc:  # noqa: BLE001
                    self._send(400, {"ok": False, "error": "bad_request: %s" % exc})
                    return
                if path == "/preview":
                    try:
                        # Immediately acknowledge; Qt main thread applies only latest value.
                        self._send(200, bridge._queue_preview(payload))
                    except Exception as exc:  # noqa: BLE001
                        self._send(200, {"ok": False, "error": str(exc), "message": str(exc)})
                    return
                try:
                    result = bridge._set_colors(payload)
                    self._send(200, result)
                except Exception as exc:  # noqa: BLE001
                    self._send(200, {"ok": False, "error": str(exc), "message": str(exc)})

        try:
            server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            server.daemon_threads = True
            self._server = server
            port = int(server.server_address[1])
        except Exception as exc:  # noqa: BLE001
            self._write_error("server_start_failed: %s" % exc)
            return
        thread = threading.Thread(target=server.serve_forever, name="artkit-colorbridge", daemon=True)
        thread.start()
        self._server_thread = thread
        self._write_discovery(port)

    def _write_discovery(self, port):
        path = os.path.join(_state_dir(), "krita_bridge_%d.json" % os.getpid())
        try:
            version = str(Krita.instance().version())
        except Exception:
            version = ""
        info = {
            "pid": os.getpid(),
            "port": port,
            "token": self._token,
            "version": version,
            "pluginVersion": PLUGIN_VERSION,
            "started": int(time.time() * 1000),
        }
        try:
            tmp = path + ".tmp"
            with open(tmp, "w", encoding="utf-8") as fh:
                json.dump(info, fh)
            os.replace(tmp, path)
            self._discovery_path = path
            atexit.register(self._cleanup_discovery)
        except Exception as exc:  # noqa: BLE001
            self._write_error("discovery_write_failed: %s" % exc)

    def _write_error(self, text):
        try:
            path = os.path.join(_state_dir(), "krita_bridge_error.log")
            with open(path, "a", encoding="utf-8") as fh:
                fh.write("%s %s\n" % (time.strftime("%Y-%m-%d %H:%M:%S"), text))
        except Exception:
            pass

    def _cleanup_discovery(self):
        path = self._discovery_path
        if path:
            try:
                os.remove(path)
            except OSError:
                pass
            self._discovery_path = None


_bridge_instance = None


def register_plugin():
    global _bridge_instance
    if _bridge_instance is None:
        _bridge_instance = ArtKitColorBridge(Krita.instance())
        Krita.instance().addExtension(_bridge_instance)
    return _bridge_instance
