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
use quark_kube::{ClusterError, LogOptions, PodObservation};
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

/// The logs of `sources`, merged as lines arrive. Each source is read live if its pod exists,
/// otherwise from its archive; a source with neither is skipped.
pub async fn read(state: &AppState, sources: Vec<Source>, how: Reading) -> LogBytes {
    let now = state.now();
    let mut streams: Vec<LogBytes> = Vec::new();
    for s in sources {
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
        let raw: LogBytes = match live {
            Ok(stream) => Box::pin(stream.map(|r| r.map_err(std::io::Error::other))),
            Err(ClusterError::NotFound(_)) | Err(ClusterError::Invalid(_)) => {
                match tokio::fs::read(archive_path(state, &s.workload, &s.pod)).await {
                    Ok(bytes) => {
                        let lines = select_lines(&bytes, how.tail, how.since, now);
                        Box::pin(futures::stream::iter([Ok(Bytes::from(lines))]))
                    }
                    Err(_) => continue,
                }
            }
            Err(e) => Box::pin(futures::stream::iter([Ok(Bytes::from(format!(
                "[quark] The log of {} cannot be read right now: {e}\n",
                s.pod
            )))])),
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
