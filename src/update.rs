// Update check against GitHub's latest release: once when the app starts (a newer release installs itself) and from the tray menu.
// Installing downloads the release's setup, checks it against the SHA-256 GitHub lists for it, and runs it; the setup replaces
// this copy and restarts it, as when it is run by hand.
use crate::{installer, win::*};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO};

const LATEST: &str = "https://api.github.com/repos/christianrayaleria/TaskbarStats/releases/latest";
const ASSET: &str = "TaskbarStats-Setup.exe";

pub struct Release { pub version: String, url: String, sha256: String }

static BUSY: AtomicBool = AtomicBool::new(false);

/// Some(release) if GitHub's latest release is newer than this copy.
pub fn check() -> Result<Option<Release>, String> {
    let json = String::from_utf8_lossy(&get(LATEST)?).into_owned();
    let (tag, url, sha256) = parse(&json).ok_or("GitHub's answer didn't include the setup file and its checksum.")?;
    let version = tag.trim_start_matches('v').to_string();
    Ok((installer::version(&version) > installer::version(env!("CARGO_PKG_VERSION"))).then_some(Release { version, url, sha256 }))
}

/// Downloads, verifies and runs the setup. On success the setup closes this app and starts the new version.
pub fn install(r: &Release) -> Result<(), String> {
    if BUSY.swap(true, Ordering::SeqCst) { return Ok(()); } // already updating
    let result = (|| {
        let data = get(&r.url)?;
        if sha256_hex(&data) != r.sha256 { return Err("The download didn't match GitHub's checksum, so it wasn't run.".to_string()); }
        // the install folder is admin-only, so nothing can swap the file between the check and the run
        let path = installer::update_file();
        std::fs::write(&path, &data).map_err(|e| e.to_string())?;
        if !spawn(&path, "", None, false) { return Err("Couldn't start the setup.".to_string()); }
        Ok(())
    })();
    BUSY.store(false, Ordering::SeqCst);
    result
}

/// Startup check: retries while the network comes up after logon; silent, the caller installs what it finds.
pub fn check_at_startup() -> Option<Release> {
    let _ = std::fs::remove_file(installer::update_file()); // left over from the last update
    for wait in [0, 30, 120] {
        std::thread::sleep(std::time::Duration::from_secs(wait));
        if let Ok(r) = check() { return r; }
    }
    None
}

/// Tray menu "Check for updates": always answers.
pub fn check_by_hand() {
    let mine = env!("CARGO_PKG_VERSION");
    match check() {
        Ok(None) => { message_box(&format!("You have the latest version ({mine})."), MB_OK | MB_ICONINFORMATION); }
        Ok(Some(r)) => {
            if message_box(&format!("TaskbarStats {} is available (you have {mine}).\n\nUpdate now?", r.version), MB_YESNO | MB_ICONQUESTION) == IDYES {
                install_or_report(&r);
            }
        }
        Err(e) => { message_box(&format!("Couldn't check for updates.\n\n{e}"), MB_OK | MB_ICONERROR); }
    }
}

pub fn install_or_report(r: &Release) {
    if let Err(e) = install(r) { message_box(&format!("Update failed.\n\n{e}"), MB_OK | MB_ICONERROR); }
}

/// (tag, setup download URL, lowercase SHA-256) from the releases/latest JSON. GitHub's values for these fields contain no escapes.
pub fn parse(json: &str) -> Option<(String, String, String)> {
    let (tag, _) = field(json, 0, "tag_name")?;
    let mut at = 0;
    let asset = loop {
        let (name, end) = field(json, at, "name")?;
        if name == ASSET { break end; }
        at = end;
    };
    let (sha, _) = field(json, asset, "digest")?;
    let (url, _) = field(json, asset, "browser_download_url")?;
    let sha = sha.strip_prefix("sha256:")?.to_ascii_lowercase();
    (sha.len() == 64 && url.starts_with("https://")).then_some((tag, url, sha))
}

/// The first string value of `key` at or after byte `from`, and the byte just after it.
fn field(json: &str, from: usize, key: &str) -> Option<(String, usize)> {
    let k = format!("\"{key}\"");
    let after_key = from + json.get(from..)?.find(&k)? + k.len();
    let rest = json[after_key..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let start = json.len() - rest.len();
    let len = rest.find('"')?;
    Some((rest[..len].to_string(), start + len + 1))
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut out = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), data.len() as u32, out.as_mut_ptr(), 32); }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

struct Handle(*mut core::ffi::c_void);
impl Drop for Handle { fn drop(&mut self) { if !self.0.is_null() { unsafe { WinHttpCloseHandle(self.0); } } } }

/// HTTPS GET through WinHTTP (system proxy, redirects followed), whole body in memory.
fn get(url: &str) -> Result<Vec<u8>, String> {
    let fail = |what: &str| format!("{what} failed (error {}). Check your internet connection.", unsafe { windows_sys::Win32::Foundation::GetLastError() });
    unsafe {
        let wurl = w(url);
        let (mut host, mut path, mut extra) = (vec![0u16; 256], vec![0u16; 4096], vec![0u16; 4096]);
        let mut uc: URL_COMPONENTS = std::mem::zeroed();
        uc.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
        uc.lpszHostName = host.as_mut_ptr(); uc.dwHostNameLength = host.len() as u32;
        uc.lpszUrlPath = path.as_mut_ptr(); uc.dwUrlPathLength = path.len() as u32;
        uc.lpszExtraInfo = extra.as_mut_ptr(); uc.dwExtraInfoLength = extra.len() as u32;
        if WinHttpCrackUrl(wurl.as_ptr(), 0, 0, &mut uc) == 0 || uc.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS { return Err("Bad update address.".into()); }
        let object = w(&(from_w(&path) + &from_w(&extra)));

        let session = Handle(WinHttpOpen(w(&format!("TaskbarStats/{}", env!("CARGO_PKG_VERSION"))).as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0));
        if session.0.is_null() { return Err(fail("Opening the connection")); }
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let conn = Handle(WinHttpConnect(session.0, host.as_ptr(), uc.nPort, 0));
        if conn.0.is_null() { return Err(fail("Connecting to GitHub")); }
        let req = Handle(WinHttpOpenRequest(conn.0, w("GET").as_ptr(), object.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE));
        if req.0.is_null() { return Err(fail("Opening the request")); }
        let headers = w("Accept: application/vnd.github+json\r\n");
        if WinHttpSendRequest(req.0, headers.as_ptr(), u32::MAX, null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(req.0, null_mut()) == 0 {
            return Err(fail("Reaching GitHub"));
        }
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), &mut status as *mut u32 as *mut _, &mut size, null_mut());
        if status != 200 { return Err(format!("GitHub answered with status {status}.")); }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n) == 0 { return Err(fail("Downloading")); }
            if n == 0 { break; }
            body.extend_from_slice(&buf[..n as usize]);
        }
        Ok(body)
    }
}
