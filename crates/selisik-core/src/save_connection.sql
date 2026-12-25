INSERT INTO connection (
  id, folder_id, position, name, kind, label_color, host, port, username, password,
  remember_password, database, use_socket, socket_path, ssl, ssl_ca_file, ssl_cert_file,
  ssl_key_file, ssl_reject_unauthorized, read_only, options
) VALUES (
  :id, :folder_id, :position, :name, :kind, :label_color, :host, :port, :username, :password,
  :remember_password, :database, :use_socket, :socket_path, :ssl, :ssl_ca_file, :ssl_cert_file,
  :ssl_key_file, :ssl_reject_unauthorized, :read_only, :options
)
ON CONFLICT (id) DO UPDATE SET
  folder_id = excluded.folder_id,
  position = excluded.position,
  name = excluded.name,
  kind = excluded.kind,
  label_color = excluded.label_color,
  host = excluded.host,
  port = excluded.port,
  username = excluded.username,
  password = excluded.password,
  remember_password = excluded.remember_password,
  database = excluded.database,
  use_socket = excluded.use_socket,
  socket_path = excluded.socket_path,
  ssl = excluded.ssl,
  ssl_ca_file = excluded.ssl_ca_file,
  ssl_cert_file = excluded.ssl_cert_file,
  ssl_key_file = excluded.ssl_key_file,
  ssl_reject_unauthorized = excluded.ssl_reject_unauthorized,
  read_only = excluded.read_only,
  options = excluded.options,
  updated_at = strftime('%Y-%m-%d %H:%M:%f', 'now')
RETURNING id
