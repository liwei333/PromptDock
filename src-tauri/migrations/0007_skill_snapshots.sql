CREATE TABLE sh_skill_snapshots (
    revision_id TEXT PRIMARY KEY NOT NULL,
    manifest_hash TEXT NOT NULL CHECK(
        length(manifest_hash) = 64 AND manifest_hash NOT GLOB '*[^0-9a-f]*'
    ),
    directory_identity TEXT NOT NULL CHECK(length(directory_identity) > 0),
    payload_identity TEXT NOT NULL CHECK(length(payload_identity) > 0),
    created_at INTEGER NOT NULL CHECK(created_at >= 0),
    FOREIGN KEY(revision_id) REFERENCES sh_skill_revisions(id) ON DELETE RESTRICT
);
