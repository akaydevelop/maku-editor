//! Mod: the "Maku Editor" entry in the Start menu (Windows) or the applications menu (Linux).
//!
//! A portable zip is not an installed app, so remote-access and allow-by-name tools have no
//! display name to allow. `app.addToStartMenu` writes the entry for the running program, and
//! updates it when the folder moved; `app.removeFromStartMenu` removes it. The folder the entry
//! goes in is a parameter of every function here, so tests never touch the real Start menu.

use std::path::{Path, PathBuf};

use filmcraft_ui_egui::start_menu::{Host, Status};

/// The entry's name: the shortcut file `Maku Editor.lnk`.
const NAME: &str = "Maku Editor";

/// The host hooks for the real Start menu of this system, or `None` where there is nothing to do
/// (macOS, the Nightly channel, which has its own identity and launcher).
pub fn host() -> Option<Host> {
    if crate::build_flavor::COMPILED == crate::build_flavor::BuildFlavor::NightlyV1 {
        return None;
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let place = || real_place().ok_or_else(|| "this system has no per-user Start menu folder".to_string());
        #[cfg(target_os = "windows")]
        let (fcproj_status, fcproj_register, fcproj_unregister): (
            Option<Box<dyn Fn() -> Status>>,
            Option<Box<dyn FnMut() -> Result<Status, String>>>,
            Option<Box<dyn FnMut() -> Result<Status, String>>>,
        ) = (
            Some(Box::new(windows_fcproj_status)),
            Some(Box::new(windows_fcproj_register)),
            Some(Box::new(windows_fcproj_unregister)),
        );
        #[cfg(not(target_os = "windows"))]
        let (fcproj_status, fcproj_register, fcproj_unregister) = (None, None, None);
        Some(Host {
            status: Box::new(|| real_place().map_or(Status::Unsupported, |place| status_in(&place))),
            add: Box::new(move || add_in(&place()?)),
            remove: Box::new(move || remove_in(&place()?)),
            offer_on_first_start: !cfg!(debug_assertions),
            fcproj_status,
            fcproj_register,
            fcproj_unregister,
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// Where the entry lives and which program it starts.
#[derive(Clone, Debug)]
pub struct Place {
    /// Windows: the user's `Programs` folder inside the Start menu. Linux: the XDG data folder.
    pub folder: PathBuf,
    pub exe: PathBuf,
    /// Other folders that may already hold an entry for this app (an installer's), which count as added.
    pub elsewhere: Vec<PathBuf>,
}

#[cfg(target_os = "windows")]
fn real_place() -> Option<Place> {
    let exe = std::env::current_exe().ok()?;
    let roaming = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute())?;
    let programs = |base: PathBuf| base.join("Microsoft").join("Windows").join("Start Menu").join("Programs");
    let mut elsewhere = Vec::new();
    if let Some(all) = std::env::var_os("ProgramData").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()) {
        elsewhere.push(programs(all));
    }
    Some(Place { folder: programs(roaming), exe, elsewhere })
}

#[cfg(target_os = "linux")]
fn real_place() -> Option<Place> {
    // an AppImage mounts somewhere new on every start and a Flatpak ships its own entry
    if std::env::var_os("APPIMAGE").is_some() || std::env::var_os("FLATPAK_ID").is_some() {
        return None;
    }
    let folder = crate::dev_icon::user_data_dir().ok()?;
    let elsewhere = crate::dev_icon::search_dirs(&folder).into_iter().skip(1).collect();
    Some(Place { folder, exe: std::env::current_exe().ok()?, elsewhere })
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn real_place() -> Option<Place> {
    None
}

/// The entry's state in `place`.
pub fn status_in(place: &Place) -> Status {
    #[cfg(target_os = "windows")]
    {
        windows_status(place)
    }
    #[cfg(not(target_os = "windows"))]
    {
        desktop_status(place)
    }
}

pub fn add_in(place: &Place) -> Result<Status, String> {
    #[cfg(target_os = "windows")]
    {
        windows_add(place)
    }
    #[cfg(not(target_os = "windows"))]
    {
        desktop_add(place)
    }
}

pub fn remove_in(place: &Place) -> Result<Status, String> {
    #[cfg(target_os = "windows")]
    {
        windows_remove(place)
    }
    #[cfg(not(target_os = "windows"))]
    {
        desktop_remove(place)
    }
}

/// Whether two paths name the same program (Windows paths ignore case and may differ in `\\?\`).
#[cfg(target_os = "windows")]
fn same_program(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| {
        let canonical = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let text = canonical.to_string_lossy().replace('\\', "/");
        let text = text.strip_prefix("//?/").unwrap_or(&text).to_string();
        if cfg!(windows) { text.to_lowercase() } else { text }
    };
    plain(a) == plain(b)
}

// ---------------------------------------------------------------- Windows

#[cfg(target_os = "windows")]
fn lnk_in(place: &Place) -> PathBuf {
    place.folder.join(format!("{NAME}.lnk"))
}

/// The explicit AppUserModelID of the stable build: the app id its window already carries.
#[cfg(target_os = "windows")]
fn app_user_model_id() -> &'static str {
    filmcraft_ui_egui::os_window::APP_ID
}

#[cfg(target_os = "windows")]
fn windows_status(place: &Place) -> Status {
    let lnk = lnk_in(place);
    if lnk.is_file() {
        return match filmcraft_platform::shortcut::target(&lnk) {
            Ok(target) if same_program(&target, &place.exe) => Status::Added,
            _ => Status::Moved,
        };
    }
    // an installer's entry: one level of folders, as `Programs\Maku Editor\Maku Editor.lnk`
    let held_by_another = |folder: &Path| {
        folder.join(format!("{NAME}.lnk")).is_file()
            || std::fs::read_dir(folder).into_iter().flatten().flatten().any(|e| e.path().is_dir() && e.path().join(format!("{NAME}.lnk")).is_file())
    };
    if std::iter::once(&place.folder).chain(place.elsewhere.iter()).any(|f| held_by_another(f)) { Status::Added } else { Status::NotAdded }
}

#[cfg(target_os = "windows")]
fn windows_add(place: &Place) -> Result<Status, String> {
    let dir = place.exe.parent().ok_or_else(|| "the program has no folder".to_string())?;
    let spec = filmcraft_platform::shortcut::Shortcut {
        target: &place.exe,
        working_dir: dir,
        icon: &place.exe,
        app_user_model_id: app_user_model_id(),
        description: NAME,
    };
    filmcraft_platform::shortcut::create(&lnk_in(place), &spec).map_err(|e| format!("could not write the Start menu shortcut: {e}"))?;
    // the running window groups with the shortcut from now on (a window that already exists keeps its old group)
    if let Err(e) = filmcraft_platform::shortcut::set_process_app_user_model_id(app_user_model_id()) {
        log::debug!("process AppUserModelID not set: {e}");
    }
    // Also register/refresh `.fcproj` file association with Maku's dedicated project icon so
    // double-clicking projects and Explorer icons work out of the box.
    if let Err(e) = windows_fcproj_register() {
        log::debug!("could not register .fcproj association: {e}");
    }
    Ok(Status::Added)
}

#[cfg(target_os = "windows")]
const FCPROJ_PROGID: &str = "MakuEditor.Project";
#[cfg(target_os = "windows")]
const FCPROJ_ICO_BYTES: &[u8] = include_bytes!("../../../assets/app-icon/maku-fcproj.ico");

#[cfg(target_os = "windows")]
fn fcproj_icon_path() -> Option<PathBuf> {
    let roaming = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute())?;
    Some(roaming.join("Maku Editor").join("maku-fcproj.ico"))
}

#[cfg(target_os = "windows")]
fn windows_fcproj_status() -> Status {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let Ok(exe) = std::env::current_exe() else { return Status::Unsupported };
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(cmd_key) = hkcu.open_subkey(format!(r"Software\Classes\{FCPROJ_PROGID}\shell\open\command")) else {
        return Status::NotAdded;
    };
    let Ok(cmd): Result<String, _> = cmd_key.get_value("") else { return Status::NotAdded };
    let expected_exe = cmd
        .trim()
        .strip_prefix('"')
        .and_then(|rest| rest.split('"').next())
        .unwrap_or(cmd.trim());
    if same_program(Path::new(expected_exe), &exe) { Status::Added } else { Status::Moved }
}

#[cfg(target_os = "windows")]
fn windows_fcproj_register() -> Result<Status, String> {
    use std::os::windows::process::CommandExt;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let exe = std::env::current_exe().map_err(|e| format!("could not locate maku-editor.exe: {e}"))?;
    let exe_str = exe.to_string_lossy();
    let ico_path = fcproj_icon_path().ok_or_else(|| "could not locate APPDATA folder".to_string())?;
    if let Some(parent) = ico_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not create data folder: {e}"))?;
    }
    std::fs::write(&ico_path, FCPROJ_ICO_BYTES).map_err(|e| format!("could not write .fcproj icon: {e}"))?;
    let ico_ref = format!("\"{}\",0", ico_path.to_string_lossy());
    let open_cmd = format!("\"{exe_str}\" \"%1\"");

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (ext_key, _) = hkcu.create_subkey(r"Software\Classes\.fcproj").map_err(|e| format!("registry error (.fcproj): {e}"))?;
    ext_key.set_value("", &FCPROJ_PROGID).map_err(|e| format!("registry error: {e}"))?;
    let (owp, _) = ext_key.create_subkey("OpenWithProgids").map_err(|e| format!("registry error: {e}"))?;
    owp.set_value(FCPROJ_PROGID, &"").map_err(|e| format!("registry error: {e}"))?;

    let (prog_key, _) = hkcu.create_subkey(format!(r"Software\Classes\{FCPROJ_PROGID}")).map_err(|e| format!("registry error (ProgID): {e}"))?;
    prog_key.set_value("", &"Maku Editor Project").map_err(|e| format!("registry error: {e}"))?;
    let (icon_key, _) = prog_key.create_subkey("DefaultIcon").map_err(|e| format!("registry error: {e}"))?;
    icon_key.set_value("", &ico_ref).map_err(|e| format!("registry error: {e}"))?;
    let (cmd_key, _) = prog_key.create_subkey(r"shell\open\command").map_err(|e| format!("registry error: {e}"))?;
    cmd_key.set_value("", &open_cmd).map_err(|e| format!("registry error: {e}"))?;

    // Register under Applications\maku-editor.exe so Windows "Open with…" lists Maku Editor cleanly.
    if let Some(exe_name) = exe.file_name().and_then(|n| n.to_str()) {
        let app_sub = format!(r"Software\Classes\Applications\{exe_name}");
        if let Ok((app_key, _)) = hkcu.create_subkey(&app_sub) {
            let _ = app_key.set_value("FriendlyAppName", &NAME);
            if let Ok((ai, _)) = app_key.create_subkey("DefaultIcon") {
                let _ = ai.set_value("", &format!("\"{exe_str}\",0"));
            }
            if let Ok((ac, _)) = app_key.create_subkey(r"shell\open\command") {
                let _ = ac.set_value("", &open_cmd);
            }
            if let Ok((st, _)) = app_key.create_subkey("SupportedTypes") {
                let _ = st.set_value(".fcproj", &"");
            }
        }
    }

    // Refresh Windows Explorer's icon/association cache silently.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("ie4uinit.exe").arg("-show").creation_flags(CREATE_NO_WINDOW).spawn();
    Ok(Status::Added)
}

#[cfg(target_os = "windows")]
fn windows_fcproj_unregister() -> Result<Status, String> {
    use std::os::windows::process::CommandExt;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{FCPROJ_PROGID}"));
    if let Ok(ext) = hkcu.open_subkey_with_flags(r"Software\Classes\.fcproj", winreg::enums::KEY_ALL_ACCESS) {
        if ext.get_value::<String, _>("").is_ok_and(|v| v == FCPROJ_PROGID) {
            let _ = ext.delete_value("");
        }
        if let Ok(owp) = ext.open_subkey_with_flags("OpenWithProgids", winreg::enums::KEY_ALL_ACCESS) {
            let _ = owp.delete_value(FCPROJ_PROGID);
        }
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("ie4uinit.exe").arg("-show").creation_flags(CREATE_NO_WINDOW).spawn();
    Ok(Status::NotAdded)
}

#[cfg(target_os = "windows")]
fn windows_remove(place: &Place) -> Result<Status, String> {
    match std::fs::remove_file(lnk_in(place)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("could not remove the Start menu shortcut: {e}")),
    }
    Ok(windows_status(place))
}

/// At start-up: when this program already has its Start menu entry, give the process the entry's
/// AppUserModelID, so the taskbar groups the window with it. Without an entry nothing changes.
pub fn apply_process_identity() {
    #[cfg(target_os = "windows")]
    if crate::build_flavor::COMPILED != crate::build_flavor::BuildFlavor::NightlyV1
        && let Some(place) = real_place()
        && lnk_in(&place).is_file()
        && windows_status(&place) == Status::Added
        && let Err(e) = filmcraft_platform::shortcut::set_process_app_user_model_id(app_user_model_id())
    {
        log::debug!("process AppUserModelID not set: {e}");
    }
}

// ---------------------------------------------------------------- desktop entries (Linux)

/// `maku-editor.desktop`, the user's own entry.
#[cfg(any(target_os = "linux", test))]
const DESKTOP_FILE: &str = "maku-editor.desktop";

#[cfg(any(target_os = "linux", test))]
fn desktop_path(place: &Place) -> PathBuf {
    place.folder.join("applications").join(DESKTOP_FILE)
}

#[cfg(any(target_os = "linux", test))]
fn exec_text(exe: &Path) -> Result<&str, String> {
    let text = exe.to_str().ok_or_else(|| "the program's path is not valid text".to_string())?;
    if text.contains('=') || text.contains('%') || text.chars().any(char::is_control) {
        return Err("the program's path has a character a desktop entry cannot carry (=, % or a control character)".into());
    }
    Ok(text)
}

#[cfg(any(target_os = "linux", test))]
fn desktop_status(place: &Place) -> Status {
    let ours = desktop_path(place);
    if let Ok(body) = std::fs::read_to_string(&ours) {
        return match exec_text(&place.exe) {
            Ok(exe) if crate::dev_icon::desktop_file_exec_is_ours(&body, exe) => Status::Added,
            _ => Status::Moved,
        };
    }
    // a packaged entry in a system folder
    let packaged = |folder: &PathBuf| {
        let apps = folder.join("applications");
        apps.join(DESKTOP_FILE).is_file() || apps.join(format!("{}.desktop", filmcraft_ui_egui::os_window::APP_ID)).is_file()
    };
    if place.elsewhere.iter().any(packaged) { Status::Added } else { Status::NotAdded }
}

#[cfg(any(target_os = "linux", test))]
fn desktop_add(place: &Place) -> Result<Status, String> {
    let exe = exec_text(&place.exe)?;
    let app_id = filmcraft_ui_egui::os_window::APP_ID;
    let io = |e: std::io::Error| e.to_string();
    // the icon, from where the program keeps it: beside it, or the checkout it was built from
    let exe_dir = place.exe.parent().map(Path::to_path_buf).unwrap_or_default();
    for size in crate::dev_icon::ICON_SIZES {
        let rel = Path::new("hicolor").join(format!("{size}x{size}")).join("apps").join(format!("{app_id}.png"));
        let sources = [exe_dir.join("assets").join("app-icon").join(&rel), exe_dir.join("icons").join(&rel), Path::new(crate::dev_icon::ICON_DIR).join(&rel)];
        let Some(source) = sources.iter().find(|s| s.is_file()) else {
            log::warn!("Start menu entry: no {size} px icon found; the entry has none of that size");
            continue;
        };
        let dest = place.folder.join("icons").join(&rel);
        std::fs::create_dir_all(dest.parent().unwrap_or(&place.folder)).map_err(io)?;
        std::fs::copy(source, &dest).map_err(io)?;
    }
    let path = desktop_path(place);
    std::fs::create_dir_all(path.parent().unwrap_or(&place.folder)).map_err(io)?;
    std::fs::write(&path, crate::dev_icon::desktop_file_content(app_id, NAME, exe)).map_err(io)?;
    Ok(Status::Added)
}

#[cfg(any(target_os = "linux", test))]
fn desktop_remove(place: &Place) -> Result<Status, String> {
    match std::fs::remove_file(desktop_path(place)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("could not remove the applications menu entry: {e}")),
    }
    Ok(Status::NotAdded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(dir: &Path, exe: &str) -> Place {
        Place { folder: dir.join("Programs"), exe: dir.join(exe), elsewhere: Vec::new() }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn the_shortcut_is_added_updated_for_a_moved_program_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let first = place(dir.path(), "a.exe");
        std::fs::write(&first.exe, b"x").unwrap();
        assert_eq!(status_in(&first), Status::NotAdded);
        assert_eq!(add_in(&first), Ok(Status::Added));
        assert!(first.folder.join("Maku Editor.lnk").is_file());
        assert_eq!(status_in(&first), Status::Added);
        // the portable folder was moved: the entry points at the old place until it is updated
        let moved = place(dir.path(), "b.exe");
        std::fs::write(&moved.exe, b"x").unwrap();
        assert_eq!(status_in(&moved), Status::Moved);
        assert_eq!(add_in(&moved), Ok(Status::Added));
        assert_eq!(status_in(&moved), Status::Added);
        assert_eq!(remove_in(&moved), Ok(Status::NotAdded));
        assert_eq!(status_in(&moved), Status::NotAdded);
        assert_eq!(remove_in(&moved), Ok(Status::NotAdded), "removing what is not there is fine");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn an_installers_entry_in_a_folder_counts_as_added() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = place(dir.path(), "a.exe");
        let installed = dir.path().join("Machine").join("Maku Editor");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("Maku Editor.lnk"), b"x").unwrap();
        p.elsewhere.push(dir.path().join("Machine"));
        assert_eq!(status_in(&p), Status::Added);
    }

    #[test]
    fn the_desktop_entry_follows_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let first = place(dir.path(), "a");
        assert_eq!(desktop_status(&first), Status::NotAdded);
        assert_eq!(desktop_add(&first), Ok(Status::Added));
        assert_eq!(desktop_status(&first), Status::Added);
        let moved = place(dir.path(), "b");
        assert_eq!(desktop_status(&moved), Status::Moved);
        assert_eq!(desktop_add(&moved), Ok(Status::Added));
        assert_eq!(desktop_status(&moved), Status::Added);
        assert_eq!(desktop_remove(&moved), Ok(Status::NotAdded));
        assert!(!desktop_path(&moved).exists());
    }

    #[test]
    fn a_path_a_desktop_entry_cannot_carry_is_refused_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let bad = place(dir.path(), "a=b");
        assert!(desktop_add(&bad).is_err());
        assert!(!desktop_path(&bad).exists());
    }
}
