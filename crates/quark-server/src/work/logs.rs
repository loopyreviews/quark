//! Logs, behind one interface: live from the cluster while a pod exists, then from the archive
//! Quark writes just before deleting it.
//!
//! An archive is `<data dir>/logs/<workload id>/<pod>.log`, with a timestamp on every line. It is
//! bounded: past [`ARCHIVE_HEAD`] + [`ARCHIVE_TAIL`] bytes, the start and the end are kept with a
//! line between them saying how much was left out.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use chrono::{DateTime, Utc};
use futures::{Stream, StreamExt as _};
use quark_kube::{ClusterError, ContainerState, LogOptions, PodObservation};
use quark_store::PodRow;

use crate::state::AppState;

/// Bytes kept from the start of a long log.
pub const ARCHIVE_HEAD: usize = 256 * 1024;
/// Bytes kept from the end of a long log.
pub const ARCHIVE_TAIL: usize = 1024 * 1024;

/// A stream of log bytes.
pub type LogBytes = Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send>>;

/// Where the archive of `pod` of `workload` lives.
pub fn archive_path(state: &AppState, workload: &str, pod: &str) -> PathBuf {
    state
        .config
        .data_dir
        .join("logs")
        .join(workload)
        .join(format!("{pod}.log"))
}

/// Archives a pod's log before it is deleted. Keeps the head and the tail of a long log.
pub async fn archive(state: &AppState, row: &PodRow, obs: &PodObservation) -> anyhow::Result<()> {
    if super::super::control::pods::ran_from(obs).is_none() {
        return Ok(());
    }
    let stream = state
        .cluster
        .logs(
            &row.namespace,
            &row.name,
            LogOptions {
                timestamps: true,
                ..LogOptions::default()
            },
        )
        .await;
    let mut stream = match stream {
        Ok(s) => s,
        Err(ClusterError::NotFound(_)) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut head = Vec::new();
    let mut tail: VecDeque<u8> = VecDeque::new();
    let mut dropped = 0usize;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!(pod = %row.name, error = %e, "a log ended early while archiving");
                break;
            }
        };
        let mut rest: &[u8] = &chunk;
        if head.len() < ARCHIVE_HEAD {
            let n = (ARCHIVE_HEAD - head.len()).min(rest.len());
            head.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
        }
        tail.extend(rest);
        if tail.len() > ARCHIVE_TAIL {
            let over = tail.len() - ARCHIVE_TAIL;
            tail.drain(..over);
            dropped += over;
        }
    }
    let mut out = head;
    if dropped > 0 {
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend_from_slice(
            format!("[quark] {dropped} bytes of this log were left out of the archive.\n")
                .as_bytes(),
        );
        // Start the tail at a line boundary.
        while tail.front().is_some_and(|b| *b != b'\n') {
            tail.pop_front();
        }
        tail.pop_front();
    }
    out.extend(tail);
    let path = archive_path(state, &row.workload_id, &row.name);
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let tmp = path.with_extension("log.tmp");
    tokio::fs::write(&tmp, &out).await?;
    tokio::fs::rename(&tmp, &path).await?;
    Ok(())
}

/// Removes every archived log of a workload.
pub async fn forget(state: &AppState, workload: &str) {
    let dir = state.config.data_dir.join("logs").join(workload);
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(workload, error = %e, "cannot remove archived logs"),
    }
}

/// One pod's log to read.
#[derive(Clone, Debug)]
pub struct Source {
    pub workload: String,
    pub namespace: String,
    pub pod: String,
    /// Put before every line, like `[w0] `.
    pub prefix: Option<String>,
}

/// How to read.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    pub follow: bool,
    pub tail: Option<u32>,
    pub since: Option<Duration>,
    pub timestamps: bool,
}

/// How often a followed log looks for a container that has not started, and the first pause
/// before a log whose stream ended is read on.
const LOOK: Duration = Duration::from_millis(500);
/// The longest pause before a log is read on, reached when looking again finds nothing new.
const LOOK_MAX: Duration = Duration::from_secs(5);
/// The longest run of bytes without a newline that a followed log holds back as one line.
const LINE_MAX: usize = 256 * 1024;

/// What opening one pod's log found.
enum Opened {
    /// Bytes to read: the live log, or the archive.
    Bytes(LogBytes),
    /// No pod by that name, or its container has not started, and nothing archived.
    NotYet,
    /// The container has started and the cluster cannot read its log.
    Failed,
}

async fn open(state: &AppState, s: &Source, how: Reading, now: DateTime<Utc>) -> Opened {
    let live = state
        .cluster
        .logs(
            &s.namespace,
            &s.pod,
            LogOptions {
                follow: how.follow,
                tail_lines: how.tail,
                since_seconds: how
                    .since
                    .map(|d| u32::try_from(d.as_secs().max(1)).unwrap_or(u32::MAX)),
                timestamps: true,
                previous: false,
            },
        )
        .await;
    let refused = match live {
        Ok(stream) => {
            return Opened::Bytes(Box::pin(stream.map(|r| r.map_err(std::io::Error::other))));
        }
        Err(e) => e,
    };
    // A pod that is gone answers "not found" and a container that has not started "invalid",
    // but not on every node: some answer a log that does not exist yet with a failure of their
    // own, so the pod itself is asked before a failure is believed.
    let nothing_to_read = matches!(
        refused,
        ClusterError::NotFound(_) | ClusterError::Invalid(_)
    ) || !started(state, s).await;
    if nothing_to_read {
        return match tokio::fs::read(archive_path(state, &s.workload, &s.pod)).await {
            Ok(bytes) => {
                let lines = select_lines(&bytes, how.tail, how.since, now);
                Opened::Bytes(Box::pin(futures::stream::iter([Ok(Bytes::from(lines))])))
            }
            Err(_) => Opened::NotYet,
        };
    }
    // What the cluster said can name a node's own paths and addresses, which are not the
    // reader's to see: it goes to the server's log, and the reader is told only that it failed.
    tracing::warn!(pod = %s.pod, namespace = %s.namespace, error = %refused, "cannot read a log");
    Opened::Failed
}

/// The line a reader is sent in place of a log that cannot be read.
fn unreadable(s: &Source) -> Bytes {
    Bytes::from(format!(
        "[quark] The log of {} cannot be read right now.\n",
        s.pod
    ))
}

/// Whether the pod's container has started, as far as the cluster can say. When it cannot say,
/// the answer is yes: a failure to read is then reported instead of waited out.
async fn started(state: &AppState, s: &Source) -> bool {
    match state.cluster.get_pod(&s.namespace, &s.pod).await {
        Ok(obs) => crate::control::pods::ran_from(&obs).is_some(),
        Err(ClusterError::NotFound(_)) => false,
        Err(_) => true,
    }
}

/// Where a reader is in one pod's log: the time on the last line sent. A log read again from
/// its start is passed over up to there, so a stream that was cut short is picked up at the
/// next line, with none lost and none sent twice.
#[derive(Debug, Default)]
struct Cursor {
    /// The time on the last line sent.
    at: Option<DateTime<Utc>>,
    /// How many of the lines sent carry that time.
    same: u32,
    /// While a log is read again: how many lines at `at` are still to be passed over.
    passing: Option<u32>,
}

impl Cursor {
    /// A log is about to be read from its start.
    fn again(&mut self) {
        self.passing = self.at.map(|_| self.same);
    }

    /// Whether the reader has not been sent `line`, which is then counted as sent.
    fn admit(&mut self, line: &[u8]) -> bool {
        // A line without a time cannot be placed. Sending it twice beats dropping it.
        let Some((t, _)) = stamp_of(line) else {
            return true;
        };
        if let (Some(left), Some(at)) = (self.passing, self.at) {
            if t < at {
                return false;
            }
            if t == at && left > 0 {
                self.passing = Some(left - 1);
                return false;
            }
            self.passing = None;
        }
        if self.at == Some(t) {
            self.same += 1;
        } else {
            self.at = Some(t);
            self.same = 1;
        }
        true
    }

    /// Takes the whole lines out of `buf` and returns those the reader has not been sent.
    fn fresh(&mut self, buf: &mut BytesMut) -> BytesMut {
        let mut out = BytesMut::new();
        loop {
            let line = match buf.iter().position(|b| *b == b'\n') {
                Some(i) => buf.split_to(i + 1),
                None if buf.len() > LINE_MAX => {
                    let mut line = buf.split();
                    line.extend_from_slice(b"\n");
                    line
                }
                None => break,
            };
            if self.admit(&line) {
                out.extend_from_slice(&line);
            }
        }
        out
    }
}

/// What a pod whose log stream ended will do next.
enum Next {
    /// Its container runs: there is more to read.
    More,
    /// It will write nothing more.
    Over,
}

/// Waits until it is known whether the pod writes on. `None` when the server stops first.
async fn next(
    state: &AppState,
    s: &Source,
    stop: &mut tokio::sync::watch::Receiver<bool>,
) -> Option<Next> {
    loop {
        match state.cluster.get_pod(&s.namespace, &s.pod).await {
            Err(ClusterError::NotFound(_)) => return Some(Next::Over),
            Ok(obs) if matches!(obs.phase.as_str(), "Succeeded" | "Failed") => {
                return Some(Next::Over);
            }
            Ok(obs) if matches!(obs.state, ContainerState::Running { .. }) => {
                return Some(Next::More);
            }
            // Between two runs of a service's container, or the cluster cannot say: it writes
            // on for as long as Quark keeps the pod.
            Ok(_) | Err(_) => {
                if !matches!(state.store.pod_by_name(&s.pod).await, Ok(Some(_))) {
                    return Some(Next::Over);
                }
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = AppState::stopping(stop) => return None,
        }
    }
}

/// One pod's log, followed until the pod will write nothing more.
///
/// The log begins when the container does. A pod is created a moment after its job is admitted
/// and its container starts a moment after that, and a reader who follows from the start
/// arrives in between: ending the stream there would hand the reader of a short job nothing.
/// However long an image takes to pull, the wait lasts for as long as Quark wants the pod.
///
/// A stream the cluster cuts short is not the end either. A node that restarts, a connection
/// that drops and a service's container that starts again all end the stream while the pod
/// goes on writing, so the log is read again and passed over up to the last line sent.
fn followed(state: AppState, s: Source, how: Reading) -> LogBytes {
    Box::pin(async_stream::stream! {
        let mut stop = state.shutdown_signal();
        let mut how = how;
        let mut cursor = Cursor::default();
        let mut pause = LOOK;
        let mut said_unreadable = false;
        loop {
            // Asked before the log is opened: a pod let go in between has its archive by then.
            let wanted = matches!(state.store.pod_by_name(&s.pod).await, Ok(Some(_)));
            let mut broke = false;
            let mut rest = BytesMut::new();
            match open(&state, &s, how, state.now()).await {
                Opened::Bytes(mut raw) => {
                    said_unreadable = false;
                    cursor.again();
                    loop {
                        match raw.next().await {
                            Some(Ok(chunk)) => {
                                rest.extend_from_slice(&chunk);
                                let out = cursor.fresh(&mut rest);
                                if !out.is_empty() {
                                    pause = LOOK;
                                    yield Ok(out.freeze());
                                }
                            }
                            Some(Err(e)) => {
                                tracing::debug!(pod = %s.pod, error = %e, "a followed log broke off");
                                broke = true;
                                break;
                            }
                            None => break,
                        }
                    }
                }
                Opened::NotYet => {
                    if !wanted {
                        return;
                    }
                    // `tail` and `since` choose among lines written before the reader came,
                    // and a container that starts after that wrote none of its lines by then.
                    how.tail = None;
                    how.since = None;
                    tokio::select! {
                        _ = tokio::time::sleep(LOOK) => {}
                        _ = AppState::stopping(&mut stop) => return,
                    }
                    continue;
                }
                Opened::Failed => {
                    if !said_unreadable {
                        said_unreadable = true;
                        yield Ok(unreadable(&s));
                    }
                    broke = true;
                }
            }
            match next(&state, &s, &mut stop).await {
                None => return,
                Some(Next::Over) => {
                    if broke {
                        // Whatever was written after the break is in the pod's log or in its
                        // archive: read it once more, to the end.
                        let all = Reading { follow: false, tail: None, since: None, ..how };
                        rest.clear();
                        if let Opened::Bytes(mut raw) = open(&state, &s, all, state.now()).await {
                            cursor.again();
                            while let Some(Ok(chunk)) = raw.next().await {
                                rest.extend_from_slice(&chunk);
                                let out = cursor.fresh(&mut rest);
                                if !out.is_empty() {
                                    yield Ok(out.freeze());
                                }
                            }
                        }
                    }
                    // A last line without its newline is whole now that nothing follows it.
                    if !rest.is_empty() {
                        rest.extend_from_slice(b"\n");
                        if cursor.admit(&rest) {
                            yield Ok(rest.freeze());
                        }
                    }
                    return;
                }
                Some(Next::More) => {
                    // Read on. With a line already sent, the whole log is read and passed over
                    // up to it; with none, the reader's first question still stands.
                    if cursor.at.is_some() {
                        how.tail = None;
                        how.since = None;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(pause) => {}
                        _ = AppState::stopping(&mut stop) => return,
                    }
                    pause = (pause * 2).min(LOOK_MAX);
                }
            }
        }
    })
}

/// The logs of `sources`, merged as lines arrive. Each source is read live if its pod exists,
/// otherwise from its archive, and a source with neither is skipped. A reader who follows is
/// sent each pod's log from when its container starts until the pod will write nothing more.
pub async fn read(state: &AppState, sources: Vec<Source>, how: Reading) -> LogBytes {
    let now = state.now();
    let mut streams: Vec<LogBytes> = Vec::new();
    for s in sources {
        let raw: LogBytes = if how.follow {
            followed(state.clone(), s.clone(), how)
        } else {
            match open(state, &s, how, now).await {
                Opened::Bytes(raw) => raw,
                Opened::Failed => Box::pin(futures::stream::iter([Ok(unreadable(&s))])),
                Opened::NotYet => continue,
            }
        };
        streams.push(Box::pin(lines(raw, s.prefix, how.timestamps)));
    }
    Box::pin(futures::stream::select_all(streams))
}

/// The last `tail` lines of an archive newer than `since`.
fn select_lines(
    bytes: &[u8],
    tail: Option<u32>,
    since: Option<Duration>,
    now: DateTime<Utc>,
) -> Vec<u8> {
    let cutoff = since.and_then(|d| chrono::TimeDelta::from_std(d).ok().map(|d| now - d));
    let mut kept: Vec<&[u8]> = bytes
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| match (cutoff, stamp_of(line)) {
            (Some(c), Some((t, _))) => t >= c,
            _ => true,
        })
        .collect();
    if let Some(n) = tail {
        let skip = kept.len().saturating_sub(n as usize);
        kept.drain(..skip);
    }
    kept.concat()
}

/// The leading RFC 3339 timestamp of a line and the length it takes with its space.
fn stamp_of(line: &[u8]) -> Option<(DateTime<Utc>, usize)> {
    let space = line.iter().position(|b| *b == b' ')?;
    let text = std::str::from_utf8(&line[..space]).ok()?;
    let t = DateTime::parse_from_rfc3339(text).ok()?;
    Some((t.with_timezone(&Utc), space + 1))
}

/// Splits a byte stream into lines, drops the timestamps unless asked for, and adds the prefix.
fn lines(
    mut raw: LogBytes,
    prefix: Option<String>,
    timestamps: bool,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut buf = BytesMut::new();
        loop {
            match raw.next().await {
                Some(Ok(chunk)) => {
                    buf.extend_from_slice(&chunk);
                    let mut out = BytesMut::new();
                    while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                        let line = buf.split_to(i + 1);
                        emit(&mut out, &line, prefix.as_deref(), timestamps);
                    }
                    if !out.is_empty() {
                        yield Ok(out.freeze());
                    }
                }
                Some(Err(e)) => {
                    yield Err(e);
                    break;
                }
                None => {
                    if !buf.is_empty() {
                        let mut out = BytesMut::new();
                        let line = std::mem::take(&mut buf);
                        emit(&mut out, &line, prefix.as_deref(), timestamps);
                        out.extend_from_slice(b"\n");
                        yield Ok(out.freeze());
                    }
                    break;
                }
            }
        }
    }
}

fn emit(out: &mut BytesMut, line: &[u8], prefix: Option<&str>, timestamps: bool) {
    if let Some(p) = prefix {
        out.extend_from_slice(p.as_bytes());
    }
    let body = match (timestamps, stamp_of(line)) {
        (false, Some((_, n))) => &line[n..],
        _ => line,
    };
    out.extend_from_slice(body);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a reader is sent of `log`, read from its start.
    fn sent(cursor: &mut Cursor, log: &str) -> String {
        cursor.again();
        let mut buf = BytesMut::from(log.as_bytes());
        let out = cursor.fresh(&mut buf);
        assert!(buf.is_empty(), "{log:?} ends in a whole line");
        String::from_utf8(out.to_vec()).unwrap()
    }

    #[test]
    fn a_log_read_again_is_picked_up_at_the_next_line() {
        let one = "2026-01-01T00:00:00.5Z one\n";
        let two = "2026-01-01T00:00:01Z two\n";
        let three = "2026-01-01T00:00:02Z three\n";
        let mut c = Cursor::default();
        assert_eq!(sent(&mut c, &format!("{one}{two}")), format!("{one}{two}"));
        // Cut after two: read again, only what is new is sent.
        assert_eq!(sent(&mut c, &format!("{one}{two}{three}")), three);
        assert_eq!(sent(&mut c, &format!("{one}{two}{three}")), "");
        // A container that started again has a log of its own, all of it newer.
        let four = "2026-01-01T00:00:09Z four\n";
        assert_eq!(sent(&mut c, four), four);
    }

    #[test]
    fn lines_that_share_a_time_are_counted_not_dropped() {
        let a = "2026-01-01T00:00:00Z a\n";
        let b = "2026-01-01T00:00:00Z b\n";
        let c3 = "2026-01-01T00:00:00Z c\n";
        let d = "2026-01-01T00:00:01Z d\n";
        let mut c = Cursor::default();
        assert_eq!(sent(&mut c, &format!("{a}{b}")), format!("{a}{b}"));
        // The stream was cut between b and c, which carry one time.
        assert_eq!(sent(&mut c, &format!("{a}{b}{c3}{d}")), format!("{c3}{d}"));
        assert_eq!(sent(&mut c, &format!("{a}{b}{c3}{d}")), "");
    }

    #[test]
    fn a_cursor_holds_back_half_a_line_and_lets_through_what_it_cannot_place() {
        let mut c = Cursor::default();
        let mut buf = BytesMut::from(&b"2026-01-01T00:00:00Z whole\n2026-01-01T00:00:01Z ha"[..]);
        assert_eq!(&c.fresh(&mut buf)[..], b"2026-01-01T00:00:00Z whole\n");
        assert_eq!(&buf[..], b"2026-01-01T00:00:01Z ha");
        buf.extend_from_slice(b"lf\n");
        assert_eq!(&c.fresh(&mut buf)[..], b"2026-01-01T00:00:01Z half\n");
        // A line with no time on it is sent, even while older lines are passed over.
        let log = "2026-01-01T00:00:00Z whole\n[quark] 12 bytes of this log were left out of the archive.\n2026-01-01T00:00:01Z half\n2026-01-01T00:00:02Z new\n";
        assert_eq!(
            sent(&mut c, log),
            "[quark] 12 bytes of this log were left out of the archive.\n2026-01-01T00:00:02Z new\n"
        );
        // A run with no newline is cut into a line once it is too long to hold.
        let mut c = Cursor::default();
        let mut buf = BytesMut::from(&vec![b'x'; LINE_MAX + 1][..]);
        let out = c.fresh(&mut buf);
        assert_eq!(out.len(), LINE_MAX + 2);
        assert!(buf.is_empty() && out.ends_with(b"\n"));
    }

    #[test]
    fn archives_are_filtered_by_time_and_tail() {
        let log =
            b"2026-01-01T00:00:00Z one\n2026-01-01T00:00:10Z two\n2026-01-01T00:00:20Z three\n";
        let now: DateTime<Utc> = "2026-01-01T00:00:25Z".parse().unwrap();
        let all = select_lines(log, None, None, now);
        assert_eq!(all, log.to_vec());
        let recent = select_lines(log, None, Some(Duration::from_secs(16)), now);
        assert_eq!(
            String::from_utf8(recent).unwrap(),
            "2026-01-01T00:00:10Z two\n2026-01-01T00:00:20Z three\n"
        );
        let last = select_lines(log, Some(1), None, now);
        assert_eq!(
            String::from_utf8(last).unwrap(),
            "2026-01-01T00:00:20Z three\n"
        );
    }

    #[test]
    fn lines_lose_their_timestamps_and_gain_a_prefix() {
        let mut out = BytesMut::new();
        emit(
            &mut out,
            b"2026-01-01T00:00:00Z hello\n",
            Some("[w1] "),
            false,
        );
        emit(&mut out, b"no stamp here\n", None, false);
        emit(&mut out, b"2026-01-01T00:00:00Z kept\n", None, true);
        assert_eq!(
            &out[..],
            b"[w1] hello\nno stamp here\n2026-01-01T00:00:00Z kept\n"
        );
    }

    #[tokio::test]
    async fn partial_lines_are_joined_across_chunks() {
        let raw: LogBytes = Box::pin(futures::stream::iter([
            Ok(Bytes::from_static(b"2026-01-01T00:00:00Z hel")),
            Ok(Bytes::from_static(b"lo\nlast")),
        ]));
        let got: Vec<u8> = lines(raw, None, false)
            .map(|r| r.unwrap().to_vec())
            .concat()
            .await;
        assert_eq!(got, b"hello\nlast\n");
    }
}
