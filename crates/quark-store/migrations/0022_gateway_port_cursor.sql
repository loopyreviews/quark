-- Port mode gives ports in turn rather than the lowest free one. A port that a route just gave
-- up is then not handed to another route until the range has gone round, so a browser that
-- still remembers the old address meets a closed port rather than someone else's service.
-- One row: the port given last.
CREATE TABLE gateway_port_cursor (
    id   INTEGER PRIMARY KEY CHECK (id = 1),
    last INTEGER NOT NULL
) STRICT;
