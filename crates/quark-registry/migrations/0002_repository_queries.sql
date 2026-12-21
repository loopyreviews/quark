-- Limit traversal to the requested repository instead of materializing
-- all images when listing a page. The queries now use seeded recursive CTEs.
DROP VIEW image_blobs;
CREATE INDEX tags_by_name ON tags(repo,tag COLLATE NOCASE,tag);
CREATE INDEX tags_by_push_time ON tags(repo,pushed DESC,tag);
