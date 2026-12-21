"""A small, honest training pipeline: prepare data, train a model, evaluate it.

The model is a two-layer perceptron that learns to separate two interleaved half moons, written
in pure Python so the image needs nothing but the interpreter. It is small, but it is real
training: mini-batch gradient descent with momentum and a cosine learning-rate schedule, with the
gradient of every batch split across as many processes as the container has CPUs.

    python train.py prepare    write the dataset to $DATA_DIR/dataset.json
    python train.py train      train, checkpointing to $CHECKPOINT_DIR; resumes from a checkpoint
    python train.py evaluate   score the latest checkpoint on the held-out set
    python train.py serve      a small status page on $PORT, with /healthz and /metrics

Settings come from the environment (see SETTINGS below), so a Quark manifest sets them in `env`.

Training resumes exactly: each step's batch is drawn from a generator seeded by the step number,
and the checkpoint holds the weights and the optimiser's momentum. Kill it at any point, start it
again, and it carries on from the last checkpoint to the same result. Quark sends SIGTERM when a
job is cancelled, stopped from a control page or runs out of time; the trainer then writes a
checkpoint before it exits.
"""

import json
import math
import multiprocessing
import os
import random
import signal
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import quarkmetrics

SETTINGS = {
    "DATA_DIR": ("/data", "Where the dataset and the evaluation report live."),
    "CHECKPOINT_DIR": ("", "Where checkpoints go. Default: $DATA_DIR/checkpoints."),
    "SAMPLES": ("4000", "prepare: points in the dataset (a fifth is held out)."),
    "NOISE": ("0.25", "prepare: how much the moons overlap."),
    "SEED": ("7", "Seeds the data, the initial weights and the batches."),
    "STEPS": ("3000", "train: optimiser steps."),
    "BATCH": ("512", "train: samples per step."),
    "LR": ("0.3", "train: peak learning rate."),
    "HIDDEN": ("32", "train: units in each hidden layer."),
    "CHECKPOINT_EVERY": ("25", "train: steps between checkpoints."),
    "PROCS": ("", "train: processes for the gradient. Default: the container's CPU limit."),
    "MIN_ACCURACY": ("0.85", "evaluate: exit 1 below this accuracy on the held-out set."),
    "PORT": ("8080", "serve: the port to listen on."),
}


def setting(name):
    default = SETTINGS[name][0]
    return os.environ.get(name, default) or default


def log(message):
    print(time.strftime("%H:%M:%S ") + message, flush=True)


def write_json(path, value):
    """Writes atomically: a crash mid-write never leaves half a file behind."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(value, f)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)


def read_json(path):
    try:
        with open(path) as f:
            return json.load(f)
    except FileNotFoundError:
        return None


def dataset_path():
    return os.path.join(setting("DATA_DIR"), "dataset.json")


def checkpoint_dir():
    return os.environ.get("CHECKPOINT_DIR") or os.path.join(setting("DATA_DIR"), "checkpoints")


def cpu_limit():
    """The container's CPU limit in whole cores (at least 1), from cgroup v2 or v1."""
    try:
        with open("/sys/fs/cgroup/cpu.max") as f:
            quota, period = f.read().split()
        if quota != "max":
            return max(1, int(int(quota) / int(period)))
    except (OSError, ValueError):
        pass
    try:
        with open("/sys/fs/cgroup/cpu/cpu.cfs_quota_us") as f:
            quota = int(f.read())
        with open("/sys/fs/cgroup/cpu/cpu.cfs_period_us") as f:
            period = int(f.read())
        if quota > 0:
            return max(1, quota // period)
    except (OSError, ValueError):
        pass
    return os.cpu_count() or 1


# --------------------------------------------------------------------------------------------
# prepare
# --------------------------------------------------------------------------------------------


def prepare():
    samples, noise, seed = int(setting("SAMPLES")), float(setting("NOISE")), int(setting("SEED"))
    params = {"samples": samples, "noise": noise, "seed": seed}
    existing = read_json(dataset_path())
    if existing and existing.get("params") == params:
        log("dataset already prepared with %s; nothing to do" % params)
        return 0
    rng = random.Random(seed)
    points = []
    for i in range(samples):
        label = i % 2
        t = rng.uniform(0, math.pi)
        if label == 0:
            x, y = math.cos(t), math.sin(t)
        else:
            x, y = 1 - math.cos(t), 0.5 - math.sin(t)
        points.append([x + rng.gauss(0, noise), y + rng.gauss(0, noise), label])
    rng.shuffle(points)
    held_out = samples // 5
    write_json(dataset_path(), {"params": params, "test": points[:held_out], "train": points[held_out:]})
    log("wrote %d training and %d held-out points to %s" % (samples - held_out, held_out, dataset_path()))
    return 0


# --------------------------------------------------------------------------------------------
# the model
# --------------------------------------------------------------------------------------------


def init_weights(hidden, seed):
    rng = random.Random(seed)

    def layer(rows, cols):
        scale = math.sqrt(1.0 / cols)
        return [[rng.gauss(0, scale) for _ in range(cols)] for _ in range(rows)]

    return {
        "w1": layer(hidden, 2), "b1": [0.0] * hidden,
        "w2": layer(hidden, hidden), "b2": [0.0] * hidden,
        "w3": layer(1, hidden)[0], "b3": 0.0,
    }


def zeros_like(w):
    return {
        "w1": [[0.0] * len(r) for r in w["w1"]], "b1": [0.0] * len(w["b1"]),
        "w2": [[0.0] * len(r) for r in w["w2"]], "b2": [0.0] * len(w["b2"]),
        "w3": [0.0] * len(w["w3"]), "b3": 0.0,
    }


def forward(w, x0, x1):
    h1 = [math.tanh(r[0] * x0 + r[1] * x1 + b) for r, b in zip(w["w1"], w["b1"])]
    h2 = [math.tanh(sum(a * h for a, h in zip(r, h1)) + b) for r, b in zip(w["w2"], w["b2"])]
    z = sum(a * h for a, h in zip(w["w3"], h2)) + w["b3"]
    return h1, h2, z


def loss_and_prob(z, label):
    # Binary cross-entropy on the logit, computed stably.
    loss = max(z, 0.0) - z * label + math.log1p(math.exp(-abs(z)))
    prob = 1.0 / (1.0 + math.exp(-z)) if z >= 0 else math.exp(z) / (1.0 + math.exp(z))
    return loss, prob


def gradient(w, points):
    """Summed gradient, loss and correct count over some points."""
    g = zeros_like(w)
    total_loss, correct = 0.0, 0
    hidden = len(w["b1"])
    for x0, x1, label in points:
        h1, h2, z = forward(w, x0, x1)
        loss, prob = loss_and_prob(z, label)
        total_loss += loss
        correct += (prob >= 0.5) == (label == 1)
        dz = prob - label
        g["b3"] += dz
        dh2 = []
        for j in range(hidden):
            g["w3"][j] += dz * h2[j]
            dh2.append(dz * w["w3"][j] * (1 - h2[j] * h2[j]))
        dh1 = [0.0] * hidden
        for j in range(hidden):
            d = dh2[j]
            if d == 0.0:
                continue
            g["b2"][j] += d
            row, grow = w["w2"][j], g["w2"][j]
            for k in range(hidden):
                grow[k] += d * h1[k]
                dh1[k] += d * row[k]
        for k in range(hidden):
            d = dh1[k] * (1 - h1[k] * h1[k])
            g["b1"][k] += d
            g["w1"][k][0] += d * x0
            g["w1"][k][1] += d * x1
    return g, total_loss, correct


def add_into(total, part):
    for key in ("w1", "w2"):
        for tr, pr in zip(total[key], part[key]):
            for i, v in enumerate(pr):
                tr[i] += v
    for key in ("b1", "b2", "w3"):
        for i, v in enumerate(part[key]):
            total[key][i] += v
    total["b3"] += part["b3"]


def sgd_step(w, velocity, g, n, lr, momentum=0.9):
    scale = 1.0 / n
    for key in ("w1", "w2"):
        for wr, vr, gr in zip(w[key], velocity[key], g[key]):
            for i in range(len(wr)):
                vr[i] = momentum * vr[i] - lr * gr[i] * scale
                wr[i] += vr[i]
    for key in ("b1", "b2", "w3"):
        wr, vr, gr = w[key], velocity[key], g[key]
        for i in range(len(wr)):
            vr[i] = momentum * vr[i] - lr * gr[i] * scale
            wr[i] += vr[i]
    velocity["b3"] = momentum * velocity["b3"] - lr * g["b3"] * scale
    w["b3"] += velocity["b3"]


def learning_rate(step, steps, peak):
    warmup = max(1, steps // 20)
    if step < warmup:
        return peak * (step + 1) / warmup
    progress = (step - warmup) / max(1, steps - warmup)
    return peak * 0.5 * (1 + math.cos(math.pi * progress))


# Worker processes keep the training set; each step they get the weights and a slice of indices.
_TRAIN = None


def _worker_init(path):
    global _TRAIN
    # The parent handles SIGTERM and SIGINT and stops the pool; workers just do arithmetic.
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    _TRAIN = read_json(path)["train"]


def _worker_gradient(args):
    w, indices = args
    return gradient(w, [_TRAIN[i] for i in indices])


# --------------------------------------------------------------------------------------------
# train
# --------------------------------------------------------------------------------------------

_STOP = {"signal": None}


def _on_signal(signum, _frame):
    _STOP["signal"] = signum


def train():
    data = read_json(dataset_path())
    if data is None:
        print("No dataset at %s. Run `train.py prepare` first (in a pipeline: after: [prepare])."
              % dataset_path(), file=sys.stderr)
        return 2
    steps, batch, peak = int(setting("STEPS")), int(setting("BATCH")), float(setting("LR"))
    hidden, seed = int(setting("HIDDEN")), int(setting("SEED"))
    every = max(1, int(setting("CHECKPOINT_EVERY")))
    procs = int(setting("PROCS") or cpu_limit())
    config = {"hidden": hidden, "seed": seed, "steps": steps, "batch": batch, "lr": peak,
              "dataset": data["params"]}
    ckpt_dir = checkpoint_dir()
    ckpt_path = os.path.join(ckpt_dir, "latest.json")
    attempt = int(os.environ.get("QUARK_ATTEMPT", "1"))

    ckpt = read_json(ckpt_path)
    if ckpt is not None and ckpt["config"] != config:
        print("The checkpoint in %s was made with different settings (%s). Use another "
              "CHECKPOINT_DIR, or delete it to start over." % (ckpt_dir, ckpt["config"]),
              file=sys.stderr)
        return 2
    if ckpt is not None:
        w, velocity, start = ckpt["weights"], ckpt["velocity"], ckpt["step"]
        log("resuming from step %d of %d (attempt %d)" % (start, steps, attempt))
    else:
        w, velocity, start = init_weights(hidden, seed), None, 0
        velocity = zeros_like(w)
        log("starting fresh: %d steps of %d samples, %d hidden units (attempt %d)"
            % (steps, batch, hidden, attempt))
    resumed_from = start

    signal.signal(signal.SIGTERM, _on_signal)
    signal.signal(signal.SIGINT, _on_signal)

    metrics = quarkmetrics.Pusher()
    metrics.set("train_steps_target", steps, "Steps the run is configured for.")
    metrics.set("train_attempt", attempt, "QUARK_ATTEMPT of this run: above 1 after a retry.")
    metrics.set("train_resumed_from_step", resumed_from, "The checkpoint step this attempt started from.")
    metrics.set("train_processes", procs, "Processes computing each batch's gradient.")

    pool = None
    if procs > 1:
        pool = multiprocessing.get_context("spawn").Pool(procs, _worker_init, (dataset_path(),))
    train_set = data["train"]
    log("computing gradients in %d process%s" % (procs, "" if procs == 1 else "es"))

    def save(step, loss, accuracy):
        write_json(ckpt_path, {
            "step": step, "config": config, "weights": w, "velocity": velocity,
            "loss": loss, "accuracy": accuracy, "attempt": attempt,
            "updated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        })

    window_start, window_samples = time.monotonic(), 0
    # A resumed run starts from what the checkpoint measured, and says where it stands before
    # its first step: a run with nothing left to do still reports, so its dashboard is not empty.
    loss = accuracy = float("nan")
    if ckpt is not None:
        loss, accuracy = float(ckpt.get("loss", loss)), float(ckpt.get("accuracy", accuracy))
    if not math.isnan(loss):
        metrics.set("train_loss", loss, "Cross-entropy of the last batch.")
        metrics.set("train_accuracy", accuracy, "Accuracy on the last batch, 0 to 1.")
    metrics.set("train_step", start, "Steps done.")
    metrics.push()
    step = start
    try:
        while step < steps:
            if _STOP["signal"] is not None:
                save(step, loss, accuracy)
                log("stopped by signal %d at step %d; checkpoint written" % (_STOP["signal"], step))
                return 128 + _STOP["signal"]
            rng = random.Random(seed * 1_000_003 + step)
            indices = [rng.randrange(len(train_set)) for _ in range(batch)]
            if pool is None:
                g, total_loss, correct = gradient(w, [train_set[i] for i in indices])
            else:
                shards = [indices[i::procs] for i in range(procs)]
                g, total_loss, correct = zeros_like(w), 0.0, 0
                for part, part_loss, part_correct in pool.map(_worker_gradient, [(w, s) for s in shards]):
                    add_into(g, part)
                    total_loss += part_loss
                    correct += part_correct
            lr = learning_rate(step, steps, peak)
            sgd_step(w, velocity, g, batch, lr)
            step += 1
            loss, accuracy = total_loss / batch, correct / batch
            window_samples += batch

            if step % 10 == 0 or step == steps:
                elapsed = time.monotonic() - window_start
                throughput = window_samples / elapsed if elapsed > 0 else 0.0
                window_start, window_samples = time.monotonic(), 0
                metrics.set("train_loss", loss, "Cross-entropy of the last batch.")
                metrics.set("train_accuracy", accuracy, "Accuracy on the last batch, 0 to 1.")
                metrics.set("train_learning_rate", lr, "Learning rate of the last step.")
                metrics.set("train_samples_per_second", throughput, "Training throughput.")
                metrics.set("train_step", step, "Steps done.")
                metrics.push()
                log("step %4d/%d  loss %.4f  accuracy %.3f  lr %.4f  %.0f samples/s"
                    % (step, steps, loss, accuracy, lr, throughput))
            if step % every == 0 or step == steps:
                save(step, loss, accuracy)
    finally:
        if pool is not None:
            pool.terminate()
            pool.join()
    if resumed_from >= steps:
        log("nothing left to train: the checkpoint is at step %d of %d; last batch loss %.4f, "
            "accuracy %.3f" % (resumed_from, steps, loss, accuracy))
    else:
        log("finished %d steps (this attempt ran %d); final batch loss %.4f, accuracy %.3f"
            % (steps, steps - resumed_from, loss, accuracy))
    return 0


# --------------------------------------------------------------------------------------------
# evaluate
# --------------------------------------------------------------------------------------------


def evaluate():
    data = read_json(dataset_path())
    ckpt = read_json(os.path.join(checkpoint_dir(), "latest.json"))
    if data is None or ckpt is None:
        print("Need both %s and a checkpoint in %s. Run prepare and train first."
              % (dataset_path(), checkpoint_dir()), file=sys.stderr)
        return 2
    if ckpt["step"] < ckpt["config"]["steps"]:
        print("The checkpoint is at step %d of %d: training has not finished."
              % (ckpt["step"], ckpt["config"]["steps"]), file=sys.stderr)
        return 2
    _, total_loss, correct = gradient(ckpt["weights"], data["test"])
    n = len(data["test"])
    report = {"accuracy": correct / n, "loss": total_loss / n, "held_out": n,
              "checkpoint": ckpt["step"], "config": ckpt["config"]}
    write_json(os.path.join(setting("DATA_DIR"), "eval.json"), report)
    metrics = quarkmetrics.Pusher()
    metrics.set("eval_accuracy", report["accuracy"], "Accuracy on the held-out set.")
    metrics.set("eval_loss", report["loss"], "Cross-entropy on the held-out set.")
    metrics.push()
    log("held-out accuracy %.3f, loss %.4f over %d points" % (report["accuracy"], report["loss"], n))
    minimum = float(setting("MIN_ACCURACY"))
    if report["accuracy"] < minimum:
        print("Accuracy %.3f is below MIN_ACCURACY %.3f." % (report["accuracy"], minimum), file=sys.stderr)
        return 1
    return 0


# --------------------------------------------------------------------------------------------
# serve: a status page for the run
# --------------------------------------------------------------------------------------------


class _Status(BaseHTTPRequestHandler):
    requests_total = 0

    def _send(self, code, body, content_type):
        data = body.encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        _Status.requests_total += 1
        if self.path == "/healthz":
            return self._send(200, "ok\n", "text/plain")
        if self.path == "/metrics":
            body = ("# HELP status_requests_total Requests served.\n"
                    "# TYPE status_requests_total counter\n"
                    "status_requests_total %d\n" % _Status.requests_total)
            return self._send(200, body, "text/plain; version=0.0.4")
        ckpt = read_json(os.path.join(checkpoint_dir(), "latest.json"))
        report = read_json(os.path.join(setting("DATA_DIR"), "eval.json"))
        status = {
            "training": None if ckpt is None else {
                k: ckpt[k] for k in ("step", "loss", "accuracy", "attempt", "updated_at")
            } | {"steps": ckpt["config"]["steps"]},
            "evaluation": report,
        }
        if self.path == "/status.json":
            return self._send(200, json.dumps(status, indent=2) + "\n", "application/json")
        rows = "".join("<tr><th>%s</th><td>%s</td></tr>" % (k, v)
                       for k, v in (status["training"] or {"state": "not started"}).items())
        evaluation = "not yet" if report is None else "accuracy %.3f on %d held-out points" % (
            report["accuracy"], report["held_out"])
        page = ("<!doctype html><meta charset=utf-8><title>Training status</title>"
                "<h1>Training status</h1><table>%s</table><p>Evaluation: %s</p>"
                "<p><a href=status.json>status.json</a></p>" % (rows, evaluation))
        return self._send(200, page, "text/html; charset=utf-8")

    def log_message(self, fmt, *args):
        if self.path not in ("/healthz", "/metrics"):
            log("%s %s" % (self.address_string(), fmt % args))


def serve():
    port = int(setting("PORT"))
    server = ThreadingHTTPServer(("0.0.0.0", port), _Status)
    # Quark stops a service's pods with SIGTERM; exit at once and cleanly.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    log("serving the status of %s on port %d" % (checkpoint_dir(), port))
    server.serve_forever()
    return 0


COMMANDS = {"prepare": prepare, "train": train, "evaluate": evaluate, "serve": serve}


def main(argv):
    if len(argv) != 2 or argv[1] not in COMMANDS:
        print("usage: train.py {%s}\n\nSettings (environment):" % "|".join(COMMANDS), file=sys.stderr)
        for name, (default, text) in SETTINGS.items():
            print("  %-17s %s (default %s)" % (name, text, default or "-"), file=sys.stderr)
        return 2
    return COMMANDS[argv[1]]()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
