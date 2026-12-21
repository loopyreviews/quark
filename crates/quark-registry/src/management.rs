use super::*;
use crate::{
    distribution::{digest, name, tag},
    manifests::lookup,
};
use chrono::DateTime;
use quark_model::{ImageTag, PAGE_MAX, Page, RegistryUsage, Repository};
use sqlx::{Row, sqlite::SqliteRow};

/// Immutable reference and available OS/architecture pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// SHA-256 of the original image or index bytes.
    pub digest: String,
    /// Known platforms. Empty for artifacts and unknown platforms.
    pub platforms: Vec<String>,
}

fn timestamp(t: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_micros(t)
        .ok_or_else(|| Error::Database(sqlx::Error::Protocol("Invalid registry timestamp.".into())))
}

pub(crate) async fn exists(db: &mut SqliteConnection, repo: &str) -> Result<()> {
    sqlx::query("SELECT 1 FROM repositories WHERE name=?")
        .bind(repo)
        .fetch_optional(db)
        .await?
        .ok_or_else(unknown_repo)?;
    Ok(())
}

async fn repository(db: &mut SqliteConnection, repo: &str) -> Result<Repository> {
    let row = sqlx::query(
        "WITH RECURSIVE reachable(digest) AS (
            SELECT digest FROM tags WHERE repo=?1
            UNION
            SELECT child FROM children JOIN reachable ON parent=digest WHERE repo=?1
        )
        SELECT owner,retention,pushed,pulled,
            (SELECT count(*) FROM tags WHERE repo=?1) AS tags,
            (SELECT coalesce(sum(size),0) FROM blobs WHERE digest IN (
                SELECT blob FROM layers JOIN reachable ON parent=digest WHERE repo=?1
            )) AS size
        FROM repositories WHERE name=?1",
    )
    .bind(repo)
    .fetch_optional(db)
    .await?
    .ok_or_else(unknown_repo)?;
    Ok(Repository {
        name: repo.into(),
        owner: row.try_get("owner")?,
        // The registry knows owners by name only; the server adds their pictures.
        owner_avatar_url: None,
        tags: row.try_get("tags")?,
        size_bytes: row.try_get::<i64, _>("size")? as u64,
        pushed_at: row
            .try_get::<Option<i64>, _>("pushed")?
            .map(timestamp)
            .transpose()?,
        pulled_at: row
            .try_get::<Option<i64>, _>("pulled")?
            .map(timestamp)
            .transpose()?,
        retention: row
            .try_get::<Option<String>, _>("retention")?
            .map(|s| serde_json::from_str(&s))
            .transpose()?,
    })
}

pub(crate) async fn touch_tag(db: &mut SqliteConnection, repo: &str, tag: &str) -> Result<()> {
    // Start the untagged clock on removal or replacement, even for old images.
    sqlx::query(
        "UPDATE manifests SET touched=? WHERE repo=?
         AND digest=(SELECT digest FROM tags WHERE repo=? AND tag=?)",
    )
    .bind(now())
    .bind(repo)
    .bind(repo)
    .bind(tag)
    .execute(db)
    .await?;
    Ok(())
}
pub(crate) async fn untag(db: &mut SqliteConnection, repo: &str, tag: &str) -> Result<()> {
    touch_tag(db, repo, tag).await?;
    if sqlx::query("DELETE FROM tags WHERE repo=? AND tag=?")
        .bind(repo)
        .bind(tag)
        .execute(db)
        .await?
        .rows_affected()
        == 0
    {
        return Err(unknown_manifest());
    }
    Ok(())
}
fn in_use() -> Error {
    denied("Wait for the workloads using this image to finish before deleting it.")
}

impl Registry {
    /// Page in ascending repository name order. Pass the previous next_cursor verbatim.
    pub async fn repositories(
        &self,
        owner: Option<&str>,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<Page<Repository>> {
        let mut db = self.0.db.acquire().await?;
        let limit = limit.clamp(1, PAGE_MAX);
        let mut names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM repositories WHERE (? IS NULL OR owner=?)
             AND name>? ORDER BY name LIMIT ?",
        )
        .bind(owner)
        .bind(owner)
        .bind(cursor.unwrap_or(""))
        .bind(limit + 1)
        .fetch_all(&mut *db)
        .await?;
        let more = names.len() > limit as usize;
        names.truncate(limit as usize);
        let mut items = Vec::new();
        for repo in &names {
            items.push(repository(&mut db, repo).await?);
        }
        Ok(Page {
            items,
            next_cursor: if more { names.pop() } else { None },
        })
    }

    /// Look up one full repository path.
    pub async fn repository(&self, repo: &str) -> Result<Repository> {
        name(repo)?;
        let mut db = self.0.db.acquire().await?;
        repository(&mut db, repo).await
    }

    /// Return tags in descending push order with their current workload counts.
    pub async fn tags(&self, repo: &str) -> Result<Vec<ImageTag>> {
        name(repo)?;
        let mut db = self.0.db.acquire().await?;
        exists(&mut db, repo).await?;
        let rows = sqlx::query(
            "WITH RECURSIVE tree(root,node) AS (
                SELECT DISTINCT digest,digest FROM tags WHERE repo=?1
                UNION
                SELECT root,child FROM children JOIN tree ON parent=node WHERE repo=?1
            ), sizes AS (
                SELECT root,sum(size) AS bytes FROM (
                    SELECT DISTINCT root,blob FROM tree JOIN layers ON node=parent WHERE repo=?1
                ) JOIN blobs ON blob=digest GROUP BY root
            )
            SELECT t.*,m.platforms,coalesce(sizes.bytes,0) AS size
            FROM tags t JOIN manifests m USING(repo,digest) LEFT JOIN sizes ON root=t.digest
            WHERE t.repo=?1 ORDER BY t.pushed DESC,tag",
        )
        .bind(repo)
        .fetch_all(&mut *db)
        .await?;
        drop(db);
        let mut result = Vec::new();
        for row in rows {
            let tag: String = row.try_get("tag")?;
            let digest: String = row.try_get("digest")?;
            result.push(ImageTag {
                repository: repo.into(),
                reference: format!("{repo}:{tag}"),
                in_use: self.uses(repo, &tag, &digest).await?,
                tag,
                digest,
                platforms: serde_json::from_str(row.try_get("platforms")?)?,
                size_bytes: row.try_get::<i64, _>("size")? as u64,
                pushed_at: timestamp(row.try_get("pushed")?)?,
                pulled_at: row
                    .try_get::<Option<i64>, _>("pulled")?
                    .map(timestamp)
                    .transpose()?,
            });
        }
        Ok(result)
    }

    pub(crate) async fn uses(&self, repo: &str, tag: &str, digest: &str) -> Result<u32> {
        self.0.policy.tag_usage(repo, tag, digest).await
    }

    /// Delete one tag. Its image remains available by digest until collected.
    pub async fn delete_tag(&self, repo: &str, t: &str) -> Result<()> {
        name(repo)?;
        tag(t)?;
        let mut tx = self.0.db.begin().await?;
        let d = lookup(&mut tx, repo, t).await?;
        if self.uses(repo, t, &d).await? > 0 {
            return Err(in_use());
        }
        untag(&mut tx, repo, t).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn delete_digest(&self, repo: &str, d: &str) -> Result<()> {
        let mut tx = self.0.db.begin().await?;
        let parent: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM children WHERE repo=? AND child=?)")
                .bind(repo)
                .bind(d)
                .fetch_one(&mut *tx)
                .await?;
        if parent {
            return Err(denied("Remove the parent index before deleting its child."));
        }
        self.check_unused(&mut tx, repo, Some(d)).await?;
        if sqlx::query("DELETE FROM manifests WHERE repo=? AND digest=?")
            .bind(repo)
            .bind(d)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 0
        {
            return Err(unknown_manifest());
        }
        tx.commit().await?;
        Ok(())
    }

    async fn check_unused(
        &self,
        db: &mut SqliteConnection,
        repo: &str,
        d: Option<&str>,
    ) -> Result<()> {
        let references: Vec<String> = sqlx::query_scalar(
            "SELECT tag FROM tags WHERE repo=? AND (? IS NULL OR digest=?)
            UNION ALL SELECT digest FROM manifests WHERE repo=? AND (? IS NULL OR digest=?)",
        )
        .bind(repo)
        .bind(d)
        .bind(d)
        .bind(repo)
        .bind(d)
        .bind(d)
        .fetch_all(db)
        .await?;
        for r in references {
            if self.0.policy.in_use(repo, &r).await? > 0 {
                return Err(in_use());
            }
        }
        Ok(())
    }

    /// Remove a repository's metadata, leaving shared files for collection.
    pub async fn delete_repository(&self, repo: &str) -> Result<()> {
        name(repo)?;
        let mut tx = self.0.db.begin().await?;
        exists(&mut tx, repo).await?;
        self.check_unused(&mut tx, repo, None).await?;
        if sqlx::query("SELECT 1 FROM uploads WHERE repo=?")
            .bind(repo)
            .fetch_optional(&mut *tx)
            .await?
            .is_some()
        {
            return Err(denied(
                "Finish or cancel open uploads before deleting this repository.",
            ));
        }
        sqlx::query("DELETE FROM repositories WHERE name=?")
            .bind(repo)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Remove an account's repositories and upload sessions together. The host
    /// must exclude new pushes and submissions until the account is gone.
    pub async fn delete_owner(&self, username: &str) -> Result<u64> {
        let mut tx = self.0.db.begin().await?;
        let repos: Vec<String> = sqlx::query_scalar("SELECT name FROM repositories WHERE owner=?")
            .bind(username)
            .fetch_all(&mut *tx)
            .await?;
        for repo in repos {
            self.check_unused(&mut tx, &repo, None).await?;
        }
        sqlx::query("DELETE FROM uploads WHERE substr(repo,1,instr(repo,'/')-1)=? OR actor=?")
            .bind(username)
            .bind(username)
            .execute(&mut *tx)
            .await?;
        let removed = sqlx::query("DELETE FROM repositories WHERE owner=?")
            .bind(username)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(removed)
    }

    /// Replace a rule, or clear it to restore the configured default.
    pub async fn set_retention(&self, repo: &str, rule: Option<Retention>) -> Result<Repository> {
        name(repo)?;
        let mut db = self.0.db.acquire().await?;
        sqlx::query("UPDATE repositories SET retention=? WHERE name=?")
            .bind(rule.map(|r| serde_json::to_string(&r)).transpose()?)
            .bind(repo)
            .execute(&mut *db)
            .await?;
        repository(&mut db, repo).await
    }

    /// Resolve a local path with :tag (default latest) or @digest.
    pub async fn resolve(&self, image: &str) -> Result<Resolved> {
        let (repo, r) = if let Some((repo, d)) = image.rsplit_once('@') {
            digest(d)?;
            (repo, d)
        } else {
            let (repo, t) = image.rsplit_once(':').unwrap_or((image, "latest"));
            tag(t)?;
            (repo, t)
        };
        name(repo)?;
        let mut db = self.0.db.acquire().await?;
        let d = lookup(&mut db, repo, r).await?;
        let platforms: String = sqlx::query_scalar(
            "UPDATE manifests SET touched=? WHERE repo=? AND digest=? RETURNING platforms",
        )
        .bind(now())
        .bind(repo)
        .bind(&d)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(unknown_manifest)?;
        Ok(Resolved {
            digest: d,
            platforms: serde_json::from_str(&platforms)?,
        })
    }

    /// Unique bytes charged to an owner across all repositories.
    pub async fn owner_usage(&self, owner: &str) -> Result<u64> {
        let mut db = self.0.db.acquire().await?;
        crate::blobs::owner_bytes(&mut db, owner).await
    }

    /// Global deduplicated blob storage and last successful maintenance run.
    pub async fn usage(&self) -> Result<RegistryUsage> {
        let row: SqliteRow = sqlx::query(
            "SELECT (SELECT count(*) FROM repositories) AS repos,
                    (SELECT count(*) FROM tags) AS tags,
                    (SELECT coalesce(sum(size),0) FROM blobs) AS bytes,
                    (SELECT report FROM maintenance WHERE id=1) AS report",
        )
        .fetch_one(&self.0.db)
        .await?;
        Ok(RegistryUsage {
            repositories: row.try_get("repos")?,
            tags: row.try_get("tags")?,
            stored_bytes: row.try_get::<i64, _>("bytes")? as u64,
            free_bytes: None,
            last_gc: row
                .try_get::<Option<String>, _>("report")?
                .map(|s| serde_json::from_str(&s))
                .transpose()?,
        })
    }
}
