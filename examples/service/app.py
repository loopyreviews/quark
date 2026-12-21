"""A small HTTP service for Quark: a greeting, a health check and Prometheus metrics.

    GET /          a JSON greeting with the service's name and how often it was asked
    GET /healthz   200 "ok" once the service is ready: Quark routes traffic to ready replicas only
    GET /metrics   requests by path and status, and uptime, in the Prometheus text format

Standard library only. PORT (default 8080) is the port it listens on; Quark's spec says the same
number in `port` and `metrics.port`.
"""

import json
import os
import signal
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STARTED = time.time()
_lock = threading.Lock()
_requests = {}  # (path, status) -> count


def _count(path, status):
    # Only known paths get their own series, so a scanner cannot create unbounded label values.
    path = path if path in ("/", "/healthz", "/metrics") else "other"
    with _lock:
        _requests[(path, status)] = _requests.get((path, status), 0) + 1


def _metrics():
    lines = [
        "# HELP http_requests_total Requests served, by path and status.",
        "# TYPE http_requests_total counter",
    ]
    with _lock:
        for (path, status), n in sorted(_requests.items()):
            lines.append('http_requests_total{path="%s",status="%d"} %d' % (path, status, n))
    lines += [
        "# HELP process_uptime_seconds Seconds since the service started.",
        "# TYPE process_uptime_seconds gauge",
        "process_uptime_seconds %.3f" % (time.time() - STARTED),
    ]
    return "\n".join(lines) + "\n"


class Handler(BaseHTTPRequestHandler):
    def _send(self, status, body, content_type):
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        _count(self.path, status)

    def do_GET(self):
        if self.path == "/healthz":
            return self._send(200, "ok\n", "text/plain")
        if self.path == "/metrics":
            return self._send(200, _metrics(), "text/plain; version=0.0.4")
        if self.path == "/":
            with _lock:
                served = sum(n for (p, _), n in _requests.items() if p == "/")
            body = {
                "hello": "from Quark",
                "service": os.environ.get("QUARK_SERVICE_NAME", "local"),
                "owner": os.environ.get("QUARK_OWNER", "you"),
                "requests": served + 1,
            }
            return self._send(200, json.dumps(body) + "\n", "application/json")
        return self._send(404, '{"error": "not found"}\n', "application/json")

    def log_message(self, fmt, *args):
        if self.path not in ("/healthz", "/metrics"):
            sys.stderr.write("%s %s\n" % (self.address_string(), fmt % args))


def main():
    port = int(os.environ.get("PORT", "8080"))
    server = ThreadingHTTPServer(("0.0.0.0", port), Handler)
    # Quark stops replicas with SIGTERM; exit straight away.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    print("listening on port %d" % port, flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
