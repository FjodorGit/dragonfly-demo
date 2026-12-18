#!/usr/bin/env bash
# Proves the database can be deleted and restored: fingerprints every table (row count and a hash
# of all rows), dumps, drops the database, restores the dump and compares the fingerprints.
# Usage: restore-proof.sh <database> [dir for the dump]
# Connects through the libpq variables (PGHOST, PGUSER, ...). Nothing may write to the database
# meanwhile. The dump is kept, so a failed restore can be repeated by hand.
set -euo pipefail

db=$1
dir=${2:-.}
export PGTZ=UTC
dump=$dir/$db-$(date -u +%Y%m%dT%H%M%SZ).dump

fingerprint() {
  psql -d "$1" -XAt -c "select table_name from information_schema.tables
                        where table_schema = 'public' and table_type = 'BASE TABLE' order by 1" |
    while read -r t; do
      psql -d "$1" -XAt -F $'\t' -c "select '$t', count(*),
             coalesce(md5(string_agg(md5(r::text), '' order by md5(r::text))), '-')
             from public.\"$t\" r"
    done
}

owner=$(psql -d "$db" -XAt -c "select pg_get_userbyid(datdba) from pg_database where datname = current_database()")

echo "== fingerprinting $db"
fingerprint "$db" >"$dump.before"
echo "   $(wc -l <"$dump.before") tables, $(awk -F'\t' '{n += $2} END {print n}' "$dump.before") rows"

echo "== dumping to $dump"
pg_dump -Fc -d "$db" -f "$dump"
echo "   $(du -h "$dump" | cut -f1)"

echo "== deleting $db"
dropdb "$db"
if psql -d postgres -XAt -c "select 1 from pg_database where datname = '$db'" | grep -q 1; then
  echo "   still there" >&2
  exit 1
fi

echo "== restoring $db (owner $owner)"
createdb -O "$owner" "$db"
pg_restore -d "$db" "$dump"

echo "== fingerprinting the restored $db"
fingerprint "$db" >"$dump.after"
if diff -u "$dump.before" "$dump.after"; then
  echo "== identical: every table has the same rows as before the delete"
else
  echo "== DIFFERENT: see the diff above" >&2
  exit 1
fi
