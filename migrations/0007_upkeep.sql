-- Banned visitors: "192.0.2.4", "192.0.2.*" or an IPv6 network "2001:db8:1:2::/64".
CREATE TABLE banned_ips (
  id         INTEGER PRIMARY KEY NOT NULL,
  address    TEXT    NOT NULL UNIQUE,
  reason     TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);

-- Pages of other sites that brought visitors here.
CREATE TABLE referers (
  id  INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  url TEXT    NOT NULL UNIQUE
);
