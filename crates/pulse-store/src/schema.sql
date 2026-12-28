-- The SQL of format 2: copied from spec/data-format.md, Appendix A (the part before the first meta rows).
-- A test compares this file with the spec, so the two cannot differ.
CREATE TABLE meta (
  key TEXT NOT NULL PRIMARY KEY,
  value ANY NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE user (
  id INTEGER PRIMARY KEY,
  uuid BLOB NOT NULL,
  sys_kind INTEGER NOT NULL,
  sys_id TEXT,
  created_ms INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  UNIQUE(uuid),
  UNIQUE(sys_id)
) STRICT;

CREATE TABLE device (
  dev INTEGER PRIMARY KEY,
  uuid BLOB NOT NULL,
  label TEXT,
  os INTEGER NOT NULL,
  created_ms INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  UNIQUE(uuid)
) STRICT;

CREATE TABLE app (
  id INTEGER PRIMARY KEY,
  key TEXT NOT NULL,
  name TEXT NOT NULL,
  path TEXT NOT NULL DEFAULT '',
  flags INTEGER NOT NULL DEFAULT 0,
  UNIQUE(key)
) STRICT;

CREATE TABLE site (
  id INTEGER PRIMARY KEY,
  host TEXT NOT NULL,
  UNIQUE(host)
) STRICT;

CREATE TABLE audio_device (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  type INTEGER NOT NULL,
  UNIQUE(name, type)
) STRICT;

CREATE TABLE app_use (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX app_use_open ON app_use(user_id) WHERE flags & 1 = 1;

CREATE TABLE screen_seg (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX screen_seg_open ON screen_seg(user_id) WHERE flags & 1 = 1;

CREATE TABLE web_use (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  site_id INTEGER NOT NULL REFERENCES site(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX web_use_open ON web_use(user_id) WHERE flags & 1 = 1;

CREATE TABLE sound_use (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  audio_id INTEGER NOT NULL REFERENCES audio_device(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  avg_vol REAL NOT NULL,
  max_spl REAL NOT NULL,
  listen_ms INTEGER NOT NULL,
  harm_ms INTEGER NOT NULL,
  was_harmful INTEGER NOT NULL,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX sound_use_open ON sound_use(user_id) WHERE flags & 1 = 1;

CREATE TABLE focus_session (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  planned_min INTEGER NOT NULL,
  level INTEGER NOT NULL,
  completed INTEGER NOT NULL,
  warnings INTEGER NOT NULL,
  overrides INTEGER NOT NULL,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX focus_open ON focus_session(user_id) WHERE flags & 1 = 1;

CREATE TABLE day_total (
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  dev INTEGER NOT NULL REFERENCES device(dev),
  screen_ms INTEGER NOT NULL DEFAULT 0,
  imp_ms INTEGER NOT NULL DEFAULT 0,
  segs INTEGER NOT NULL DEFAULT 0,
  app_ms INTEGER NOT NULL DEFAULT 0,
  web_ms INTEGER NOT NULL DEFAULT 0,
  listen_ms INTEGER NOT NULL DEFAULT 0,
  harm_ms INTEGER NOT NULL DEFAULT 0,
  focus_n INTEGER NOT NULL DEFAULT 0,
  focus_ms INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (user_id, day, dev)
) STRICT, WITHOUT ROWID;

CREATE TABLE day_app (
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  dev INTEGER NOT NULL REFERENCES device(dev),
  app_id INTEGER NOT NULL REFERENCES app(id),
  ms INTEGER NOT NULL,
  n INTEGER NOT NULL,
  PRIMARY KEY (user_id, day, dev, app_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE day_site (
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  dev INTEGER NOT NULL REFERENCES device(dev),
  site_id INTEGER NOT NULL REFERENCES site(id),
  ms INTEGER NOT NULL,
  n INTEGER NOT NULL,
  PRIMARY KEY (user_id, day, dev, site_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE tombstone (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  scope_dev INTEGER NOT NULL DEFAULT 0,
  kind INTEGER NOT NULL,
  tbl INTEGER NOT NULL,
  row_dev INTEGER,
  row_seq INTEGER,
  day_from INTEGER,
  day_to INTEGER,
  made_ms INTEGER NOT NULL,
  reason INTEGER NOT NULL,
  PRIMARY KEY (dev, seq)
) STRICT, WITHOUT ROWID;

CREATE TABLE setting (
  user_id INTEGER NOT NULL,
  key TEXT NOT NULL,
  value ANY,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE app_category (
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  category INTEGER NOT NULL,
  source INTEGER NOT NULL,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, app_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE app_limit (
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  enabled INTEGER NOT NULL DEFAULT 1,
  daily_min INTEGER NOT NULL DEFAULT 0,
  sched_on INTEGER NOT NULL DEFAULT 0,
  sched_sh INTEGER NOT NULL DEFAULT 9,
  sched_sm INTEGER NOT NULL DEFAULT 0,
  sched_eh INTEGER NOT NULL DEFAULT 17,
  sched_em INTEGER NOT NULL DEFAULT 0,
  level INTEGER NOT NULL DEFAULT 0,
  remind_min INTEGER,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, app_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE outbox (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  made_ms INTEGER NOT NULL,
  kind INTEGER NOT NULL,
  tbl INTEGER NOT NULL,
  row_dev INTEGER,
  row_seq INTEGER,
  cfg_user INTEGER,
  cfg_key TEXT,
  peer_dev INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE quarantine (
  id INTEGER PRIMARY KEY,
  import_id INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  src_table TEXT NOT NULL,
  src_id INTEGER NOT NULL,
  src_key TEXT,
  reason INTEGER NOT NULL,
  day INTEGER,
  row_json TEXT NOT NULL
) STRICT;
CREATE INDEX quarantine_day ON quarantine(user_id, day);

CREATE TABLE import_log (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  src_kind INTEGER NOT NULL,
  src_label TEXT NOT NULL,
  src_path TEXT NOT NULL,
  src_version INTEGER NOT NULL,
  started_ms INTEGER NOT NULL,
  finished_ms INTEGER,
  result INTEGER NOT NULL,
  counts TEXT NOT NULL,
  message TEXT
) STRICT;
