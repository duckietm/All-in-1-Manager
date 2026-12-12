//! Group E parity: AtomCMS, your own CMS, Octane CMS and Gitea (tools/parity/Scenarios_E.cs).

mod common;

use aio_core::DatabaseCredentials;
use aio_remote::atom_cms::{self, AtomCmsState};
use aio_remote::custom_cms::{self, CustomCmsState};
use aio_remote::gitea::{self, GiteaSettings, GiteaState};
use aio_remote::recorder::Recorder;
use aio_remote::web_access::WebAccessSettings;
use aio_remote::{octane_cms, CommandResult};
use common::{answer, check, compare, log};

fn yes(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

fn opt(value: Option<&str>) -> String {
    value.unwrap_or("<none>").to_string()
}

fn opt_bool(value: Option<bool>) -> &'static str {
    match value {
        None => "<none>",
        Some(v) => yes(v),
    }
}

const ATOM_INSPECT_OUTPUT: &str = "conf_ADDRESS=hotel.example.com\nconf_SCHEME=https\nconf_CLOUDFLARE=yes\nconf_CMS=atom\nconf_CMS_PORT=86\nphp=8.5.1\ncomposer=yes\nnode=v26.12.1\noctane=yes\nemulator=yes\nname=My Hotel\nvendor=yes\ntheme=yes\nmigrated=yes\nkey=abc-123\ncompleted=1\nsite=yes\n";

fn note_atom(r: &Recorder, s: &AtomCmsState) {
    r.note(&format!(
        "site={} atom={} port={} php={} composer={} node={} octane={} emulator={} name={} vendor={} theme={} migrated={} serves={} key={} completed={} complete={}",
        opt(s.site.as_ref().map(|s| s.url()).as_deref()),
        yes(s.site.as_ref().is_some_and(|s| s.atom_cms)),
        s.site.as_ref().map(|s| s.cms_port).unwrap_or(-1),
        opt(s.php_version.as_deref()),
        yes(s.composer_present),
        opt(s.node_version.as_deref()),
        yes(s.octane_built),
        yes(s.emulator_configured),
        opt(s.hotel_name.as_deref()),
        yes(s.vendor_present),
        yes(s.theme_built),
        yes(s.migrated),
        yes(s.site_serves_atom),
        opt(s.installation_key.as_deref()),
        yes(s.installation_completed),
        yes(s.is_complete()),
    ));
}

fn note_custom(r: &Recorder, s: &CustomCmsState) {
    r.note(&format!(
        "site={} name={} root={} php={} content={}",
        opt(s.site().map(|s| s.url()).as_deref()),
        opt(s.current_name.as_deref()),
        opt(s.current_root.as_deref()),
        opt_bool(s.current_php),
        yes(s.folder_has_content)
    ));
}

fn note_gitea(r: &Recorder, s: &GiteaState) {
    r.note(&format!(
        "site={} docker={} traefik={} domain={} cloudflare={} port={} running={} version={} installed={}",
        opt(s.site.as_ref().map(|s| s.url()).as_deref()),
        yes(s.docker_running),
        yes(s.traefik_running),
        opt(s.domain.as_deref()),
        opt_bool(s.cloudflare),
        s.port,
        yes(s.running),
        opt(s.version.as_deref()),
        yes(s.installed())
    ));
}

fn problems(results: impl IntoIterator<Item = (String, Option<String>)>) -> String {
    results.into_iter().map(|(input, result)| format!("[{input}] -> {}\n", result.as_deref().unwrap_or("<ok>"))).collect()
}

fn https() -> WebAccessSettings {
    WebAccessSettings { atom_cms: true, ..WebAccessSettings::new("www.example.com", true, true) }
}

fn ip() -> WebAccessSettings {
    WebAccessSettings::new("192.0.2.10", false, false)
}

fn custom() -> WebAccessSettings {
    WebAccessSettings { custom_cms: Some("mycms".into()), cms_port: 87, ..WebAccessSettings::new("hotel.example.com", true, false) }
}

fn credentials() -> DatabaseCredentials {
    DatabaseCredentials::new("127.0.0.1", 3306, "hotel", "root", "rootpw", "cmsuser", "p'w$\"x\\y")
}

#[tokio::test]
async fn atom_cms_scripts() {
    check("atom_cms_inspect_empty", None, |s| async move {
        let state = atom_cms::inspect(&*s).await?;
        note_atom(&s, &state);
        Ok(())
    })
    .await;
    check("atom_cms_inspect_installed", answer(&[("php8.5", ATOM_INSPECT_OUTPUT)]), |s| async move {
        let state = atom_cms::inspect(&*s).await?;
        note_atom(&s, &state);
        Ok(())
    })
    .await;
    check("atom_cms_configure_env_https", None, |s| async move {
        atom_cms::configure_env(&*s, &https(), "My \"Hotel\" $1 it's", Some(&credentials()), &log).await
    })
    .await;
    check("atom_cms_configure_env_ip", None, |s| async move { atom_cms::configure_env(&*s, &ip(), "Hotel", None, &log).await }).await;
    check("atom_cms_composer_install", None, |s| async move { atom_cms::composer_install(&*s, &log).await }).await;
    check("atom_cms_migrate_first", answer(&[("FIRST=", "  migrated\nFIRST=yes\n")]), |s| async move {
        let first = atom_cms::migrate(&*s, "It's \\ Hotel", &log).await?;
        s.note(&format!("first={}", yes(first)));
        Ok(())
    })
    .await;
    check("atom_cms_migrate_again", None, |s| async move {
        let first = atom_cms::migrate(&*s, "Hotel", &log).await?;
        s.note(&format!("first={}", yes(first)));
        Ok(())
    })
    .await;
    check(
        "atom_cms_migrate_fails",
        Some(Box::new(|_: &str, _: &str, _: Option<&str>| CommandResult {
            exit_code: 1,
            output: "something\nERROR: boom\nlast line\n".into(),
            error: String::new(),
        })),
        |s| async move { atom_cms::migrate(&*s, "Hotel", &log).await },
    )
    .await;
    check("atom_cms_installation_key_https", answer(&[("KEY=", "KEY=abc-123\nCOMPLETED=1\n")]), |s| async move {
        let (key, completed) = atom_cms::installation_key(&*s, &https(), &log).await?;
        s.note(&format!("key={} completed={}", opt(key.as_deref()), yes(completed)));
        Ok(())
    })
    .await;
    check("atom_cms_installation_key_ip", None, |s| async move {
        let (key, completed) = atom_cms::installation_key(&*s, &ip(), &log).await?;
        s.note(&format!("key={} completed={}", opt(key.as_deref()), yes(completed)));
        Ok(())
    })
    .await;
    check("atom_cms_test_https", None, |s| async move { atom_cms::test(&*s, &https(), &log).await }).await;
    check("atom_cms_test_ip", None, |s| async move { atom_cms::test(&*s, &ip(), &log).await }).await;
}

const CUSTOM_ENV: &str = "conf_ADDRESS=hotel.example.com\nconf_SCHEME=https\nconf_CMS=custom\nconf_CMS_NAME=oldcms\nconf_CMS_PORT=87\n";

#[tokio::test]
async fn custom_cms_scripts() {
    check("custom_cms_inspect_none", None, |s| async move {
        let state = custom_cms::inspect(&*s, None).await?;
        note_custom(&s, &state);
        Ok(())
    })
    .await;
    check("custom_cms_inspect_invalid_name", None, |s| async move {
        let state = custom_cms::inspect(&*s, Some("Bad Name")).await?;
        note_custom(&s, &state);
        Ok(())
    })
    .await;
    check(
        "custom_cms_inspect_name",
        answer(&[("php8.5", CUSTOM_ENV), ("fastcgi_pass", "root=/var/www/mycms/public\nphp=yes\ncontent=yes\n")]),
        |s| async move {
            let state = custom_cms::inspect(&*s, Some("mycms")).await?;
            note_custom(&s, &state);
            Ok(())
        },
    )
    .await;
    check("custom_cms_inspect_current", answer(&[("php8.5", CUSTOM_ENV), ("fastcgi_pass", "root=/var/www/oldcms\nphp=no\n")]), |s| async move {
        let state = custom_cms::inspect(&*s, Some("")).await?;
        note_custom(&s, &state);
        Ok(())
    })
    .await;
    check("custom_cms_inspect_other_root", answer(&[("fastcgi_pass", "root=/srv/elsewhere\nphp=maybe\n")]), |s| async move {
        let state = custom_cms::inspect(&*s, Some("mycms")).await?;
        note_custom(&s, &state);
        Ok(())
    })
    .await;
    check("custom_cms_check_git_access", None, |s| async move {
        custom_cms::check_git_access(&*s, "https://github.com/owner/it's.git", &log).await
    })
    .await;
    check("custom_cms_extract_zip", None, |s| async move { custom_cms::extract_zip(&*s, "/tmp/my cms.zip", "mycms", &log).await }).await;
    check("custom_cms_prepare_php", None, |s| async move { custom_cms::prepare(&*s, "mycms", " /public/ ", true, &log).await }).await;
    check("custom_cms_prepare_static", None, |s| async move { custom_cms::prepare(&*s, "mycms", "/", false, &log).await }).await;
    check("custom_cms_test_https", None, |s| async move { custom_cms::test(&*s, &custom(), &log).await }).await;
    check("custom_cms_test_ip", None, |s| async move { custom_cms::test(&*s, &ip(), &log).await }).await;

    let mut results: Vec<(String, Option<String>)> = Vec::new();
    for n in ["", "mycms", "My CMS", "abcdefghijklm", "hotel", "gamedata", "cms2"] {
        results.push((format!("name {n}"), custom_cms::name_problem(n)));
    }
    for r in ["/", "/public", "/public/", "public", "/../etc", "/a/./b", "/a b", "//"] {
        results.push((format!("root {r}"), custom_cms::root_problem(r)));
    }
    for u in ["https://github.com/owner/cms.git", "https://git.example.com:3000/o/c", "http://github.com/o/c", "git@github.com:o/c.git"] {
        results.push((format!("git {u}"), custom_cms::git_url_problem(u)));
    }
    for u in ["https://github.com/owner/My-CMS.git", "https://github.com/owner/Very_Long-Name-Of-CMS.GIT/", "x"] {
        results.push((format!("name-from-url {u}"), Some(custom_cms::name_from_url(u))));
    }
    for r in [" /public/ ", "", "/", "a", "/web/dist//"] {
        results.push((format!("normalize {r}"), Some(format!("{} {}", custom_cms::normalize_root(r), custom_cms::root_path("mycms", r)))));
    }
    compare("custom_cms_problems", &problems(results));
}

#[tokio::test]
async fn ws_proxy_scripts() {
    use aio_remote::ws_proxy;
    let proxied = WebAccessSettings { ws_host: Some("ws.hotel.example.com".into()), ws_proxies: vec!["203.0.113.10".into(), "2001:db8::/48".into()], ..https() };
    check("ws_proxy_firewall", None, |s| async move { ws_proxy::configure_firewall(&*s, &["203.0.113.10".to_string(), "2001:db8::/48".to_string()], &log).await }).await;
    check("ws_proxy_firewall_removed", None, |s| async move { ws_proxy::configure_firewall(&*s, &[], &log).await }).await;
    check("ws_proxy_serve_configuration", None, |s| async move { aio_remote::octane::serve_configuration(&*s, &log).await }).await;
    check("ws_proxy_test", answer(&[("Sec-WebSocket-Key", "LOCAL=yes\nPROXY=yes\n")]), |s| async move {
        let result = ws_proxy::test(&*s, &https(), "ws.hotel.example.com", &log).await?;
        s.note(&format!("result: {result:?}"));
        Ok(())
    })
    .await;
    check("ws_proxy_octane_configure", None, |s| async move { aio_remote::octane::configure(&*s, &proxied, &log, false).await }).await;
}

#[tokio::test]
async fn octane_cms_scripts() {
    check(
        "octane_cms_inspect",
        answer(&[
            ("php8.5", "conf_ADDRESS=hotel.example.com\nconf_SCHEME=https\nconf_CMS=octanecms\nconf_CMS_PORT=88\n"),
            ("epicnext-cms.service", "name=Octane\norigin=https://github.com/duckietm/Octane-CMS.git\nbranch=dev\nbuilt=yes\nservice=yes\nrunning=yes\nepicnext=yes\n"),
        ]),
        |s| async move {
            let st = octane_cms::inspect(&*s).await?;
            s.note(&format!(
                "site={} octanecms={} name={} origin={} branch={} built={} service={} running={} old_epicnext={} installed={}",
                opt(st.site().map(|s| s.url()).as_deref()),
                yes(st.site().is_some_and(|s| s.octane_cms)),
                opt(st.hotel_name.as_deref()),
                opt(st.origin.as_deref()),
                opt(st.branch.as_deref()),
                yes(st.built),
                yes(st.service_installed),
                yes(st.service_running),
                yes(st.old_epicnext),
                yes(st.installed())
            ));
            Ok(())
        },
    )
    .await;
    check("octane_cms_remove_old_epicnext", None, |s| async move { octane_cms::remove_old_epicnext(&*s, &log).await }).await;
    check("octane_cms_prepare_tools", None, |s| async move { octane_cms::prepare_tools(&*s, &log).await }).await;
    check("octane_cms_configure_env_credentials", None, |s| async move {
        octane_cms::configure_env(&*s, &https(), Some(&credentials()), &log).await
    })
    .await;
    check("octane_cms_configure_env_ip", None, |s| async move { octane_cms::configure_env(&*s, &ip(), None, &log).await }).await;
    check("octane_cms_sync_env", None, |s| async move { octane_cms::sync_env(&*s, Some(&https()), &log).await }).await;
    check("octane_cms_sync_env_no_site", None, |s| async move { octane_cms::sync_env(&*s, None, &log).await }).await;
    check("octane_cms_set_client_preload_off", None, |s| async move {
        let installed = octane_cms::set_client_preload(&*s, false, &log).await?;
        s.note(&format!("result: {installed}"));
        Ok(())
    })
    .await;
    // Polaris' websocket encryption and the client's: on (https, an Octane with crypto.ws), off on http, off with an
    // older Octane, nothing without Octane.
    for (name, client, site, on) in [
        ("octane_ws_encryption_on", "CLIENT=yes", https(), true),
        ("octane_ws_encryption_off", "CLIENT=yes", https(), false),
        ("octane_ws_encryption_http", "CLIENT=yes", ip(), true),
        ("octane_ws_encryption_old_client", "CLIENT=old", https(), true),
        ("octane_ws_encryption_no_client", "CLIENT=none", https(), true),
    ] {
        let respond: Option<Box<dyn Fn(&str, &str, Option<&str>) -> CommandResult + Send + Sync>> = Some(Box::new(move |_: &str, command: &str, _: Option<&str>| {
            CommandResult::ok(if command.contains("CLIENT=") { client } else if command.contains("SETTINGS=") { "SETTINGS=yes" } else { "" })
        }));
        check(name, respond, |s| async move {
            let outcome = aio_remote::octane::set_ws_encryption(&*s, &site, on, &log).await?;
            s.note(&format!("result: {outcome:?}"));
            Ok(())
        })
        .await;
    }
    check("octane_cms_build", None, |s| async move { octane_cms::build(&*s, &log).await }).await;
    check("octane_cms_start_service", None, |s| async move { octane_cms::start_service(&*s, "My \"Hotel\" $1 it's", &log).await }).await;
    check("octane_cms_restart", None, |s| async move { octane_cms::restart(&*s, &log).await }).await;
    check("octane_cms_remove_service_keep", None, |s| async move { octane_cms::remove_service(&*s, false, &log).await }).await;
    check("octane_cms_remove_service_delete", None, |s| async move { octane_cms::remove_service(&*s, true, &log).await }).await;
    check("octane_cms_test_https", None, |s| async move { octane_cms::test(&*s, &https(), &log).await }).await;
    check("octane_cms_test_ip", None, |s| async move { octane_cms::test(&*s, &ip(), &log).await }).await;
}

fn gitea_https() -> GiteaSettings {
    GiteaSettings { domain: "git.example.com".into(), https: true, cloudflare: true, admin_user: "gitadmin".into(), admin_email: "admin@example.com".into() }
}

fn gitea_http() -> GiteaSettings {
    GiteaSettings { domain: "git.example.org".into(), https: false, cloudflare: false, admin_user: "o'neil".into(), admin_email: "o'neil@example.org".into() }
}

#[tokio::test]
async fn gitea_scripts() {
    check("gitea_inspect_empty", None, |s| async move {
        let state = gitea::inspect(&*s).await?;
        note_gitea(&s, &state);
        Ok(())
    })
    .await;
    check(
        "gitea_inspect_installed",
        answer(&[(
            "gitea_",
            "conf_ADDRESS=example.com\nconf_SCHEME=https\ndocker=yes\ntraefik=true\ngitea_DOMAIN=git.example.com\ngitea_CLOUDFLARE=no\ngitea_PORT=89\nrunning=true\nversion=1.25.1\n",
        )]),
        |s| async move {
            let state = gitea::inspect(&*s).await?;
            note_gitea(&s, &state);
            Ok(())
        },
    )
    .await;
    check("gitea_check_dns_cloudflare", None, |s| async move { gitea::check_dns(&*s, &gitea_https(), &log).await }).await;
    check("gitea_check_dns_plain", None, |s| async move { gitea::check_dns(&*s, &gitea_http(), &log).await }).await;
    check("gitea_install_https_cloudflare", answer(&[("PORT=", "PORT=86\nPASSWORD=Secr3t\n")]), |s| async move {
        let r = gitea::install(&*s, &gitea_https(), &log).await?;
        s.note(&format!("port={} password={} existed={} cert={}", r.port, opt(r.admin_password.as_deref()), yes(r.admin_existed), yes(r.certificate_valid)));
        Ok(())
    })
    .await;
    check("gitea_install_http", answer(&[("PORT=", "ADMIN=existed\nPORT=87\n")]), |s| async move {
        let r = gitea::install(&*s, &gitea_http(), &log).await?;
        s.note(&format!("port={} password={} existed={} cert={}", r.port, opt(r.admin_password.as_deref()), yes(r.admin_existed), yes(r.certificate_valid)));
        Ok(())
    })
    .await;
    check("gitea_update", None, |s| async move { gitea::update(&*s, &log).await }).await;
    check("gitea_remove_domain_delete", None, |s| async move { gitea::remove(&*s, Some("git.example.com"), true, true, &log).await }).await;
    check("gitea_remove_no_domain_keep", None, |s| async move { gitea::remove(&*s, None, false, false, &log).await }).await;
    check("gitea_test_https", answer(&[("CERT=", "CERT=yes\n")]), |s| async move {
        let cert = gitea::test(&*s, &gitea_https(), &log).await?;
        s.note(&format!("cert={}", yes(cert)));
        Ok(())
    })
    .await;
    check("gitea_test_http", None, |s| async move {
        let cert = gitea::test(&*s, &gitea_http(), &log).await?;
        s.note(&format!("cert={}", yes(cert)));
        Ok(())
    })
    .await;

    let hotel = WebAccessSettings::new("Example.com", true, false);
    let long = format!("{}.com", vec!["a".repeat(60); 5].join("."));
    let mut results: Vec<(String, Option<String>)> = Vec::new();
    for d in ["git.example.com", "example", "-a.example.com", "a.b", "example.com", "x.y.example.co.uk", long.as_str()] {
        results.push((format!("domain {d}"), gitea::domain_problem(d, Some(&hotel))));
    }
    let long_user = "u".repeat(41);
    for u in ["gitadmin", "Admin", ".x", "a", long_user.as_str(), "user.name"] {
        results.push((format!("user {u}"), gitea::user_problem(u)));
    }
    for e in ["a@b.cd", "a@b", "a b@c.de"] {
        results.push((format!("email {e}"), gitea::email_problem(e)));
    }
    let sites = [None, Some(WebAccessSettings::new("www.example.com", true, false)), Some(WebAccessSettings::new("example.com", true, false)), Some(ip())];
    for site in &sites {
        results.push((
            format!("suggest {}", site.as_ref().map(|s| s.address.as_str()).unwrap_or("")),
            Some(gitea::suggested_domain(site.as_ref())),
        ));
    }
    compare("gitea_problems", &problems(results));
}

#[tokio::test]
async fn develop_scripts() {
    use aio_remote::develop;
    let dev = || develop::dev_site("dev.hotel.example.com", &https(), false);
    let with_cms = || develop::dev_site("dev.hotel.example.com", &https(), true);
    check("develop_inspect", answer(&[("develop.env", "dev_ADDRESS=dev.hotel.example.com\nproddb=habbo\ndevdb=habbo_dev\ndevdbthere=1\nemulator=yes\noctane=yes\nbuilt=yes\nrunning=yes\n")]), |s| async move {
        let state = develop::inspect(&*s).await?;
        s.note(&format!("state: {state:?}"));
        Ok(())
    })
    .await;
    check("develop_check", None, |s| async move { develop::check(&*s, "dev.hotel.example.com", &https(), &log).await }).await;
    check("develop_emulator", answer(&[("build.sh", "JAR=/var/www/develop/emulator/Emulator/target/Polaris-1.0-jar-with-dependencies.jar\n")]), |s| async move {
        let jar = develop::clone_and_build_emulator(&*s, "/usr/lib/jvm/java-25-openjdk-amd64", &log).await?;
        s.note(&format!("jar: {jar}"));
        Ok(())
    })
    .await;
    check("develop_database", answer(&[("mariadb-dump", "DATABASE=habbo_dev\nCOPIED=yes\n")]), |s| async move {
        let result = develop::copy_database(&*s, true, &log).await?;
        s.note(&format!("result: {result:?}"));
        Ok(())
    })
    .await;
    check("develop_configure_emulator", None, |s| async move { develop::configure_emulator(&*s, &dev(), &https(), "habbo_dev", false, &log).await }).await;
    check("develop_client", None, |s| async move {
        develop::clone_client(&*s, &log).await?;
        develop::configure_and_build_client(&*s, &dev(), &https(), &log).await
    })
    .await;
    check("develop_publish", None, |s| async move { develop::publish(&*s, &dev(), "habbo_dev", &log).await }).await;
    check("develop_test", answer(&[("bootstrap.js", "SITE=yes\nSOCKET=yes\n")]), |s| async move {
        let result = develop::test(&*s, &dev(), &log).await?;
        s.note(&format!("result: {result:?}"));
        Ok(())
    })
    .await;
    check("develop_remove", None, |s| async move { develop::remove(&*s, true, &log).await }).await;
    check("develop_cms", None, |s| async move { develop::set_up_cms(&*s, &with_cms(), &https(), "habbo_dev", &log).await }).await;
    check("develop_cms_off", None, |s| async move { develop::cms_off(&*s, &log).await }).await;
    check("develop_client_cms", None, |s| async move { develop::configure_and_build_client(&*s, &with_cms(), &https(), &log).await }).await;
    check("develop_publish_cms", None, |s| async move { develop::publish(&*s, &with_cms(), "habbo_dev", &log).await }).await;
    check("develop_test_cms", answer(&[("bootstrap.js", "CMS=yes\nSITE=yes\nSOCKET=yes\n")]), |s| async move {
        let result = develop::test(&*s, &with_cms(), &log).await?;
        s.note(&format!("result: {result:?}"));
        Ok(())
    })
    .await;
}
