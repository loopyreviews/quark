CREATE TABLE repositories (
    name TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    pushed INTEGER, pulled INTEGER, retention TEXT
);
CREATE INDEX by_owner ON repositories(owner, name);

-- The physical object survives removal of its last link until the next sweep.
CREATE TABLE blobs (
    digest TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    created INTEGER NOT NULL
);
CREATE TABLE links (
    repo TEXT NOT NULL REFERENCES repositories(name) ON DELETE CASCADE,
    digest TEXT NOT NULL REFERENCES blobs(digest),
    touched INTEGER NOT NULL,
    PRIMARY KEY(repo, digest)
);
CREATE INDEX links_by_digest ON links(digest);

CREATE TABLE uploads (
    id TEXT PRIMARY KEY, repo TEXT NOT NULL, actor TEXT NOT NULL,
    offset INTEGER NOT NULL DEFAULT 0, touched INTEGER NOT NULL
);
CREATE INDEX uploads_by_repo ON uploads(repo);

CREATE TABLE manifests (
    repo TEXT NOT NULL REFERENCES repositories(name) ON DELETE CASCADE,
    digest TEXT NOT NULL, media TEXT NOT NULL, body BLOB NOT NULL,
    subject TEXT, artifact TEXT, annotations TEXT, platforms TEXT NOT NULL,
    touched INTEGER NOT NULL,
    PRIMARY KEY(repo, digest)
);
CREATE INDEX referrers ON manifests(repo, subject, artifact);

CREATE TABLE layers (
    repo TEXT NOT NULL, parent TEXT NOT NULL, blob TEXT NOT NULL,
    PRIMARY KEY(repo, parent, blob),
    FOREIGN KEY(repo, parent) REFERENCES manifests(repo, digest) ON DELETE CASCADE,
    FOREIGN KEY(repo, blob) REFERENCES links(repo, digest) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX by_layer ON layers(repo, blob);
CREATE TABLE children (
    repo TEXT NOT NULL, parent TEXT NOT NULL, child TEXT NOT NULL,
    PRIMARY KEY(repo, parent, child),
    FOREIGN KEY(repo, parent) REFERENCES manifests(repo, digest) ON DELETE CASCADE,
    FOREIGN KEY(repo, child) REFERENCES manifests(repo, digest) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX by_child ON children(repo, child);
CREATE TABLE tags (
    repo TEXT NOT NULL, tag TEXT NOT NULL, digest TEXT NOT NULL,
    pushed INTEGER NOT NULL, pulled INTEGER,
    PRIMARY KEY(repo, tag),
    FOREIGN KEY(repo, digest) REFERENCES manifests(repo, digest) ON DELETE CASCADE
);
CREATE INDEX by_manifest ON tags(repo, digest);

-- A digest may be shared by several tags and by nested indexes.
CREATE VIEW image_blobs AS
WITH RECURSIVE tree(repo, root, node) AS (
    SELECT repo, digest, digest FROM manifests
    UNION
    SELECT tree.repo, root, child FROM tree JOIN children c
        ON c.repo=tree.repo AND c.parent=tree.node
)
SELECT DISTINCT tree.repo AS repo, root, blob FROM tree
JOIN layers l ON l.repo=tree.repo AND l.parent=tree.node;

CREATE TABLE maintenance (id INTEGER PRIMARY KEY, report TEXT NOT NULL);

-- Count once per owner, even for layers mounted into other repositories.
-- Derive the owner from the path because a cascading delete may have already
-- removed the repository row by the time its link trigger runs.
CREATE TABLE owner_blobs (
    owner TEXT NOT NULL, digest TEXT NOT NULL, size INTEGER NOT NULL,
    links INTEGER NOT NULL, PRIMARY KEY(owner,digest)
);
CREATE TRIGGER charge AFTER INSERT ON links BEGIN
    INSERT INTO owner_blobs(owner,digest,size,links)
    SELECT substr(NEW.repo,1,instr(NEW.repo,'/')-1), NEW.digest, size, 1
    FROM blobs WHERE digest=NEW.digest
    ON CONFLICT(owner,digest) DO UPDATE SET links=links+1;
END;
CREATE TRIGGER release_charge AFTER DELETE ON links BEGIN
    UPDATE owner_blobs SET links=links-1
        WHERE owner=substr(OLD.repo,1,instr(OLD.repo,'/')-1) AND digest=OLD.digest;
    DELETE FROM owner_blobs WHERE owner=substr(OLD.repo,1,instr(OLD.repo,'/')-1)
        AND digest=OLD.digest AND links=0;
END;
