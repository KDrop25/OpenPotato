//! Windows Firewall: let OpenPotato receive network audio, discovery and the phone remote.
//! One program rule (inbound, Private + Domain networks) for this exe. Adding it needs admin,
//! so `allow` raises a single UAC prompt; reading the state does not.
use serde::Serialize;
use std::{os::windows::process::CommandExt, process::Command};

const RULE: &str = "OpenPotato";
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    /// An enabled allow rule for this program exists.
    pub allowed: bool,
    /// The active network is marked Public: Windows then ignores Private-network rules
    /// (switch it to Private in Settings > Network > properties).
    pub network_public: bool,
}

fn run(exe: &str, args: &[&str]) -> String {
    Command::new(exe)
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

pub fn status() -> Status {
    let rules = run(
        "netsh",
        &[
            "advfirewall",
            "firewall",
            "show",
            "rule",
            "name=all",
            "dir=in",
            "verbose",
        ],
    );
    let profile = run(
        "powershell",
        &[
            "-NoProfile",
            "-Command",
            "(Get-NetConnectionProfile | Select-Object -Expand NetworkCategory) -join ','",
        ],
    );
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    Status {
        allowed: allows(&rules, &exe),
        network_public: profile.contains("Public"),
    }
}

/// Some enabled inbound Allow rule names this exact program, and no Block rule does.
fn allows(rules: &str, exe: &str) -> bool {
    let mut allow = false;
    for block in rules.split("Rule Name:") {
        let field = |key: &str| {
            block.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim().eq_ignore_ascii_case(key)).then(|| v.trim().to_lowercase())
            })
        };
        if field("Program").as_deref() != Some(exe) || field("Enabled").as_deref() != Some("yes") {
            continue;
        }
        match field("Action").as_deref() {
            Some("block") => return false,
            Some("allow") => allow = true,
            _ => {}
        }
    }
    allow
}

/// netsh arguments: clear every rule for this exe (including the Block rules Windows adds when
/// its own prompt was cancelled, which would override an allow), then add ours.
fn commands(exe: &str, public: bool) -> String {
    let profiles = if public { "any" } else { "private,domain" };
    format!(
        "netsh advfirewall firewall delete rule name=all program=\"{exe}\" & \
         netsh advfirewall firewall delete rule name={RULE} & \
         netsh advfirewall firewall add rule name={RULE} dir=in action=allow program=\"{exe}\" enable=yes profile={profiles}"
    )
}

/// `public`: also allow on networks marked Public (only when the user ticks it).
pub fn allow(public: bool) -> Result<Status, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy();
    if exe.contains('"') || exe.contains('\'') {
        return Err("unexpected characters in the program path".into());
    }
    // Start-Process -Verb RunAs shows the UAC prompt; -Wait so the status below is fresh.
    let ps = format!(
        "Start-Process cmd -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '/c {}'",
        commands(&exe, public)
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps])
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Windows did not allow the change (the admin prompt was declined)".into());
    }
    let s = status();
    if !s.allowed {
        return Err("the firewall rule was not added".into());
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_clear_old_rules_then_add_one() {
        let c = commands(r"C:\Program Files\OpenPotato\OpenPotato.exe", false);
        assert!(c.starts_with(r#"netsh advfirewall firewall delete rule name=all program="C:\Program Files\OpenPotato\OpenPotato.exe""#));
        assert!(c.ends_with("action=allow program=\"C:\\Program Files\\OpenPotato\\OpenPotato.exe\" enable=yes profile=private,domain"));
    }

    #[test]
    fn rule_matching_is_per_program_and_block_wins() {
        let row = |prog: &str, action: &str| {
            format!(
                "Rule Name:                            OpenPotato
Enabled:                              Yes
Program:                              {prog}
Action:                               {action}

"
            )
        };
        let exe = r"c:\app\openpotato.exe";
        assert!(allows(&row(r"C:\App\OpenPotato.exe", "Allow"), exe));
        assert!(!allows(&row(r"C:\Other\OpenPotato.exe", "Allow"), exe));
        let both = row(r"C:\App\OpenPotato.exe", "Allow") + &row(r"C:\App\OpenPotato.exe", "Block");
        assert!(!allows(&both, exe));
        assert!(commands("x", true).ends_with("profile=any"));
    }

    #[test]
    fn status_reads_without_admin() {
        let s = status();
        eprintln!("{s:?}");
    }
}
