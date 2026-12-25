#!/bin/sh
# Runs a database's own program in the container of a test server, as if it was
# installed here. Arguments: container, program, port there, program arguments.
set -eu
box=$1 program=$2 port=$3
shift 3
there=/tmp/selisik-$$
out=
for arg do
  shift
  case $program,$arg in
    *,--port=*) arg=--port=$port ;;
    *,--defaults-extra-file=*)
      sed "s/^port=.*/port=\"$port\"/" "${arg#*=}" |
        docker exec -i "$box" sh -c "umask 077; cat > $there.cnf"
      arg=--defaults-extra-file=$there.cnf
      ;;
    *dump,--file=* | *dump,--result-file=*)
      out=${arg#*=}
      arg=${arg%%=*}=$there.out
      ;;
    pg_restore,/* | psql,--file=*)
      docker exec -i "$box" sh -c "cat > $there.in" < "${arg#--file=}"
      case $arg in
        --file=*) arg=--file=$there.in ;;
        *) arg=$there.in ;;
      esac
      ;;
  esac
  set -- "$@" "$arg"
done
code=0
docker exec -i -e PGPASSWORD -e PGSSLMODE -e PGSSLROOTCERT "$box" "$program" "$@" || code=$?
if [ -n "$out" ] && [ $code = 0 ]; then docker exec "$box" cat "$there.out" > "$out"; fi
docker exec "$box" sh -c "rm -f $there.*"
exit $code
