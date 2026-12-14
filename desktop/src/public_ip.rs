use std::{
    fmt::Write,
    net::IpAddr,
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;

const FLAGS: &[u8] = include_bytes!("public_ip_flags.bin");
const EMPTY: [u8; 560] = [0; 560];

fn flag(country: &str) -> &'static [u8] {
    FLAGS.chunks_exact(562)
        .find(|f| &f[..2] == country.as_bytes())
        .map(|f| &f[2..])
        .unwrap_or(&EMPTY)
}

async fn probe(client: &reqwest::Client, url: &str) -> Option<(IpAddr, String)> {
    let text = client
        .get(url)
        .send().await.ok()?
        .error_for_status().ok()?
        .text().await.ok()?;

    let ip = text.lines()
        .find_map(|s| s.strip_prefix("ip="))?
        .parse::<IpAddr>().ok()?;

    let country = text.lines()
        .find_map(|s| s.strip_prefix("loc="))
        .unwrap_or("")
        .to_ascii_uppercase();

    Some((ip, country))
}

fn commands(ip: IpAddr, ipv6: Option<&(IpAddr, String)>, country: &str, fresh: bool) -> Vec<String> {
    let mut frames = Vec::with_capacity(if ipv6.is_some() { 30 } else { 16 });

    let mut begin = format!("PUBLIC BEGIN {ip} {}", u8::from(fresh));

    if let Some((ipv6, _)) = ipv6 {
        let _ = write!(begin, " {ipv6}");
    }

    frames.push(begin);

    for (base, country) in [
        (0, Some(country)),
        (14, ipv6.map(|(_, country)| country.as_str())),
    ] {
        if let Some(country) = country {
            for (y, row) in flag(country).chunks_exact(40).enumerate() {
                let mut frame = format!("PUBLIC ROW {} ", base + y);

                for byte in row {
                    let _ = write!(frame, "{byte:02X}");
                }

                frames.push(frame);
            }
        }
    }

    frames.push("PUBLIC END".into());
    frames
}

pub fn start(
    runtime: &tokio::runtime::Handle,
) -> Result<watch::Receiver<Arc<Vec<String>>>, reqwest::Error> {
    let client4 = reqwest::Client::builder()
        .no_proxy()
        .resolve("one.one.one.one", "1.1.1.1:443".parse().unwrap())
        .timeout(Duration::from_secs(8))
        .build()?;

    let client6 = reqwest::Client::builder()
        .no_proxy()
        .resolve(
            "one.one.one.one",
            "[2606:4700:4700::1111]:443".parse().unwrap()
        )
        .timeout(Duration::from_secs(8))
        .build()?;

    let (tx, rx) = watch::channel(
        Arc::new(vec!["PUBLIC CLEAR".into()])
    );

    runtime.spawn(async move {
        let mut last = None;
        let mut tick = tokio::time::interval(Duration::from_secs(200));

        tick.set_missed_tick_behavior(
            tokio::time::MissedTickBehavior::Skip
        );

        loop {
            tick.tick().await;

            let (v4, v6) = tokio::join!(
                probe(&client4, "https://1.1.1.1/cdn-cgi/trace"),
                probe(&client6, "https://one.one.one.one/cdn-cgi/trace")
            );

            let v4 = v4.filter(|(ip, _)| ip.is_ipv4());
            let v6 = v6.filter(|(ip, _)| ip.is_ipv6());

            let result = match (v4, v6) {
                (Some((ip, country)), v6) =>
                    Some((ip, v6, country)),
                (None, Some((ip, country))) =>
                    Some((ip, None, country)),
                (None, None) => None,
            };
            let fresh = result.is_some();

            if let Some(value) = result {
                last = Some(value);
            }

            let frames = match &last {
                Some((ip, ipv6, country)) => commands(*ip, ipv6.as_ref(), country, fresh),
                None => vec!["PUBLIC CLEAR".into()],
            };

            if tx.borrow().as_ref() != &frames {
                tx.send_replace(Arc::new(frames));
            }
        }
    });

    Ok(rx)
}


pub fn local_command() -> String {
    use serde_json::Value;

    fn ip_json(args: &[&str]) -> Vec<Value> {
        std::process::Command::new("ip")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| serde_json::from_slice(&o.stdout).ok())
            .unwrap_or_default()
    }

    let links: Vec<Value> = ip_json(&["-j", "addr", "show", "up"])
        .into_iter()
        .filter(|l| {
            let name = l["ifname"].as_str().unwrap_or("");

            l["link_type"].as_str() == Some("ether")
                && !["docker", "veth", "br-", "virbr", "tun", "tap",
                     "wg", "tailscale", "podman", "cni", "dummy"]
                    .iter().any(|p| name.starts_with(p))
        })
        .collect();

    let select = |v6: bool| {
        let routes = ip_json(&[
            "-j", if v6 { "-6" } else { "-4" },
            "route", "show", "table", "main", "default",
        ]);

        let mut candidates = Vec::new();

        for link in &links {
            let name = link["ifname"].as_str().unwrap_or("");

            let metric = routes.iter()
                .filter(|r| r["dev"].as_str() == Some(name))
                .map(|r| r["metric"].as_u64().unwrap_or(0))
                .min()
                .unwrap_or(u64::MAX);

            let physical = std::path::Path::new("/sys/class/net")
                .join(name).join("device").exists();

            if let Some(addresses) = link["addr_info"].as_array() {
                for a in addresses {
                    if a["scope"].as_str() != Some("global")
                        || a["tentative"].as_bool() == Some(true)
                        || a["dadfailed"].as_bool() == Some(true)
                        || a["deprecated"].as_bool() == Some(true)
                        || a["preferred_life_time"].as_u64() == Some(0)
                    {
                        continue;
                    }

                    let Some(ip) = a["local"].as_str()
                        .and_then(|s| s.parse::<IpAddr>().ok())
                    else {
                        continue;
                    };

                    if ip.is_ipv6() != v6 {
                        continue;
                    }

                    let priority = match ip {
                        IpAddr::V6(v)
                            if v.segments()[0] & 0xfe00 == 0xfc00 => 0,
                        IpAddr::V6(_) => 1,
                        IpAddr::V4(_) => 0,
                    };

                    candidates.push((
                        metric,
                        !physical,
                        priority,
                        a["temporary"].as_bool() == Some(true),
                        ip,
                    ));
                }
            }
        }

        candidates.into_iter().min()
            .map(|(_, _, _, _, ip)| ip.to_string())
            .unwrap_or_else(|| "-".into())
    };

    format!("PUBLIC LOCAL {} {}", select(false), select(true))
}
