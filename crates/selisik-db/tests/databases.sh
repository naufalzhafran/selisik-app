#!/usr/bin/env bash
# Starts or removes the database servers that the ignored tests need:
#   tests/databases.sh up && cargo test -p selisik-db -- --include-ignored
#   tests/databases.sh down
# `up` takes names from the list below to start only some of them.
set -euo pipefail

all=(postgres16 postgres94 postgres93 mysql8 mysql57 mysql51 mariadb redis redis5)

start() {
  local name=$1 port=$2
  shift 2
  docker rm --force "selisik-test-$name" >/dev/null 2>&1 || true
  docker run --detach --name "selisik-test-$name" --publish "127.0.0.1:$port" "$@" >/dev/null
}

# With a certificate for TLS that it signed itself. A test reads it from a key.
redis() {
  local name=selisik-test-$1 folder
  folder=$(mktemp -d)
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj /CN=localhost \
    -addext subjectAltName=DNS:localhost,IP:127.0.0.1 \
    -keyout "$folder/key.pem" -out "$folder/cert.pem" 2>/dev/null
  chmod 755 "$folder"
  chmod 644 "$folder"/*.pem
  docker rm --force "$name" >/dev/null 2>&1 || true
  docker create --name "$name" --publish 127.0.0.1:55600:6379 --publish 127.0.0.1:55601:6380 \
    redis:latest redis-server --tls-port 6380 --tls-auth-clients no \
    --tls-cert-file /tls/cert.pem --tls-key-file /tls/key.pem --tls-ca-cert-file /tls/cert.pem \
    >/dev/null
  docker cp --quiet "$folder" "$name:/tls"
  docker start "$name" >/dev/null
  rm -r "$folder"
}

up() {
  local postgres=(--env POSTGRES_PASSWORD=example --platform)
  local mysql=(--env MYSQL_ROOT_PASSWORD=test --env MYSQL_DATABASE=test)
  case $1 in
    postgres16)
      start "$1" 55416:5432 --env POSTGRES_PASSWORD=example postgres:16.4 \
        -c ssl=on -c ssl_cert_file=/etc/ssl/certs/ssl-cert-snakeoil.pem \
        -c ssl_key_file=/etc/ssl/private/ssl-cert-snakeoil.key
      ;;
    postgres94) start "$1" 55494:5432 "${postgres[@]}" linux/amd64 postgres:9.4 ;;
    postgres93) start "$1" 55493:5432 "${postgres[@]}" linux/amd64 postgres:9.3 ;;
    # Lets a test read the server's own certificate.
    mysql8) start "$1" 55508:3306 "${mysql[@]}" mysql:8 --secure-file-priv= ;;
    mysql57) start "$1" 55557:3306 "${mysql[@]}" --platform linux/amd64 mysql:5.7 ;;
    mysql51) start "$1" 55551:3306 --platform linux/amd64 vettadock/mysql-old:5.1 ;;
    mariadb) start "$1" 55510:3306 "${mysql[@]}" mariadb:latest ;;
    redis) redis "$1" ;;
    # Before RESP3, and without the JSON type.
    redis5) start "$1" 55605:6379 redis:5 ;;
    *) echo "Unknown database: $1" >&2 && exit 1 ;;
  esac
}

ready() {
  local container=selisik-test-$1
  case $1 in
    # Over TCP, because the server restarts once before it listens there.
    postgres*) docker exec "$container" pg_isready --quiet --host 127.0.0.1 ;;
    # This image only lets its own user in.
    mysql51)
      docker exec "$container" mysql --user root --execute \
        "GRANT ALL ON *.* TO 'root'@'%' IDENTIFIED BY 'test' WITH GRANT OPTION"
      ;;
    mysql*) docker exec "$container" mysql --host 127.0.0.1 --user root -ptest --execute 'SELECT 1' ;;
    redis)
      docker exec "$container" sh -c 'redis-cli -e -n 15 -x set certificate < /tls/cert.pem &&
        redis-cli -e acl setuser reader on ">example" "~*" +@read +select'
      ;;
    redis5) docker exec "$container" redis-cli ping ;;
    mariadb)
      docker exec "$container" mariadb --host 127.0.0.1 --user root -ptest --execute 'SELECT 1'
      ;;
  esac
}

command=${1:-}
[[ $# -gt 0 ]] && shift
names=("${@:-${all[@]}}")
case $command in
  up)
    for name in "${names[@]}"; do up "$name"; done
    for name in "${names[@]}"; do
      for ((second = 0; ; second++)); do
        if ready "$name" >/dev/null 2>&1; then break; fi
        if ((second == 120)); then
          docker logs --tail 20 "selisik-test-$name"
          exit 1
        fi
        sleep 1
      done
      echo "$name is ready"
    done
    ;;
  down)
    for name in "${names[@]}"; do
      docker rm --force --volumes "selisik-test-$name" >/dev/null 2>&1 || true
    done
    ;;
  *) echo "Usage: $0 up|down [name...]" >&2 && exit 1 ;;
esac
