set -e
export DEBIAN_FRONTEND=noninteractive
. /etc/os-release
codename="${VERSION_CODENAME:-$(lsb_release -cs 2>/dev/null)}"
fail() { echo "ERROR: $*"; exit 1; }
# docker compose in a folder, with the owner's own compose.override.yaml when there is one (it survives reruns).
compose_in() {
  if [ -f "$1/compose.override.yaml" ]; then docker compose -f "$1/compose.yaml" -f "$1/compose.override.yaml" "${@:2}"
  else docker compose -f "$1/compose.yaml" "${@:2}"; fi
}

# apt refuses repository files dated in the future ("Release file ... is not valid yet"), so a server
# clock that runs behind breaks every apt-get update. Compare it with the Date header of a trusted
# HTTPS server and correct it once, before the first update.
clock_checked=
fix_clock() {
  [ -n "$clock_checked" ] && return 0
  clock_checked=1
  remote=""
  for url in https://deb.debian.org/ https://archive.ubuntu.com/; do
    if command -v curl >/dev/null 2>&1; then
      remote=$(curl -fsSI --max-time 10 "$url" 2>/dev/null | tr -d '\r' | awk 'tolower($1)=="date:" {sub(/^[^:]*: */, ""); print; exit}')
    elif command -v wget >/dev/null 2>&1; then
      remote=$(wget -qS --spider -T 10 "$url" 2>&1 | tr -d '\r' | awk 'tolower($1)=="date:" {sub(/^[^:]*: */, ""); print; exit}')
    fi
    [ -n "$remote" ] && break
  done
  [ -n "$remote" ] || { echo "  (could not check the server clock: no curl/wget or no internet)"; return 0; }
  real=$(date -d "$remote" +%s 2>/dev/null) || return 0
  skew=$((real - $(date +%s)))
  if [ "${skew#-}" -gt 120 ]; then
    echo "  The server clock is off by $skew seconds: setting it to $remote"
    date -u -s "@$real" >/dev/null || fail "The server clock is off by $skew seconds and could not be corrected. Set the right time, then try again."
    hwclock --systohc >/dev/null 2>&1 || true
    if command -v timedatectl >/dev/null 2>&1 && [ -d /run/systemd/system ] && timedatectl set-ntp true >/dev/null 2>&1; then
      echo "  Automatic time sync (NTP) is on"
    else
      echo "  Automatic time sync could not be switched on: install systemd-timesyncd or chrony to keep the time right"
    fi
  fi
}
# apt-get update, skipped when this already ran in the last 15 minutes and no repository was added or changed since
# (an install runs it before and after adding each of its repositories). "apt_update force" always runs it.
apt_update() {
  fix_clock
  stamp=/var/lib/apt/lists/.all-in-1-updated
  if [ "$1" != force ] && [ -f "$stamp" ] && [ -z "$(find "$stamp" -mmin +15 2>/dev/null)" ] &&
    [ -z "$(find /etc/apt/sources.list /etc/apt/sources.list.d -newer "$stamp" 2>/dev/null | head -1)" ]; then
    echo "  (package lists are up to date: updated less than 15 minutes ago, no repository changed since)"
    return 0
  fi
  apt-get update || return
  touch "$stamp"
}

# Another apt holds its locks (Ubuntu's unattended-upgrades runs right after an install or a boot, apt-daily later):
# without waiting, apt-get stops with "Could not get lock /var/lib/dpkg/lock-frontend". The locks are read from
# /proc/locks (by inode), not guessed from process names. DPkg::Lock::Timeout covers one starting just after the check.
apt_locked() {
  for lock in /var/lib/dpkg/lock-frontend /var/lib/dpkg/lock /var/lib/apt/lists/lock /var/cache/apt/archives/lock; do
    [ -e "$lock" ] || continue
    awk -v inode="$(stat -c %i "$lock")" '{ split($6, id, ":"); if (id[3] == inode) found = 1 } END { exit !found }' /proc/locks 2>/dev/null && return 0
  done
  return 1
}
wait_for_apt() {
  apt_locked || return 0
  echo "  Another apt is busy (often Ubuntu's automatic updates after a boot): waiting until it is done ..."
  waited=0
  while apt_locked; do
    [ "$waited" -ge 1800 ] && fail "apt is still busy after 30 minutes (another process holds its lock). Wait until it is done, or reboot the server, then try again."
    sleep 5
    waited=$((waited + 5))
    [ $((waited % 60)) -eq 0 ] && echo "  still waiting ($((waited / 60)) min)"
  done
  echo "  apt is free again"
}
apt-get() { wait_for_apt; command apt-get -o DPkg::Lock::Timeout=600 "$@"; }
dpkg() {
  case "$1" in -i|--install|--configure|-r|--remove|-P|--purge|--unpack) wait_for_apt ;; esac
  command dpkg "$@"
}

# download URL FILE, with timeouts and retries and a last attempt over IPv4. Tools that download by
# themselves (composer-setup.php, mvnw) have no timeout and hang forever on a broken IPv6 route.
download() {
  curl -fsSL --connect-timeout 20 --max-time 900 --retry 2 --retry-delay 5 -o "$2" "$1" && return 0
  echo "  Trying again over IPv4 ..."
  curl -fsSL -4 --connect-timeout 20 --max-time 900 --retry 2 --retry-delay 5 -o "$2" "$1"
}

# Opens ports when ufw is active, unless the harden step manages the firewall.
ufw_allow() {
  if [ -f /etc/ufw/all-in-1-hardened ]; then
    echo "  The firewall is managed by the Harden step: no port opened (run that step again to change it)"
    return 0
  fi
  command -v ufw >/dev/null 2>&1 && ufw status | grep -q 'Status: active' || return 0
  echo "> ufw is active: allowing $*"
  for port in "$@"; do ufw allow "$port"; done
}

# Ports 80/443 in a firewall the Harden step manages, following the web access choice: only Cloudflare's ranges ($1 =
# yes) or everyone. The new rules go in before the old ones go out, so the hotel stays reachable. Without the Harden
# step: ufw_allow, as before.
web_firewall() {
  if [ ! -f /etc/ufw/all-in-1-hardened ]; then ufw_allow 80/tcp 443/tcp; return 0; fi
  command -v ufw >/dev/null 2>&1 && ufw status | grep -q 'Status: active' || return 0
  web='(80|443|80,443)(/tcp)?|Nginx (Full|HTTP|HTTPS)'
  if [ "$1" = yes ]; then
    load_cloudflare_ranges "the firewall was not changed"
    grep -qi '^IPV6=yes' /etc/default/ufw 2>/dev/null && [ -f /proc/net/if_inet6 ] || ranges=$(echo "$ranges" | grep -v ':')
    echo "> ufw: HTTP/HTTPS only from Cloudflare ($(echo "$ranges" | grep -c .) ranges)"
    for range in $ranges; do
      ufw allow proto tcp from "$range" to any port 80,443 comment 'Cloudflare' >/dev/null
    done
    old="^\[ *[0-9]+\] ($web)( \(v6\))? +ALLOW( IN)? +Anywhere"
  else
    echo "> ufw: HTTP/HTTPS open to everyone"
    ufw allow 80/tcp comment 'HTTP (Traefik)' >/dev/null
    ufw allow 443/tcp comment 'HTTPS (Traefik)' >/dev/null
    old="^\[ *[0-9]+\] ($web)( \(v6\))? +ALLOW( IN)? .*# Cloudflare *$"
  fi
  # The old rules from the highest number down, so the numbers of the others stay the same.
  numbers=$(ufw status numbered | grep -E "$old" | sed 's/^\[ *\([0-9]*\)\].*/\1/' | sort -rn)
  for n in $numbers; do ufw --force delete "$n" >/dev/null; done
  [ -z "$numbers" ] || echo "  $(echo "$numbers" | grep -c .) old rule(s) for 80/443 removed"
}

# Sets $ranges to Cloudflare's published IP ranges, one per line. $1 is added to the error message.
load_cloudflare_ranges() {
  fix_clock
  echo "> Downloading Cloudflare's IP ranges (www.cloudflare.com/ips-v4, ips-v6)"
  ranges=$( (curl -fsS --max-time 20 https://www.cloudflare.com/ips-v4; echo; curl -fsS --max-time 20 https://www.cloudflare.com/ips-v6) \
    | grep -E '^[0-9a-f.:]+/[0-9]+$' ) || true
  [ "$(echo "$ranges" | grep -c .)" -ge 10 ] || fail "Could not download Cloudflare's IP ranges${1:+; $1}."
  echo "  $(echo "$ranges" | grep -c .) ranges"
}
