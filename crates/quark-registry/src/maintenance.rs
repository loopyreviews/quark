use super::*;
use crate::{blobs::remove, distribution::digest, management::untag};
use quark_model::GcReport;
use std::collections::{HashMap, HashSet};
use tokio::fs;

fn matches(pattern: &str, tag: &str) -> bool {
    // Only '*' is special. Walk forward to the next literal run, reserving
    // the suffix so a repeated literal cannot steal the final match.
    let Some((first, rest)) = pattern.split_once('*') else {
        return pattern == tag;
    };
    let Some(tag) = tag.strip_prefix(first) else {
        return false;
    };
    let Some((middle, last)) = rest.rsplit_once('*') else {
        return tag.ends_with(rest);
    };
    let Some(mut tag) = tag.strip_suffix(last) else {
        return false;
    };
    for part in middle.split('*').filter(|s| !s.is_empty()) {
        let Some((_, tail)) = tag.split_once(part) else {
            return false;
        };
        tag = tail;
    }
    true
}

fn keep(rule: &Retention, index: usize, tag: &str, recent: i64, at: i64) -> bool {
    rule.keep_last.is_some_and(|n| index < n as usize)
        || rule
            .keep_within
            .is_some_and(|age| recent >= cutoff(at, Duration::from_secs(age.0)))
        || rule.keep_tags.iter().any(|p| matches(p, tag))
}

async fn rules(db: &mut SqliteConnection, default: &Retention) -> Result<Vec<(String, Retention)>> {
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT name,retention FROM repositories")
            .fetch_all(db)
            .await?;
    rows.into_iter()
        .map(|(repo, json)| {
            let rule = json
                .map(|s| serde_json::from_str(&s))
                .transpose()?
                .unwrap_or_else(|| default.clone());
            Ok((repo, rule))
        })
        .collect()
}

impl Registry {
    /// Prune unprotected tags and return their count. Does not unlink files.
    pub async fn run_retention(&self) -> Result<u32> {
        let mut tx = self.0.db.begin().await?;
        let at = now();
        let mut removed = 0;
        for (repo, rule) in rules(&mut tx, &self.0.config.retention).await? {
            let tags = sqlx::query_as::<_, (String, String, i64)>(
                "SELECT tag,digest,max(pushed,coalesce(pulled,0))
                 FROM tags WHERE repo=? ORDER BY pushed DESC,tag",
            )
            .bind(&repo)
            .fetch_all(&mut *tx)
            .await?;
            for (index, (tag, d, recent)) in tags.into_iter().enumerate() {
                if !keep(&rule, index, &tag, recent, at) && self.uses(&repo, &tag, &d).await? == 0 {
                    untag(&mut tx, &repo, &tag).await?;
                    removed += 1;
                }
            }
        }
        tx.commit().await?;
        Ok(removed)
    }

    /// Apply retention and then collect unreferenced content and expired uploads.
    pub async fn gc(&self) -> Result<GcReport> {
        let started = Utc::now();
        let count = self.run_retention().await?;
        self.collect(started, count).await
    }

    /// Collect without applying tag retention.
    pub async fn garbage_collect(&self) -> Result<GcReport> {
        self.collect(Utc::now(), 0).await
    }

    async fn collect(
        &self,
        started_at: chrono::DateTime<Utc>,
        tags_removed: u32,
    ) -> Result<GcReport> {
        let mut report = GcReport {
            started_at,
            finished_at: started_at,
            tags_removed,
            manifests_removed: 0,
            blobs_removed: 0,
            bytes_freed: 0,
            error: None,
        };
        let at = started_at.timestamp_micros();
        let grace = cutoff(at, self.0.config.grace);
        // A manifest PUT takes a read guard *before* reading its body. The
        // collector waits for those transactions, then excludes new PUTs.
        // The single DB connection serializes mark/sweep with tag changes,
        // mounts, and publication. Protect entire repositories with an open
        // upload, since its eventual manifest may reuse any existing layer.
        // Leases bridge requests, including a dedup HEAD followed by a PUT.
        let _guard = self.0.collection.write().await;
        let mut tx = self.0.db.begin().await?;
        let stale: Vec<String> = sqlx::query_scalar("SELECT id FROM uploads WHERE touched<?")
            .bind(cutoff(at, self.0.config.upload_timeout))
            .fetch_all(&mut *tx)
            .await?;
        for id in stale {
            if let Ok(_lock) = self.upload_lock(&id).try_lock() {
                sqlx::query("DELETE FROM uploads WHERE id=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        for (repo, rule) in rules(&mut tx, &self.0.config.retention).await? {
            if sqlx::query("SELECT 1 FROM uploads WHERE repo=? LIMIT 1")
                .bind(&repo)
                .fetch_optional(&mut *tx)
                .await?
                .is_some()
            {
                continue;
            }
            let before = grace.min(cutoff(at, Duration::from_secs(rule.untagged_after.0)));
            report.manifests_removed += self.prune(&mut tx, &repo, before).await?;
            sqlx::query(
                "DELETE FROM links WHERE repo=? AND touched<? AND NOT EXISTS(
                SELECT 1 FROM layers WHERE repo=links.repo AND blob=links.digest)",
            )
            .bind(&repo)
            .bind(grace)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        // First commit all logical removals. A failed unlink or crash now
        // leaves a retriable, unreferenced blob. Recheck before each unlink.
        self.sweep(grace, &mut report).await?;
        report.finished_at = Utc::now();
        sqlx::query("INSERT OR REPLACE INTO maintenance(id,report) VALUES(1,?)")
            .bind(serde_json::to_string(&report)?)
            .execute(&self.0.db)
            .await?;
        Ok(report)
    }

    async fn prune(&self, db: &mut SqliteConnection, repo: &str, before: i64) -> Result<u32> {
        let rows = sqlx::query_as::<_, (String, bool)>(
            "SELECT digest, touched>=? OR EXISTS(
                SELECT 1 FROM tags t WHERE t.repo=m.repo AND t.digest=m.digest
             ) FROM manifests m WHERE repo=?",
        )
        .bind(before)
        .bind(repo)
        .fetch_all(&mut *db)
        .await?;
        let mut pending = Vec::new();
        let mut dead = HashSet::new();
        for (d, root) in rows {
            if root || self.0.policy.in_use(repo, &d).await? > 0 {
                pending.push(d.clone());
            }
            dead.insert(d);
        }
        // A live index keeps its children, and a live subject keeps its
        // referrers (signatures can themselves have signatures).
        let edges: Vec<(String, String)> = sqlx::query_as(
            "SELECT parent,child FROM children WHERE repo=?
            UNION ALL SELECT subject,digest FROM manifests WHERE repo=? AND subject IS NOT NULL",
        )
        .bind(repo)
        .bind(repo)
        .fetch_all(&mut *db)
        .await?;
        let mut graph = HashMap::<String, Vec<String>>::new();
        for (parent, child) in edges {
            graph.entry(parent).or_default().push(child);
        }
        while let Some(d) = pending.pop() {
            if dead.remove(&d)
                && let Some(children) = graph.remove(&d)
            {
                pending.extend(children);
            }
        }
        for d in &dead {
            sqlx::query("DELETE FROM manifests WHERE repo=? AND digest=?")
                .bind(repo)
                .bind(d)
                .execute(&mut *db)
                .await?;
        }
        Ok(dead.len() as u32)
    }

    async fn sweep(&self, grace: i64, report: &mut GcReport) -> Result<()> {
        let mut uploads = fs::read_dir(self.0.root.join("uploads")).await?;
        while let Some(entry) = uploads.next_entry().await? {
            let id = entry.file_name().to_string_lossy().into_owned();
            if uuid::Uuid::try_parse(&id).is_err() {
                continue;
            }
            if let Ok(_lock) = self.upload_lock(&id).try_lock()
                && sqlx::query("SELECT 1 FROM uploads WHERE id=?")
                    .bind(&id)
                    .fetch_optional(&self.0.db)
                    .await?
                    .is_none()
            {
                remove(&entry.path()).await?;
            }
        }
        let mut db = self.0.db.acquire().await?;
        let candidates: Vec<(String, i64)> = sqlx::query_as(
            "SELECT digest,size FROM blobs b WHERE created<? AND NOT EXISTS(
            SELECT 1 FROM links WHERE digest=b.digest)",
        )
        .bind(grace)
        .fetch_all(&mut *db)
        .await?;
        // Keep the DB connection until removal has finished, even if the
        // caller disconnects. Otherwise a delayed unlink can race a re-push.
        for (d, size) in candidates {
            digest(&d)?;
            if unlink(self.blob_path(&d))? {
                report.blobs_removed += 1;
                report.bytes_freed += size as u64;
            }
            sqlx::query("DELETE FROM blobs WHERE digest=?")
                .bind(&d)
                .execute(&mut *db)
                .await?;
        }
        // A crash between the rename and commit may have stranded a file.
        let known: HashSet<String> = sqlx::query_scalar("SELECT digest FROM blobs")
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
        let mut blobs = fs::read_dir(self.0.root.join("blobs")).await?;
        while let Some(entry) = blobs.next_entry().await? {
            let d = entry.file_name().to_string_lossy().into_owned();
            if digest(&d).is_err() || known.contains(&d) {
                continue;
            }
            let meta = entry.metadata().await?;
            if chrono::DateTime::<Utc>::from(meta.modified()?).timestamp_micros() < grace
                && unlink(entry.path())?
            {
                report.blobs_removed += 1;
                report.bytes_freed += meta.len();
            }
        }
        Ok(())
    }
}

// This operation must not outlive its guard. Do not spawn a detached unlink.
fn unlink(path: PathBuf) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_glob() {
        for (pattern, value, expected) in [
            ("*", "", true),
            ("v*.*.1", "v2.3.1", true),
            ("v*.*.1", "v2.1", false),
            ("a*a", "a", false),
            ("x**x", "xx", true),
            ("a.b", "axb", false),
        ] {
            assert_eq!(matches(pattern, value), expected);
        }
    }
}
