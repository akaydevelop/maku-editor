//! Mod: Windows shell shortcuts (`.lnk`) with an AppUserModelID, for the Start menu entry.
//!
//! A portable copy of the app is not an installed program, so tools that allow apps by name see
//! nothing to allow. A shortcut named "Maku Editor" in the Start menu gives it a display name; the
//! AppUserModelID stored in it, and set on the running process, makes the taskbar group the
//! window with that shortcut. The work is `IShellLinkW`, `IPersistFile` and `IPropertyStore`.
//! Every function enters COM on the calling thread for its own duration only.

use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SetCurrentProcessExplicitAppUserModelID, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PWSTR};

/// `System.AppUserModel.ID` (`PKEY_AppUserModel_ID`).
const APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 5 };

/// What a shortcut starts.
pub struct Shortcut<'a> {
    pub target: &'a Path,
    pub working_dir: &'a Path,
    /// A file holding the icon (the program itself: its first icon resource).
    pub icon: &'a Path,
    pub app_user_model_id: &'a str,
    pub description: &'a str,
}

fn failed(error: windows::core::Error) -> io::Error {
    io::Error::other(error)
}

/// COM on this thread until dropped. A thread that already runs COM in another apartment keeps it.
struct Com(bool);

impl Com {
    fn enter() -> io::Result<Self> {
        // SAFETY: plain COM initialisation for this thread; balanced by `CoUninitialize` in `drop`
        // when (and only when) this call succeeded.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_ok() {
            Ok(Self(true))
        } else if result == RPC_E_CHANGED_MODE {
            Ok(Self(false))
        } else {
            Err(failed(windows::core::Error::from(result)))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs the successful `CoInitializeEx` in `enter`; every COM object of the
            // function that made this guard is declared after it and so already released.
            unsafe { CoUninitialize() };
        }
    }
}

/// Write (or replace) the shortcut file at `lnk`.
pub fn create(lnk: &Path, shortcut: &Shortcut<'_>) -> io::Result<()> {
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _com = Com::enter()?;
    // SAFETY: `ShellLink` is the shell's link object; the result is typed as `IShellLinkW`.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(failed)?;
    // SAFETY: each call gets a valid `HSTRING` that outlives it; `link` is a live interface.
    unsafe {
        link.SetPath(&HSTRING::from(shortcut.target.as_os_str())).map_err(failed)?;
        link.SetWorkingDirectory(&HSTRING::from(shortcut.working_dir.as_os_str())).map_err(failed)?;
        link.SetIconLocation(&HSTRING::from(shortcut.icon.as_os_str()), 0).map_err(failed)?;
        link.SetDescription(&HSTRING::from(shortcut.description)).map_err(failed)?;
    }
    let store: IPropertyStore = link.cast().map_err(failed)?;
    let id: Vec<u16> = shortcut.app_user_model_id.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = id.len() * std::mem::size_of::<u16>();
    // SAFETY: a COM-owned copy of the NUL-terminated string, as a PROPVARIANT of type VT_LPWSTR
    // must hold; `PropVariantClear` frees it once the store has taken its own copy. The copy is
    // `bytes` long and `id` is `bytes` long, and they do not overlap.
    unsafe {
        let text = CoTaskMemAlloc(bytes).cast::<u16>();
        if text.is_null() {
            return Err(io::Error::from(io::ErrorKind::OutOfMemory));
        }
        std::ptr::copy_nonoverlapping(id.as_ptr(), text, id.len());
        let mut value = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 { pwszVal: PWSTR(text) },
                }),
            },
        };
        let stored = store.SetValue(&APP_USER_MODEL_ID, &value).and_then(|()| store.Commit());
        let _ = PropVariantClear(&mut value);
        stored.map_err(failed)?;
    }
    let file: IPersistFile = link.cast().map_err(failed)?;
    // SAFETY: a valid NUL-terminated path from `HSTRING`; `file` is a live interface.
    unsafe { file.Save(&HSTRING::from(lnk.as_os_str()), true) }.map_err(failed)
}

/// The program a shortcut file starts.
pub fn target(lnk: &Path) -> io::Result<PathBuf> {
    let _com = Com::enter()?;
    // SAFETY: as in `create`.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(failed)?;
    let file: IPersistFile = link.cast().map_err(failed)?;
    // SAFETY: valid `HSTRING` path; live interface.
    unsafe { file.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ) }.map_err(failed)?;
    let mut buffer = [0u16; 1024];
    // SAFETY: `buffer` is writable for its length; the find-data pointer may be null.
    unsafe { link.GetPath(&mut buffer, std::ptr::null_mut(), 0) }.map_err(failed)?;
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

/// Give this process the AppUserModelID, so its windows group with the shortcut that has it.
/// Call before the first window exists.
pub fn set_process_app_user_model_id(id: &str) -> io::Result<()> {
    // SAFETY: a valid `HSTRING`; the call copies it.
    unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(id)) }.map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_points_at_the_program_it_was_made_for() {
        let dir = tempfile::tempdir().unwrap();
        let lnk = dir.path().join("Programs").join("Test App.lnk");
        let exe = dir.path().join("app.exe");
        std::fs::write(&exe, b"x").unwrap();
        let spec = Shortcut { target: &exe, working_dir: dir.path(), icon: &exe, app_user_model_id: "Test.App", description: "Test" };
        create(&lnk, &spec).unwrap();
        assert!(lnk.is_file());
        assert_eq!(target(&lnk).unwrap(), exe);
        // making it again for another location replaces it
        let moved = dir.path().join("elsewhere.exe");
        create(&lnk, &Shortcut { target: &moved, ..spec }).unwrap();
        assert_eq!(target(&lnk).unwrap(), moved);
    }
}
