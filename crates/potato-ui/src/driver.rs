//! The OpenPotato cable driver. It is test-signed, so Windows loads it only in test-signing
//! mode. Its package ships in the app's `driver` resource folder; the status is readable
//! without admin, installing and removing run in the elevated cable helper (`cables::cli`).
use serde::Serialize;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};
use windows::{
    core::{w, PCWSTR},
    Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ},
};

pub const INF: &str = "SimpleAudioSample.inf";
pub const TEST_MODE_OFF: &str = "Windows can't load the OpenPotato cable driver: test mode is off";
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize)]
pub struct Status {
    /// The package is in the Windows driver store.
    pub installed: bool,
    /// Windows booted in test-signing mode (needed to load the driver).
    pub test_mode: bool,
    /// None: no UEFI Secure Boot on this PC (legacy BIOS).
    pub secure_boot: Option<bool>,
    /// The installer shipped the driver next to the app.
    pub bundled: bool,
}

pub fn status(resources: &Path) -> Status {
    Status {
        installed: installed(),
        test_mode: test_mode(),
        secure_boot: reg_dword(
            w!(r"SYSTEM\CurrentControlSet\Control\SecureBoot\State"),
            w!("UEFISecureBootEnabled"),
        )
        .map(|v| v != 0),
        bundled: bundled(resources).is_some(),
    }
}

/// The shipped INF in a resource folder (Tauri resolves it; on Windows it is the exe's folder).
pub fn bundled(resources: &Path) -> Option<PathBuf> {
    Some(resources.join("driver").join(INF)).filter(|p| p.is_file())
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

pub fn installed() -> bool {
    !published().is_empty()
}

/// Test signing as Windows booted with it (a `bcdedit` change counts after a restart).
pub fn test_mode() -> bool {
    reg_sz(
        w!(r"SYSTEM\CurrentControlSet\Control"),
        w!("SystemStartOptions"),
    )
    .is_some_and(|s| has_testsigning(&s))
}

fn has_testsigning(opts: &str) -> bool {
    opts.split_whitespace()
        .any(|o| o.eq_ignore_ascii_case("TESTSIGNING"))
}

fn reg_sz(key: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    r.is_ok().then(|| {
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..n])
    })
}

fn reg_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut v = 0u32;
    let mut len = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut len),
        )
    };
    r.is_ok().then_some(v)
}

fn windir() -> PathBuf {
    std::env::var_os("windir").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

/// Driver-store copies of the cable driver: the published `%windir%\INF\oemN.inf` files that
/// name its hardware id. Readable without admin and the same in every Windows language.
fn published() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(windir().join("INF")) else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|f| {
            let name = f.file_name().to_string_lossy().to_lowercase();
            (name.starts_with("oem")
                && name.ends_with(".inf")
                && std::fs::read(f.path()).is_ok_and(|b| names_cable(&b)))
            .then_some(name)
        })
        .collect()
}

/// Whether an INF (UTF-16 with a byte-order mark, or 8-bit) names the cable hardware id.
fn names_cable(inf: &[u8]) -> bool {
    let text = match inf {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(
            &rest
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect::<Vec<_>>(),
        ),
        _ => String::from_utf8_lossy(inf).into_owned(),
    };
    text.to_lowercase()
        .contains(&crate::cables::HWID.to_lowercase())
}

fn pnputil(args: &[&str]) -> Result<(i32, String), String> {
    let o = Command::new(windir().join("System32").join("pnputil.exe"))
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| format!("could not run pnputil: {e}"))?;
    let text = String::from_utf8_lossy(&o.stdout);
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    Ok((
        o.status.code().unwrap_or(-1),
        tail[tail.len().saturating_sub(3)..].join(" "),
    ))
}

/// (Elevated) add the driver package to the driver store. No certificate is trusted: Windows
/// asks the user whether to install driver software from this publisher.
pub fn install(inf: &str) -> Result<(), String> {
    if !test_mode() {
        return Err(format!("{TEST_MODE_OFF}, so it was not installed"));
    }
    let (code, out) = pnputil(&["/add-driver", inf, "/install"])?;
    // 3010: installed, restart needed. Other codes still count if the package landed.
    if matches!(code, 0 | 3010) || installed() {
        Ok(())
    } else {
        Err(format!(
            "the OpenPotato cable driver was not installed (pnputil exit code {code}: {out})"
        ))
    }
}

/// (Elevated) remove every OpenPotato driver package from the driver store.
pub fn remove() -> Result<(), String> {
    let failed: Vec<String> = published()
        .into_iter()
        .filter_map(
            |inf| match pnputil(&["/delete-driver", &inf, "/uninstall", "/force"]) {
                Ok((0 | 3010, _)) => None,
                Ok((code, out)) => Some(format!("{inf}: exit code {code}: {out}")),
                Err(m) => Some(m),
            },
        )
        .collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the OpenPotato cable driver was not fully removed ({})",
            failed.join("; ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert!(has_testsigning("TESTSIGNING  NOEXECUTE=OPTIN  NOVGA"));
        assert!(has_testsigning(" NOEXECUTE=OPTIN testsigning"));
        assert!(!has_testsigning("NOEXECUTE=OPTIN  NOVGA"));
        assert!(!has_testsigning("NOTESTSIGNING=1"));
        let line = r"%Desc%=SA, ROOT\OpenPotatoCable";
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(line.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert!(names_cable(&utf16));
        assert!(names_cable(line.to_lowercase().as_bytes()));
        assert!(!names_cable(br"%Desc%=SA, ROOT\SimpleAudioSample"));
    }

    /// Read-only on the live system.
    #[test]
    fn reads_status() {
        let s = status(&exe_dir());
        eprintln!(
            "installed {} test mode {} secure boot {:?}",
            s.installed, s.test_mode, s.secure_boot
        );
    }
}
