// SPDX-License-Identifier: GPL-2.0-or-later
//! Archer A8 router core. One binary, several small programs, chosen by name or first argument.
#![deny(unsafe_code)] // allowed only in sys.rs and tls.rs
mod conf;
mod core;
mod dns;
mod flash;
#[cfg(test)]
mod fuzz;
mod image;
mod init;
mod json;
mod net;
mod nft;
mod nl;
mod radio;
mod svc;
mod sys;
mod tls;
mod usteer;
mod web;
mod wg;

/// Messages go to stderr, which the core process collects into its log.
/// One line, one write: the log pipe is shared by several programs.
pub fn log(s: &str) {
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{s}\n").as_bytes());
}

/// Hooks started by udhcpc, odhcp6c and pppd: pass selected variables on to the core as plain text.
fn hook(kind: &str, args: &[String], vars: &[&str]) -> std::io::Result<()> {
    let mut m = format!(
        "{kind} {}\n",
        args.iter()
            .map(|a| a.replace(|c: char| c.is_control() || c == ' ', "_"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    for v in vars {
        if let Ok(x) = std::env::var(v)
            && !x.contains(|c: char| c.is_control())
        {
            m += &format!("{v}={x}\n")
        }
    }
    web::hook("ev", &m)
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = a.first().map_or("", |s| s.rsplit('/').next().unwrap_or(s));
    let rest = a.get(1..).unwrap_or(&[]);
    let r = match me {
        "init" => init::main(),
        "a8-dhcp4" => hook(
            "dhcp4",
            rest,
            &[
                "interface",
                "ip",
                "mask",
                "router",
                "dns",
                "ntpsrv",
                "mtu",
                "lease",
            ],
        ),
        "a8-dhcp6" => hook(
            "dhcp6",
            rest,
            &[
                "ADDRESSES",
                "PREFIXES",
                "RDNSS",
                "RA_ADDRESSES",
                "RA_ROUTES",
                "RA_DNS",
                "SNTP_IP",
            ],
        ),
        "a8-ppp-up" | "a8-ppp-down" | "a8-ppp-up6" => {
            hook(me.trim_start_matches("a8-"), rest, &["DNS1", "DNS2"])
        }
        _ => match (
            rest.first().map(String::as_str),
            rest.get(1..).unwrap_or(&[]),
        ) {
            (Some("core"), _) => core::main(),
            (Some("web"), a) => web::main(a),
            (Some("dns"), _) => dns::main(),
            (Some("blockget"), a) => dns::blockget(a),
            (Some("ddnsget"), a) => dns::ddnsget(a),
            (Some("radio"), [c]) => radio::main(c),
            (Some("channel"), a @ [_, _, _, _]) => radio::channel(a),
            (Some("resolve"), [h, s]) => dns::resolve(h, s),
            (Some("lookup"), [n, s]) => dns::lookup(n, s),
            (Some("update"), [n, a @ ..]) => {
                web::update(n, a.first().is_some_and(|x| x == "unsigned"))
            }
            (Some(c), a) if c.starts_with('-') || c.is_empty() || a.len() > 1 => {
                usage();
                Ok(())
            }
            (Some(c), a) => web::ask(
                "/run/ctl/ctl",
                c,
                "",
                "console",
                a.first().map_or("{}", String::as_str),
                false,
            )
            .map(|(n, _, b, _)| {
                let _ = std::io::Write::write_all(
                    &mut std::io::stdout(),
                    format!("{n} {b}\n").as_bytes(),
                );
            }),
            _ => {
                usage();
                Ok(())
            }
        },
    };
    if let Err(e) = r {
        eprintln!("{me}: {e}");
        std::process::exit(1)
    }
}
fn usage() {
    println!(
        "a8 status | devices | log | config | set '{{\"key\":\"value\"}}' | factory | reboot | update SIZE [unsigned] < file   (as root on the router)"
    )
}
