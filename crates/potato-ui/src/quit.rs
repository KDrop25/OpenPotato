//! Closing OpenPotato for the installer. The installer runs `OpenPotato.exe --quit <install dir>
//! <report file>` from its own copy: it asks every running OpenPotato to exit through a named event
//! (open to any integrity level, so it also reaches an app that was started as administrator),
//! waits, then ends what is left under the install folder. Anything it cannot end (an elevated
//! process) is written to the report file as "name (PID n)" and the exit code is 2, so the
//! installer can say what is in the way and offer to close it as administrator.
#![cfg(windows)]
use std::{path::Path, time::{Duration, Instant}};
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{CloseHandle, HLOCAL, LocalFree},
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
            },
            Threading::{
                CreateEventW, GetCurrentProcessId, OpenEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent,
                TerminateProcess, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            },
        },
    },
};

const EVENT: &str = "Local\\OpenPotato.QuitRequest";
/// Everyone may signal it; the low integrity label lets a normal-user installer reach an elevated app.
const SDDL: &str = "D:(A;;GA;;;WD)S:(ML;;NW;;;LW)";

/// In the running app: exit when the installer asks. Never fails the app if the event can't be made.
pub fn watch(app: tauri::AppHandle) {
    std::thread::spawn(move || unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(SDDL), SDDL_REVISION_1, &mut sd, None).is_err() {
            return;
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let ev = CreateEventW(Some(&sa), true, false, &HSTRING::from(EVENT));
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if let Ok(ev) = ev {
            WaitForSingleObject(ev, INFINITE);
            app.exit(0);
        }
    });
}

/// (pid, image path) of every OpenPotato.exe except this process.
fn others() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let me = GetCurrentProcessId();
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let name = String::from_utf16_lossy(&e.szExeFile).trim_end_matches('\0').to_lowercase();
            if name == "openpotato.exe" && e.th32ProcessID != me {
                let path = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID)
                    .ok()
                    .and_then(|h| {
                        let mut buf = [0u16; 520];
                        let mut n = buf.len() as u32;
                        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n);
                        let _ = CloseHandle(h);
                        r.ok().map(|_| String::from_utf16_lossy(&buf[..n as usize]))
                    })
                    // Unreadable (a higher-integrity process): count it as ours, it is in the way.
                    .unwrap_or_default();
                out.push((e.th32ProcessID, path));
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn under(dir: &Path, p: &str) -> bool {
    p.is_empty() || Path::new(&p.to_lowercase()).starts_with(dir.to_string_lossy().to_lowercase())
}

fn terminate(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) else { return false };
        let ok = TerminateProcess(h, 0).is_ok();
        let _ = WaitForSingleObject(h, 3000);
        let _ = CloseHandle(h);
        ok
    }
}

fn mine(dir: &Path) -> Vec<(u32, String)> {
    others().into_iter().filter(|(_, p)| under(dir, p)).collect()
}

/// `--quit <install dir> <report file>`. Exit code 0 = nothing of ours is left running.
pub fn cli(args: &[String]) -> i32 {
    let dir = Path::new(args.first().map(String::as_str).unwrap_or(""));
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(EVENT)) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
    // Graceful first (the app saves and exits itself), then end what is left.
    let t = Instant::now();
    while !mine(dir).is_empty() && t.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(200));
    }
    for (pid, _) in mine(dir) {
        terminate(pid);
    }
    std::thread::sleep(Duration::from_millis(300));
    let left = mine(dir);
    if let Some(f) = args.get(1) {
        let text = left.iter().map(|(p, _)| format!("OpenPotato.exe (PID {p})")).collect::<Vec<_>>().join(", ");
        let _ = std::fs::write(f, text);
    }
    if left.is_empty() { 0 } else { 2 }
}
