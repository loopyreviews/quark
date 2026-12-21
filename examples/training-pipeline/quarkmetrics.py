"""Push metrics to Quark in the Prometheus text format, with nothing but the standard library.

Quark sets QUARK_METRICS_URL and QUARK_METRICS_TOKEN in every workload. A push is one HTTP POST
whose body is the whole current set of the workload's series: send every series each time, not
only the ones that changed, because a series that is not pushed again for five minutes is
dropped. Outside Quark (no QUARK_METRICS_URL) pushing does nothing, so the same program runs on a
laptop.

Pushing is best effort: a failed push is reported on stderr and never stops the work.
"""

import math
import os
import sys
import urllib.error
import urllib.request

CONTENT_TYPE = "text/plain; version=0.0.4; charset=utf-8"


def _escape(value):
    return str(value).replace("\\", "\\\\").replace("\n", "\\n").replace('"', '\\"')


def _number(value):
    value = float(value)
    if math.isnan(value):
        return "NaN"
    if math.isinf(value):
        return "+Inf" if value > 0 else "-Inf"
    return repr(value)


class Pusher:
    """Collects gauges and counters and pushes them all at once.

    Metric names are lowercase with underscores and must not start with ``quark_``: Quark adds
    its own ``quark_owner``, ``quark_kind``, ``quark_id``, ``quark_name`` and ``quark_pipeline``
    labels to every series and strips any a workload sends.
    """

    def __init__(self, url=None, token=None, timeout=5.0):
        self.url = url if url is not None else os.environ.get("QUARK_METRICS_URL", "")
        self.token = token if token is not None else os.environ.get("QUARK_METRICS_TOKEN", "")
        self.timeout = timeout
        self._families = {}

    def set(self, name, value, help_text="", kind="gauge", labels=None):
        """Sets the current value of one series."""
        family = self._families.setdefault(name, {"help": help_text, "type": kind, "series": {}})
        key = tuple(sorted((labels or {}).items()))
        family["series"][key] = value

    def render(self):
        """The exposition text: HELP and TYPE once per family, then its samples."""
        lines = []
        for name in sorted(self._families):
            family = self._families[name]
            if family["help"]:
                lines.append("# HELP %s %s" % (name, family["help"].replace("\\", "\\\\").replace("\n", "\\n")))
            lines.append("# TYPE %s %s" % (name, family["type"]))
            for key in sorted(family["series"]):
                value = family["series"][key]
                if key:
                    labels = ",".join('%s="%s"' % (k, _escape(v)) for k, v in key)
                    lines.append("%s{%s} %s" % (name, labels, _number(value)))
                else:
                    lines.append("%s %s" % (name, _number(value)))
        return "\n".join(lines) + "\n"

    def push(self):
        """Sends every series. Returns True when the server took them."""
        if not self.url:
            return False
        body = self.render().encode("utf-8")
        request = urllib.request.Request(self.url, data=body, method="POST")
        request.add_header("Content-Type", CONTENT_TYPE)
        if self.token:
            request.add_header("Authorization", "Bearer " + self.token)
        try:
            with urllib.request.urlopen(request, timeout=self.timeout) as response:
                response.read()
            return True
        except urllib.error.HTTPError as e:
            detail = e.read(500).decode("utf-8", "replace").strip()
            print("metrics push refused (%s): %s" % (e.code, detail), file=sys.stderr, flush=True)
        except (urllib.error.URLError, OSError) as e:
            print("metrics push failed: %s" % e, file=sys.stderr, flush=True)
        return False
