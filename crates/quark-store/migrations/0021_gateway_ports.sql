-- Port mode (QUARK_GATEWAY_PORTS): each private route holds one port of the range for as long as
-- the route lives, so its address does not change across restarts. The port goes with the route.
CREATE TABLE gateway_ports (
    port       INTEGER PRIMARY KEY,
    hostname   TEXT NOT NULL UNIQUE REFERENCES routes(hostname) ON DELETE CASCADE,
    created_at INTEGER NOT NULL
) STRICT;
