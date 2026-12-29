#!/bin/bash
# Copy every database from MAMP / MAMP Pro (MySQL 5.7) into DevHost (MySQL 8.4).
#
#   ./scripts/migrate-mamp-dbs.sh              copy every database that is empty or missing in DevHost
#   ./scripts/migrate-mamp-dbs.sh db1 db2      copy only these
#   FORCE=1 ./scripts/migrate-mamp-dbs.sh      also replace databases that already have tables
#
# MAMP's MySQL must be running (start it in MAMP). DevHost's services must be running too.
# Dumps are kept in ~/devhost-migration so nothing is lost. MAMP is only read, never changed.
set -u

DEVHOST_HOME="${DEVHOST_HOME:-$HOME/devhost}"
OUT="$HOME/devhost-migration"
mkdir -p "$OUT"

# ---- MAMP side -------------------------------------------------------------
MAMP_BIN=""
for d in "/Applications/MAMP/Library/bin" \
         "/Applications/MAMP/Library/bin/mysql57/bin" \
         "/Applications/MAMP/Library/bin/mysql80/bin" \
         "/Applications/MAMP PRO.app/Contents/Resources/Library/bin" \
         "/Applications/MAMP PRO.app/Contents/Resources/Library/bin/mysql57/bin" \
         "/Applications/MAMP PRO.app/Contents/Resources/Library/bin/mysql80/bin"; do
  [ -x "$d/mysqldump" ] && MAMP_BIN="$d" && break
done
[ -n "$MAMP_BIN" ] || { echo "Could not find MAMP's mysqldump. Is MAMP installed in /Applications/MAMP?"; exit 1; }
[ -x "$MAMP_BIN/mysql" ] || { echo "Could not find MAMP's mysql client in $MAMP_BIN"; exit 1; }

# MAMP listens on a socket; try the usual ones, then the usual ports.
MAMP_CONN=""
for sock in /Applications/MAMP/tmp/mysql/mysql.sock "/Library/Application Support/appsolute/MAMP PRO/tmp/mysql/mysql.sock"; do
  if [ -S "$sock" ]; then MAMP_CONN="--socket=$sock"; break; fi
done
if [ -z "$MAMP_CONN" ]; then
  for p in 8889 3306 3307; do
    if "$MAMP_BIN/mysql" -uroot -proot -h127.0.0.1 -P"$p" -e "select 1" >/dev/null 2>&1; then
      MAMP_CONN="-h127.0.0.1 -P$p"; break
    fi
  done
fi
[ -n "$MAMP_CONN" ] || { echo "MAMP's MySQL is not running (or its password is not 'root'). Start it in MAMP and try again."; exit 1; }
MAMP_PASS="${MAMP_PASS:-root}"
# shellcheck disable=SC2086
m_mysql() { "$MAMP_BIN/mysql" -uroot -p"$MAMP_PASS" $MAMP_CONN "$@"; }
# shellcheck disable=SC2086
m_dump()  { "$MAMP_BIN/mysqldump" -uroot -p"$MAMP_PASS" $MAMP_CONN "$@"; }

# ---- DevHost side ----------------------------------------------------------
D_MYSQL="$DEVHOST_HOME/components/mysql/bin/mysql"
[ -x "$D_MYSQL" ] || { echo "DevHost's MySQL is not downloaded yet. Open DevHost and press Start services."; exit 1; }
D_PORT=3306
if [ -f "$DEVHOST_HOME/settings.json" ]; then
  P=$(sed -n 's/.*"mysql_port"[^0-9]*\([0-9][0-9]*\).*/\1/p' "$DEVHOST_HOME/settings.json" | head -1)
  [ -n "$P" ] && D_PORT="$P"
fi
D_PASS="root"
if [ -f "$DEVHOST_HOME/settings.json" ]; then
  P=$(sed -n 's/.*"mysql_password"[^"]*"\([^"]*\)".*/\1/p' "$DEVHOST_HOME/settings.json" | head -1)
  [ -n "$P" ] && D_PASS="$P"
fi
d_mysql() { "$D_MYSQL" -uroot -p"$D_PASS" -h127.0.0.1 -P"$D_PORT" "$@"; }
d_mysql -e "select 1" >/dev/null 2>&1 || { echo "DevHost's MySQL is not running on port $D_PORT. Press Start services in DevHost."; exit 1; }

# ---- which databases -------------------------------------------------------
if [ "$#" -gt 0 ]; then
  DBS="$*"
else
  DBS=$(m_mysql -N -B -e "SHOW DATABASES" 2>/dev/null | grep -vE '^(information_schema|performance_schema|mysql|sys|phpmyadmin)$')
fi
[ -n "$DBS" ] || { echo "No databases found in MAMP."; exit 1; }

echo "MAMP databases to copy:"; echo "$DBS" | sed 's/^/  /'; echo

ok=0; skipped=0; failed=0
for db in $DBS; do
  have=$(d_mysql -N -B -e "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema='$db'" 2>/dev/null || echo 0)
  if [ "${have:-0}" -gt 0 ] && [ "${FORCE:-0}" != "1" ]; then
    echo "- $db: already in DevHost with $have tables, skipped (FORCE=1 replaces it)"
    skipped=$((skipped+1)); continue
  fi

  file="$OUT/$db.sql"
  printf -- "- %s: exporting... " "$db"
  if ! m_dump --single-transaction --routines --triggers --events --default-character-set=utf8mb4 \
        --set-gtid-purged=OFF "$db" 2>"$OUT/$db.err" \
      | LC_ALL=C sed -e 's/NO_AUTO_CREATE_USER,\{0,1\}//g' -e 's/,NO_AUTO_CREATE_USER//g' > "$file"; then
    echo "FAILED (see $OUT/$db.err)"; failed=$((failed+1)); continue
  fi
  if [ ! -s "$file" ] || ! tail -5 "$file" | grep -q "Dump completed"; then
    echo "FAILED, dump incomplete (see $OUT/$db.err)"; failed=$((failed+1)); continue
  fi
  printf "importing... "
  d_mysql -e "DROP DATABASE IF EXISTS \`$db\`; CREATE DATABASE \`$db\` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci" 2>>"$OUT/$db.err" \
    && d_mysql --default-character-set=utf8mb4 "$db" < "$file" 2>>"$OUT/$db.err"
  if [ $? -ne 0 ]; then
    echo "FAILED (see $OUT/$db.err)"; failed=$((failed+1)); continue
  fi
  n=$(d_mysql -N -B -e "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema='$db'")
  echo "done ($n tables)"
  ok=$((ok+1))
done

echo
echo "Copied: $ok   Skipped: $skipped   Failed: $failed"
echo "Dumps are in $OUT"
[ "$failed" -eq 0 ]
