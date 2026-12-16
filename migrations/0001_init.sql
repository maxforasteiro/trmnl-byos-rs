-- Baseline schema, translated from terminus-ruby structure.sql (see docs/spec/data.md).
-- Timestamps are UTC TEXT 'YYYY-MM-DD HH:MM:SS.fff'; booleans are 0/1; arrays/jsonb are JSON TEXT.

CREATE TABLE user_status (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE
);

INSERT INTO user_status (id, name) VALUES (1,'Unverified'),(2,'Verified'),(3,'Closed');

CREATE TABLE "user" (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  status_id INTEGER NOT NULL DEFAULT 1 REFERENCES user_status(id),
  name TEXT,
  email TEXT NOT NULL COLLATE NOCASE,
  settings TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(settings)),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE UNIQUE INDEX user_email_index ON "user"(email COLLATE NOCASE) WHERE status_id IN (1,2);

CREATE TABLE user_password_hash (
  id INTEGER PRIMARY KEY REFERENCES "user"(id),
  password_hash TEXT NOT NULL
);

CREATE TABLE user_active_session_key (
  user_id INTEGER NOT NULL REFERENCES "user"(id),
  session_id TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  last_use TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  PRIMARY KEY (user_id, session_id)
);

CREATE TABLE user_authentication_audit_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL REFERENCES "user"(id),
  "at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  message TEXT NOT NULL,
  metadata TEXT CHECK (metadata IS NULL OR json_valid(metadata))
);

CREATE INDEX audit_at_idx ON user_authentication_audit_log("at");

CREATE INDEX audit_user_at_idx ON user_authentication_audit_log(user_id, "at");

CREATE TABLE user_jwt_refresh_key (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL REFERENCES "user"(id),
  "key" TEXT NOT NULL,
  deadline TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now','+1 day'))
);

CREATE INDEX user_jwt_refresh_key_user_id_idx ON user_jwt_refresh_key(user_id);

CREATE TABLE user_recovery_code (
  id INTEGER NOT NULL REFERENCES "user"(id),
  code TEXT NOT NULL,
  PRIMARY KEY (id, code)
);

CREATE TABLE user_remember_key (
  id INTEGER PRIMARY KEY REFERENCES "user"(id),
  "key" TEXT NOT NULL,
  deadline TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now','+14 days'))
);

CREATE TABLE account (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL,
  settings TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(settings)),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE TABLE membership (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL REFERENCES account(id) ON UPDATE CASCADE ON DELETE CASCADE,
  user_id INTEGER NOT NULL REFERENCES "user"(id) ON UPDATE CASCADE ON DELETE CASCADE,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX membership_account_id_index ON membership(account_id);

CREATE INDEX membership_user_id_index ON membership(user_id);

CREATE TABLE palette (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'terminus' CHECK (kind IN ('trmnl','terminus')),
  grays INTEGER NOT NULL DEFAULT 0,
  colors TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(colors)),
  framework_class TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX palette_kind_index ON palette(kind);

CREATE TABLE model (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL UNIQUE,
  description TEXT,
  width INTEGER NOT NULL DEFAULT 0,
  height INTEGER NOT NULL DEFAULT 0,
  mime_type TEXT NOT NULL DEFAULT 'image/png',
  colors INTEGER NOT NULL DEFAULT 2,
  bit_depth INTEGER NOT NULL DEFAULT 1,
  rotation INTEGER NOT NULL DEFAULT 0,
  offset_x INTEGER NOT NULL DEFAULT 0,
  offset_y INTEGER NOT NULL DEFAULT 0,
  kind TEXT NOT NULL DEFAULT 'terminus',
  scale_factor REAL NOT NULL DEFAULT 1,
  css TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(css)),
  default_palette_id INTEGER REFERENCES palette(id) ON UPDATE CASCADE ON DELETE SET NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX model_kind_index ON model(kind);

CREATE INDEX model_label_index ON model(label);

CREATE TABLE model_palette (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  model_id INTEGER NOT NULL REFERENCES model(id) ON UPDATE CASCADE ON DELETE CASCADE,
  palette_id INTEGER NOT NULL REFERENCES palette(id) ON UPDATE CASCADE ON DELETE CASCADE,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  UNIQUE (model_id, palette_id)
);

CREATE TABLE playlist (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL UNIQUE,
  current_item_id INTEGER REFERENCES playlist_item(id) ON UPDATE CASCADE ON DELETE SET NULL,
  mode TEXT NOT NULL DEFAULT 'automatic' CHECK (mode IN ('automatic','manual')),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX playlist_mode_index ON playlist(mode);

CREATE TABLE screen_template (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL UNIQUE,
  content TEXT NOT NULL,
  mode TEXT NOT NULL DEFAULT 'text',
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE TABLE extension (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL UNIQUE,
  logo_data TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(logo_data)),
  description TEXT,
  kind TEXT NOT NULL DEFAULT 'poll' CHECK (kind IN ('image','poll','secure','static','webhook')),
  tags TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(tags)),
  static_body TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(static_body)),
  fields TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(fields)),
  template TEXT,
  data TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(data)),
  "interval" INTEGER NOT NULL DEFAULT 1,
  unit TEXT NOT NULL DEFAULT 'none' CHECK (unit IN ('none','minute','hour','day','week','month')),
  days TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(days)),
  last_day_of_month INTEGER NOT NULL DEFAULT 0 CHECK (last_day_of_month IN (0,1)),
  start_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d 00:00:00','now')),
  mode TEXT NOT NULL DEFAULT 'text',
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX extension_unit_index ON extension(unit);

CREATE TABLE device (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  label TEXT,
  mac_address TEXT,
  firmware_version TEXT,
  wifi_signal INTEGER NOT NULL DEFAULT 0,
  battery_voltage REAL NOT NULL DEFAULT 0,
  battery_charge REAL NOT NULL DEFAULT 0,
  refresh_rate INTEGER NOT NULL DEFAULT 900,
  image_timeout INTEGER NOT NULL DEFAULT 0,
  firmware_update INTEGER NOT NULL DEFAULT 1 CHECK (firmware_update IN (0,1)),
  sleep_start_at TEXT,
  sleep_stop_at TEXT,
  model_id INTEGER NOT NULL REFERENCES model(id) ON UPDATE CASCADE ON DELETE CASCADE,
  playlist_id INTEGER REFERENCES playlist(id) ON UPDATE CASCADE ON DELETE SET NULL,
  wake_reason TEXT,
  synced_at TEXT,
  charging INTEGER NOT NULL DEFAULT 0 CHECK (charging IN (0,1)),
  image_cached INTEGER NOT NULL DEFAULT 0 CHECK (image_cached IN (0,1)),
  wake_duration INTEGER NOT NULL DEFAULT 0,
  display_compatibility INTEGER NOT NULL DEFAULT 0 CHECK (display_compatibility IN (0,1)),
  display_profile TEXT NOT NULL DEFAULT 'default',
  firmware_profile INTEGER NOT NULL DEFAULT 0 CHECK (firmware_profile IN (0,1)),
  touch_bar TEXT NOT NULL DEFAULT 'tap',
  wifi_band REAL NOT NULL DEFAULT 0,
  api_key TEXT,
  command TEXT NOT NULL DEFAULT 'screen_forward',
  firmware_reset INTEGER NOT NULL DEFAULT 0 CHECK (firmware_reset IN (0,1)),
  panel_revision TEXT,
  screen_id INTEGER REFERENCES screen(id) ON UPDATE CASCADE ON DELETE SET NULL,
  screen_duration INTEGER NOT NULL DEFAULT 3600,
  commanded_at TEXT,
  setup_at TEXT,
  paused_at TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE UNIQUE INDEX device_api_key_index ON device(api_key) WHERE api_key IS NOT NULL;

CREATE INDEX device_mac_address_index ON device(mac_address);

CREATE TABLE screen (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  model_id INTEGER NOT NULL REFERENCES model(id) ON UPDATE CASCADE ON DELETE CASCADE,
  label TEXT NOT NULL,
  name TEXT NOT NULL,
  image_data TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(image_data)),
  device_id INTEGER REFERENCES device(id) ON UPDATE CASCADE ON DELETE SET NULL,
  kind TEXT NOT NULL DEFAULT 'general',
  template_id INTEGER REFERENCES screen_template(id) ON UPDATE CASCADE ON DELETE SET NULL,
  extension_id INTEGER REFERENCES extension(id) ON UPDATE CASCADE ON DELETE SET NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE UNIQUE INDEX screen_model_id_name_index ON screen(model_id, name);

CREATE TABLE playlist_item (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  playlist_id INTEGER NOT NULL REFERENCES playlist(id) ON UPDATE CASCADE ON DELETE CASCADE,
  screen_id INTEGER NOT NULL REFERENCES screen(id) ON UPDATE CASCADE ON DELETE CASCADE,
  "position" INTEGER NOT NULL,
  repeat_interval INTEGER NOT NULL DEFAULT 1,
  repeat_type TEXT NOT NULL DEFAULT 'none' CHECK (repeat_type IN ('none','minute','hour','day','week','month','year')),
  repeat_days TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(repeat_days)),
  last_day_of_month INTEGER NOT NULL DEFAULT 0 CHECK (last_day_of_month IN (0,1)),
  start_at TEXT,
  stop_at TEXT,
  hidden_at TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE UNIQUE INDEX playlist_item_playlist_id_position_index ON playlist_item(playlist_id, "position");

CREATE INDEX playlist_item_repeat_type_index ON playlist_item(repeat_type);

CREATE INDEX playlist_item_start_at_index ON playlist_item(start_at);

CREATE INDEX playlist_item_stop_at_index ON playlist_item(stop_at);

CREATE TABLE device_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  device_id INTEGER NOT NULL REFERENCES device(id) ON UPDATE CASCADE ON DELETE CASCADE,
  external_id INTEGER NOT NULL,
  message TEXT NOT NULL,
  source_path TEXT NOT NULL,
  source_line INTEGER NOT NULL,
  retry INTEGER NOT NULL DEFAULT 0,
  wifi_signal INTEGER NOT NULL DEFAULT 0,
  wifi_status TEXT NOT NULL DEFAULT 'disconnected' CHECK (wifi_status IN ('no_shield','idle_status','no_ssid_avail','scan_completed','connected','connect_failed','connection_lost','disconnected')),
  refresh_rate INTEGER NOT NULL DEFAULT 0,
  sleep_duration INTEGER NOT NULL DEFAULT 0,
  firmware_version TEXT NOT NULL,
  command TEXT NOT NULL,
  wake_reason TEXT NOT NULL DEFAULT 'timer' CHECK (wake_reason IN ('powercycle','all','EXT0','EXT1','timer','touchpad','ulp','button','uart','wifi','cocpu','cocpu_trap_trig','bt')),
  battery_voltage REAL NOT NULL DEFAULT 0,
  free_heap_size INTEGER NOT NULL DEFAULT 0,
  max_alloc_size INTEGER NOT NULL DEFAULT 0,
  level TEXT NOT NULL DEFAULT 'any' CHECK (level IN ('debug','info','warn','error','fatal','any')),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX device_log_device_id_index ON device_log(device_id);

CREATE INDEX device_log_command_index ON device_log(command);

CREATE INDEX device_log_wake_reason_index ON device_log(wake_reason);

CREATE INDEX device_log_wifi_status_index ON device_log(wifi_status);

CREATE INDEX device_log_level_index ON device_log(level);

CREATE TABLE device_sensor (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  device_id INTEGER NOT NULL REFERENCES device(id) ON UPDATE CASCADE ON DELETE CASCADE,
  make TEXT NOT NULL,
  model TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('carbon_dioxide','humidity','pressure','temperature')),
  value REAL NOT NULL DEFAULT 0,
  unit TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'device' CHECK (source IN ('device','server')),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%S','now'))
);

CREATE INDEX device_sensor_device_id_index ON device_sensor(device_id);

CREATE INDEX device_sensor_kind_index ON device_sensor(kind);

CREATE INDEX device_sensor_source_index ON device_sensor(source);

CREATE TABLE extension_exchange (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  extension_id INTEGER NOT NULL REFERENCES extension(id) ON UPDATE CASCADE ON DELETE CASCADE,
  headers TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(headers)),
  verb TEXT NOT NULL DEFAULT 'get' CHECK (verb IN ('get','post')),
  template TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(body)),
  data TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(data)),
  errors TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(errors)),
  refreshed_at TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX extension_exchange_extension_id_index ON extension_exchange(extension_id);

CREATE TABLE extension_device (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  extension_id INTEGER NOT NULL REFERENCES extension(id) ON UPDATE CASCADE ON DELETE CASCADE,
  device_id INTEGER NOT NULL REFERENCES device(id) ON UPDATE CASCADE ON DELETE CASCADE,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  UNIQUE (extension_id, device_id)
);

CREATE TABLE extension_model (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  extension_id INTEGER NOT NULL REFERENCES extension(id) ON UPDATE CASCADE ON DELETE CASCADE,
  model_id INTEGER NOT NULL REFERENCES model(id) ON UPDATE CASCADE ON DELETE CASCADE,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  UNIQUE (extension_id, model_id)
);

CREATE TABLE firmware (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  version TEXT NOT NULL,
  attachment_data TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(attachment_data)),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE TABLE firmware_model (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  firmware_id INTEGER NOT NULL REFERENCES firmware(id) ON UPDATE CASCADE ON DELETE CASCADE,
  model_id INTEGER NOT NULL REFERENCES model(id) ON UPDATE CASCADE ON DELETE CASCADE,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
  UNIQUE (firmware_id, model_id)
);

CREATE TABLE job (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  args TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(args)),
  run_at INTEGER NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  max_attempts INTEGER NOT NULL DEFAULT 25,
  state TEXT NOT NULL DEFAULT 'ready' CHECK (state IN ('ready','running','dead')),
  locked_at INTEGER,
  last_error TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX job_ready ON job(state, run_at);
CREATE TABLE schedule (
  name TEXT PRIMARY KEY,
  cron TEXT NOT NULL,
  kind TEXT NOT NULL,
  args TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(args)),
  description TEXT
);
