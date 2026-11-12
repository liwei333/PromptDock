CREATE TABLE sh_library_relocation_copies (
    relocation_id TEXT PRIMARY KEY NOT NULL REFERENCES sh_library_relocations(id) ON DELETE RESTRICT,
    container_name TEXT NOT NULL CHECK (length(container_name) > 0),
    container_identity TEXT NOT NULL CHECK (length(container_identity) > 0),
    candidate_identity TEXT NOT NULL CHECK (length(candidate_identity) > 0),
    candidate_sha256 TEXT NOT NULL CHECK (length(candidate_sha256) = 64)
);
