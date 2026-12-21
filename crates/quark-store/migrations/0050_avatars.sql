-- Profile pictures: at most one per user, gone with the user. The bytes live apart from `users` so
-- that reading a user never reads a picture. `version` is a digest of the bytes: it is part of
-- the picture's URL, so the bytes behind one URL never change.
CREATE TABLE avatars (
    user_id      TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    version      TEXT NOT NULL,
    content_type TEXT NOT NULL,                  -- image/png | image/jpeg | image/webp
    bytes        BLOB NOT NULL,
    updated_at   INTEGER NOT NULL
) STRICT;
