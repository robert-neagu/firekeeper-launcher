-- Firekeeper server schema, version 1.
-- Every table carries user_id so multi-user support is a migration later.
-- v1 has a single owner whose user_id is 'owner'.

CREATE TABLE owner (
    user_id       TEXT PRIMARY KEY,
    password_hash TEXT NOT NULL,      -- Argon2id, PHC string
    created_at    TEXT NOT NULL
);

CREATE TABLE devices (
    id          TEXT PRIMARY KEY,     -- UUIDv7
    user_id     TEXT NOT NULL,
    name        TEXT NOT NULL,
    os          TEXT NOT NULL,
    token_hash  TEXT NOT NULL,        -- Argon2id of the device token's secret
    paired_at   TEXT NOT NULL,
    revoked_at  TEXT
);

CREATE TABLE versions (
    id          TEXT PRIMARY KEY,     -- UUIDv7
    user_id     TEXT NOT NULL,
    game_id     TEXT NOT NULL,
    seq         INTEGER NOT NULL,     -- commit order within the game
    data        TEXT NOT NULL,        -- the SaveVersion as JSON
    UNIQUE (user_id, game_id, seq)
);

CREATE TABLE heads (
    user_id     TEXT NOT NULL,
    game_id     TEXT NOT NULL,
    version_id  TEXT NOT NULL REFERENCES versions (id),
    PRIMARY KEY (user_id, game_id)
);
