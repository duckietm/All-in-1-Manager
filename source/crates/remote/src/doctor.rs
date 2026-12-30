//! The health check: one short read-only script that collects what says whether the hotel is well (the services, the
//! hotel answering, the disk and memory, the certificate, the last database backup, pending updates, a reboot, the
//! firewall and the clock). It changes nothing on the server; the window turns the facts into green, yellow and red
//! lines with a fix next to the problems.

use crate::script::ScriptValues;
use crate::server::{Result, Server, ServerError};
use crate::{emulator, server_tools, web_access};

/// A systemd service the hotel uses: not installed, running, or installed but not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Missing,
    Running,
    Stopped,
}

impl Service {
    fn parse(value: Option<&str>) -> Service {
        match value {
            Some("active") => Service::Running,
            Some("") | None | Some("missing") => Service::Missing,
            Some(_) => Service::Stopped,
        }
    }
}

/// What the script found. `None` means it could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub emulator: Service,
    pub emulator_port: bool,
    /// The websocket port checked: `ws.port` in `emulator_settings`, else in config.ini, else 2096.
    pub emulator_port_number: u16,
    pub mariadb: Service,
    pub nginx: Service,
    pub php_fpm: Service,
    pub docker: Service,
    /// The Traefik container: None when web access is not set up.
    pub traefik_running: Option<bool>,
    pub fail2ban: Service,
    pub crowdsec_running: Option<bool>,
    /// The HTTP status of the site where Traefik sends `/`: the hotel site on 127.0.0.1:85, or the CMS' own port
    /// ([`Facts::cms_port`]); None without the hotel site.
    pub hotel_status: Option<u16>,
    /// The CMS' own NGINX port from Traefik's hotel.env (CMS_PORT), and its name; None when the hotel site on 85 is the
    /// site (Octane alone, or a legacy AtomCMS).
    pub cms_port: Option<u16>,
    pub cms_name: Option<String>,
    /// With a CMS on its own port: the HTTP status of Octane on 127.0.0.1:85/client/ (the site on 85 answers 404 on `/`).
    pub client_status: Option<u16>,
    pub disk_used_percent: Option<u8>,
    pub disk_free_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
    pub swap_used_percent: Option<u8>,
    pub load: Option<f64>,
    pub cores: Option<u32>,
    /// The hotel's https address, and the days its certificate is still valid.
    pub https_address: Option<String>,
    pub certificate_days: Option<i64>,
    /// Days since the newest database backup in the backup folder; None when there is none.
    pub backup_age_days: Option<i64>,
    pub updates: Option<u32>,
    pub security_updates: Option<u32>,
    pub reboot_required: bool,
    pub ufw_installed: bool,
    pub ufw_active: bool,
    /// Web access is behind Cloudflare (hotel.env).
    pub cloudflare: bool,
    /// ufw lets everyone reach 80/443; the rules that let Cloudflare's ranges reach them; the emulator's 2096 open to everyone.
    pub web_open_to_all: bool,
    pub cloudflare_web_rules: i64,
    pub polaris_open_to_all: bool,
    pub clock_synchronized: Option<bool>,
    /// The processor (see crate::cpu); None when it could not be read or is not x86-64.
    pub processor: Option<crate::cpu::Processor>,
    /// Octane settings the hotel still sets under a name a newer Octane replaced: the client reads the newer name, so
    /// an older one beside it has no effect. None without an Octane that reports them (`scripts/sync-config.mjs`).
    pub octane_old_names: Option<u32>,
    /// What Tools → Clean up emulator folder would remove (Polaris' files after the migration and other strays): the
    /// number of items and their KB. None while Octane-Emulator is not installed or Polaris still runs.
    pub emulator_leftovers: Option<(u32, u64)>,
    /// Who draws photos: Octane UI's camera.render.mode as the hotel serves it (its default "server" when no file sets
    /// it), the emulator's (from emulator_settings, its default "server"), and how many camera.render.assets.* the
    /// emulator has. None for each where there is none (no built client; Polaris or no Octane-Emulator).
    pub camera_client: Option<String>,
    pub camera_emulator: Option<String>,
    pub camera_assets: u32,
}

const SCRIPT: &str = r#"set +e
unit() {
  if [ -d /run/systemd/system ] && systemctl list-unit-files "$1.service" 2>/dev/null | grep -q "^$1\.service"; then
    systemctl is-active "$1" 2>/dev/null || true
  else
    echo missing
  fi
}
echo "emulator=$(unit emulator)"
# The websocket port the emulator listens on: the hotel's own setting goes first, as the emulator reads it.
emu={{Emulator}}
emudb=$(grep -sE '^db.database=' "$emu/config.ini" | cut -d= -f2 | tr -d '[:space:]')
port=
[ -n "$emudb" ] && port=$(mariadb -N "$emudb" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` = 'ws.port'" 2>/dev/null | tr -d '[:space:]')
[ -n "$port" ] || port=$(grep -sE '^ws.port=' "$emu/config.ini" | cut -d= -f2 | tr -d '[:space:]')
case "$port" in ''|*[!0-9]*) port=2096 ;; esac
echo "emulator_port_number=$port"
echo "emulator_port=$(ss -Hltn "sport = :$port" 2>/dev/null | grep -q . && echo yes)"
echo "mariadb=$(unit mariadb)"
echo "nginx=$(unit nginx)"
echo "php=$(unit php8.5-fpm)"
echo "docker=$(unit docker)"
if command -v docker >/dev/null 2>&1; then
  echo "traefik=$(docker inspect -f '{{.State.Running}}' traefik 2>/dev/null)"
  echo "crowdsec=$(docker inspect -f '{{.State.Running}}' crowdsec 2>/dev/null)"
fi
echo "fail2ban=$(unit fail2ban)"
status() { curl -s --noproxy '*' -o /dev/null -w '%{http_code}' --max-time 8 "$1" 2>/dev/null; }
if [ -e {{HotelSiteFile}} ]; then
  # Traefik sends the site to the port in hotel.env when the CMS has its own NGINX site; 85 then only serves /client.
  cms_port=$(sed -n 's/^CMS_PORT=//p' {{TraefikDirectory}}/hotel.env 2>/dev/null | head -1)
  case "$cms_port" in ''|*[!0-9]*) cms_port= ;; esac
  if [ -n "$cms_port" ]; then
    echo "cms_port=$cms_port"
    echo "cms_name=$(sed -n 's/^CMS_NAME=//p' {{TraefikDirectory}}/hotel.env 2>/dev/null | head -1)"
    echo "hotel=$(status http://127.0.0.1:$cms_port/)"
    echo "client=$(status http://127.0.0.1:{{HotelPort}}/client/)"
  else
    echo "hotel=$(status http://127.0.0.1:{{HotelPort}}/)"
  fi
fi
df -P / 2>/dev/null | awk 'NR==2 {gsub("%", "", $5); print "disk_used=" $5; print "disk_free=" $4 * 1024}'
awk '/^MemTotal:/ {print "mem_total=" $2 * 1024} /^MemAvailable:/ {print "mem_available=" $2 * 1024}
     /^SwapTotal:/ {st=$2} /^SwapFree:/ {sf=$2} END {if (st > 0) print "swap_used=" int((st - sf) * 100 / st)}' /proc/meminfo
echo "load=$(cut -d' ' -f1 /proc/loadavg)"
echo "cores=$(nproc 2>/dev/null)"
env={{TraefikDirectory}}/hotel.env
if [ -f "$env" ] && grep -q '^SCHEME=https' "$env"; then
  address=$(sed -n 's/^ADDRESS=//p' "$env")
  echo "https=$address"
  end=$(echo | timeout 10 openssl s_client -connect 127.0.0.1:443 -servername "$address" 2>/dev/null | openssl x509 -noout -enddate 2>/dev/null | cut -d= -f2)
  [ -n "$end" ] && echo "cert_days=$(( ($(date -d "$end" +%s) - $(date +%s)) / 86400 ))"
fi
newest=$(find {{Backups}} -maxdepth 1 -name '*.sql.gz' -printf '%T@\n' 2>/dev/null | sort -n | tail -1 | cut -d. -f1)
[ -n "$newest" ] && echo "backup_age=$(( ($(date +%s) - newest) / 86400 ))"
if command -v apt-get >/dev/null 2>&1; then
  pending=$(apt-get -s -o Debug::NoLocking=1 upgrade 2>/dev/null | grep '^Inst ')
  echo "updates=$(printf '%s\n' "$pending" | grep -c '^Inst ')"
  echo "security=$(printf '%s\n' "$pending" | grep -ci 'security')"
fi
echo "reboot=$([ -f /var/run/reboot-required ] && echo yes)"
echo "ufw_installed=$(command -v ufw >/dev/null 2>&1 && echo yes)"
status=$(ufw status verbose 2>/dev/null)
echo "ufw=$(echo "$status" | grep -q '^Status: active' && echo yes)"
{{FirewallWebCheck}}
echo "cloudflare=$(grep -qs '^CLOUDFLARE=yes' {{TraefikDirectory}}/hotel.env && echo yes)"
echo "ntp=$(timedatectl show -p NTPSynchronized --value 2>/dev/null)"
echo "machine=$(uname -m)"
echo "cpu_flags=$(grep -m1 '^flags' /proc/cpuinfo 2>/dev/null | cut -d: -f2)"
# Octane's own yarn config:sync, which only reads: it names the settings the hotel sets under a name a newer Octane
# replaced. Counting them here keeps the one list of renamed settings in Octane, where it belongs.
if [ -f {{Octane}}/scripts/sync-config.mjs ] && command -v node >/dev/null 2>&1; then
  report=$(cd {{Octane}} && timeout 30 node scripts/sync-config.mjs 2>/dev/null)
  echo "octane_old_names=$(printf '%s\n' "$report" | sed -n 's/.*\[sync-config\] \([0-9][0-9]*\) old name(s) still read.*/\1/p' | head -1)"
fi
# What Clean up emulator folder would remove (its own listing, which changes nothing), in a subshell for its exits.
leftovers=$( (
{{Cleanup}}
) 2>/dev/null)
case "$leftovers" in *STOP=*) ;; *)
  echo "leftovers=$(printf '%s\n' "$leftovers" | grep -c '^ITEM=') $(printf '%s\n' "$leftovers" | sed -n 's/^TOTAL=//p' | head -1)" ;;
esac
# Who draws photos. The client: the last file it loads that sets camera.render.mode, as the hotel serves it.
served={{Served}}
if [ -d "$served" ]; then
  mode=server
  for f in "$served/ui-config.json" "$served/ui-config.jsonc" "$served/config/server.jsonc" "$served/config/hotel.jsonc" "$served/config/features.jsonc" "$served/config/data.jsonc"; do
    m=$(grep -soE '"camera\.render\.mode"[[:space:]]*:[[:space:]]*"[A-Za-z]*"' "$f" | tail -1 | sed -E 's/.*"([A-Za-z]*)"$/\1/')
    [ -n "$m" ] && mode=$m
  done
  echo "camera_client=$mode"
fi
# The emulator (Octane-Emulator only): its row, and the asset settings it draws with.
if [ -n "$emudb" ] && [ -x "$emu/{{Program}}" ] && ! grep -qs 'jar-with-dependencies' "$emu/emulator"; then
  m=$(mariadb -N "$emudb" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` = 'camera.render.mode'" 2>/dev/null | tr -d '[:space:]')
  echo "camera_emulator=${m:-server}"
  echo "camera_assets=$(mariadb -N "$emudb" -e "SELECT COUNT(*) FROM emulator_settings WHERE \`key\` IN ('camera.render.assets.furniture_dir', 'camera.render.assets.figure_dir', 'camera.render.assets.pet_dir', 'camera.render.assets.room_library') AND TRIM(\`value\`) <> ''" 2>/dev/null | tr -d '[:space:]')"
fi
true"#;

/// The script, with this layout's backup folder and the hotel site's port.
pub fn script() -> String {
    SCRIPT
        .replace("{{HotelPort}}", web_access::NGINX_PORT)
        .replace("{{Emulator}}", &crate::server::shell_quote(&crate::emulator::directory()))
        .replace("{{TraefikDirectory}}", web_access::traefik_directory())
        .replace("{{HotelSiteFile}}", crate::hotel_site::file())
        .replace("{{Backups}}", &server_tools::backup_directory())
        .replace("{{Octane}}", &crate::octane::octane())
        .replace("{{FirewallWebCheck}}", &crate::harden::firewall_web_check())
        .replace("{{Cleanup}}", &crate::emulator::cleanup_script(false))
        .replace("{{Served}}", &crate::server::shell_quote(&format!("{}/configuration", crate::octane::dist())))
        .replace("{{Program}}", crate::emulator::PROGRAM)
}

pub fn parse(output: &str) -> Facts {
    let v = ScriptValues::parse(output);
    let number = |key: &str| v.get(key).and_then(|x| x.parse::<u64>().ok());
    let flag = |key: &str| v.get(key).map(|x| x == "true");
    Facts {
        emulator: Service::parse(v.get("emulator")),
        emulator_port: v.yes("emulator_port"),
        emulator_port_number: v.get("emulator_port_number").and_then(|p| p.trim().parse().ok()).unwrap_or(2096),
        mariadb: Service::parse(v.get("mariadb")),
        nginx: Service::parse(v.get("nginx")),
        php_fpm: Service::parse(v.get("php")),
        docker: Service::parse(v.get("docker")),
        traefik_running: flag("traefik"),
        fail2ban: Service::parse(v.get("fail2ban")),
        crowdsec_running: flag("crowdsec"),
        hotel_status: v.get("hotel").and_then(|x| x.parse().ok()),
        cms_port: v.get("cms_port").and_then(|x| x.parse().ok()),
        cms_name: v.string("cms_name"),
        client_status: v.get("client").and_then(|x| x.parse().ok()),
        disk_used_percent: v.get("disk_used").and_then(|x| x.parse().ok()),
        disk_free_bytes: number("disk_free"),
        memory_total_bytes: number("mem_total"),
        memory_available_bytes: number("mem_available"),
        swap_used_percent: v.get("swap_used").and_then(|x| x.parse().ok()),
        load: v.get("load").and_then(|x| x.parse().ok()),
        cores: v.get("cores").and_then(|x| x.parse().ok()),
        https_address: v.string("https"),
        certificate_days: v.get("cert_days").and_then(|x| x.parse().ok()),
        backup_age_days: v.get("backup_age").and_then(|x| x.parse().ok()),
        updates: v.get("updates").and_then(|x| x.parse().ok()),
        security_updates: v.get("security").and_then(|x| x.parse().ok()),
        reboot_required: v.yes("reboot"),
        ufw_installed: v.yes("ufw_installed"),
        ufw_active: v.yes("ufw"),
        cloudflare: v.yes("cloudflare"),
        web_open_to_all: v.yes("webopen"),
        cloudflare_web_rules: v.int("webcf"),
        polaris_open_to_all: v.yes("polarisopen"),
        clock_synchronized: v.get("ntp").map(|x| x == "yes"),
        processor: match (v.get("machine"), v.get("cpu_flags")) {
            (Some("x86_64"), Some(flags)) => Some(crate::cpu::Processor::new("x86_64", flags)),
            _ => None,
        },
        octane_old_names: v.get("octane_old_names").and_then(|x| x.parse::<u32>().ok()),
        emulator_leftovers: v.get("leftovers").and_then(|x| {
            let (count, kb) = x.trim().split_once(' ').unwrap_or((x.trim(), "0"));
            Some((count.parse().ok()?, kb.parse().unwrap_or(0)))
        }),
        camera_client: v.string("camera_client").map(|m| m.to_lowercase()),
        camera_emulator: v.string("camera_emulator").map(|m| m.to_lowercase()),
        camera_assets: v.get("camera_assets").and_then(|x| x.trim().parse().ok()).unwrap_or(0),
    }
}

/// Runs the check (read only).
pub async fn check(server: &dyn Server) -> Result<Facts> {
    let result = server.run_as_root(&script()).await?;
    if result.output.trim().is_empty() && !result.succeeded() {
        return Err(ServerError(format!("The health check could not run: {}", result.error.trim())).into());
    }
    Ok(parse(&result.output))
}

/// The emulator's folder, for messages.
pub fn emulator_directory() -> String {
    emulator::directory()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftovers_in_the_emulator_folder() {
        assert_eq!(parse("leftovers=3 60\n").emulator_leftovers, Some((3, 60)));
        assert_eq!(parse("leftovers=0 0\n").emulator_leftovers, Some((0, 0)));
        assert_eq!(parse("").emulator_leftovers, None);
    }

    #[test]
    fn a_healthy_server() {
        let facts = parse(
            "emulator=active\nemulator_port=yes\nmariadb=active\nnginx=active\nphp=active\ndocker=active\ntraefik=true\ncrowdsec=\n\
             fail2ban=missing\nhotel=200\ndisk_used=41\ndisk_free=52613349376\nmem_total=8331239424\nmem_available=5123345408\n\
             load=0.42\ncores=4\nhttps=hotel.example.com\ncert_days=63\nbackup_age=0\nupdates=3\nsecurity=1\nreboot=\n\
             ufw_installed=yes\nufw=yes\nntp=yes\n",
        );
        assert_eq!(facts.emulator, Service::Running);
        // Without a ws.port anywhere, the emulator's own default.
        assert_eq!(facts.emulator_port_number, 2096);
        assert_eq!(parse("emulator_port_number=3096\n").emulator_port_number, 3096);
        assert_eq!(facts.fail2ban, Service::Missing);
        assert_eq!(facts.traefik_running, Some(true));
        assert_eq!(facts.crowdsec_running, None);
        assert_eq!(facts.hotel_status, Some(200));
        assert_eq!(facts.disk_used_percent, Some(41));
        assert_eq!(facts.certificate_days, Some(63));
        assert_eq!(facts.backup_age_days, Some(0));
        assert_eq!(facts.security_updates, Some(1));
        assert!(!facts.reboot_required);
        assert_eq!(facts.clock_synchronized, Some(true));
        assert_eq!(facts.swap_used_percent, None);
    }

    #[test]
    fn the_processor() {
        let generic = parse("machine=x86_64\ncpu_flags= fpu sse sse2 pni cx16 lahf_lm hypervisor\n").processor.unwrap();
        assert_eq!(generic.missing, ["SSSE3", "SSE4.1", "SSE4.2", "POPCNT"]);
        assert!(parse("machine=x86_64\ncpu_flags= sse sse2 pni ssse3 cx16 sse4_1 sse4_2 popcnt lahf_lm avx2\n").processor.unwrap().is_fine());
        // Not x86-64, or no flags: nothing to say.
        assert_eq!(parse("machine=aarch64\ncpu_flags= fp asimd\n").processor, None);
        assert_eq!(parse("machine=x86_64\ncpu_flags=\n").processor, None);
    }

    #[test]
    fn problems_and_unknowns() {
        let facts = parse("emulator=failed\nmariadb=inactive\nhotel=502\nreboot=yes\nntp=no\n");
        assert_eq!(facts.emulator, Service::Stopped);
        assert_eq!(facts.mariadb, Service::Stopped);
        assert_eq!(facts.nginx, Service::Missing);
        assert_eq!(facts.hotel_status, Some(502));
        assert!(facts.reboot_required);
        assert_eq!(facts.clock_synchronized, Some(false));
        assert_eq!(facts.processor, None);
        assert_eq!(facts.backup_age_days, None);
        assert_eq!(facts.certificate_days, None);
        assert_eq!((facts.cms_port, facts.client_status), (None, None));
    }

    #[test]
    fn a_cms_on_its_own_port() {
        let facts = parse("cms_port=88\ncms_name=Octane CMS\nhotel=200\nclient=404\n");
        assert_eq!(facts.cms_port, Some(88));
        assert_eq!(facts.cms_name.as_deref(), Some("Octane CMS"));
        assert_eq!((facts.hotel_status, facts.client_status), (Some(200), Some(404)));
    }

    #[test]
    fn the_script_reads_only() {
        let script = script();
        // Nothing that writes, restarts or installs.
        for word in [" restart", " start ", "apt-get install", " rm ", "> /", "systemctl stop", "ufw enable"] {
            assert!(!script.contains(word), "{word}");
        }
        assert!(script.contains("/var/backups/all-in-1"));
    }
}
