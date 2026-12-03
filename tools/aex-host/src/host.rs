//! The host side of the After Effects effect API, as Premiere presents it to AE-format plug-ins:
//! `PF_InData` with the interact and utility callbacks, the PICA basic suite, memory handles and
//! the command entry point. Callbacks and suites not implemented yet are logged by name or slot so
//! each plug-in tells us what it needs.

use std::alloc::{Layout, alloc_zeroed, dealloc, realloc};
use std::ffi::{CStr, c_char, c_void};
use std::mem::{offset_of, size_of, zeroed};
use std::path::Path;
use std::sync::Mutex;

use after_effects_sys as ae;

use crate::pipl::{self, Pipl};

/// What the plug-in asked of the host, in order.
pub static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn log(line: String) {
    println!("{line}");
    if let Ok(mut l) = LOG.lock() {
        l.push(line);
    }
}

/// A host callback the plug-in called that is not implemented: slot `i` of the utility table
/// (`i` < 200) or of the interact table (200 + slot).
pub(crate) fn stub_hit(i: usize) -> i32 {
    let name = if i >= 200 { format!("inter[{}]", i - 200) } else { util_name(i).map_or(format!("utils[{i}]"), str::to_string) };
    log(format!("UNIMPLEMENTED {name}"));
    ae::PF_Err_INTERNAL_STRUCT_DAMAGED as i32
}

macro_rules! util_fields {
    ($($f:ident),* $(,)?) => {
        fn util_name(slot: usize) -> Option<&'static str> {
            $( if offset_of!(ae::_PF_UtilCallbacks, $f) / 8 == slot { return Some(stringify!($f)); } )*
            None
        }
    };
}
util_fields!(
    begin_sampling, subpixel_sample, area_sample, end_sampling, composite_rect, blend, convolve, copy, fill, gaussian_kernel,
    iterate, premultiply, premultiply_color, new_world, dispose_world, iterate_origin, iterate_lut, transfer_rect,
    transform_world, host_new_handle, host_lock_handle, host_unlock_handle, host_dispose_handle, get_callback_addr, app,
    get_platform_data, host_get_handle_size, iterate_origin_non_clip_src, iterate_generic, host_resize_handle,
    subpixel_sample16, area_sample16, fill16, premultiply_color16, iterate16, iterate_origin16,
    iterate_origin_non_clip_src16, get_pixel_data8, get_pixel_data16,
);

// ---- memory handles (PF_Handle = pointer to a master pointer to the block) ----

const HEADER: usize = 16;

fn block_layout(size: usize) -> Layout {
    Layout::from_size_align(HEADER + size.max(1), 16).unwrap_or(Layout::new::<[u8; 16]>())
}

pub unsafe extern "C" fn new_handle(size: u64) -> ae::PF_Handle {
    unsafe {
        let size = size as usize;
        let base = alloc_zeroed(block_layout(size));
        if base.is_null() {
            return std::ptr::null_mut();
        }
        (base as *mut usize).write(size);
        let master = Box::into_raw(Box::new(base.add(HEADER) as *mut c_void));
        master
    }
}

pub unsafe extern "C" fn lock_handle(h: ae::PF_Handle) -> *mut c_void {
    if h.is_null() { std::ptr::null_mut() } else { unsafe { *h } }
}

pub unsafe extern "C" fn unlock_handle(_h: ae::PF_Handle) {}

pub unsafe extern "C" fn handle_size(h: ae::PF_Handle) -> u64 {
    if h.is_null() || unsafe { (*h).is_null() } {
        return 0;
    }
    unsafe { ((*h as *mut u8).sub(HEADER) as *const usize).read() as u64 }
}

pub unsafe extern "C" fn dispose_handle(h: ae::PF_Handle) {
    if h.is_null() {
        return;
    }
    unsafe {
        let data = *h as *mut u8;
        if !data.is_null() {
            let base = data.sub(HEADER);
            dealloc(base, block_layout((base as *const usize).read()));
        }
        drop(Box::from_raw(h));
    }
}

pub unsafe extern "C" fn resize_handle(size: u64, h: *mut ae::PF_Handle) -> ae::PF_Err {
    unsafe {
        if h.is_null() || (*h).is_null() {
            return ae::PF_Err_BAD_CALLBACK_PARAM as ae::PF_Err;
        }
        let master = *h;
        let base = (*master as *mut u8).sub(HEADER);
        let old = (base as *const usize).read();
        let grown = realloc(base, block_layout(old), block_layout(size as usize).size());
        if grown.is_null() {
            return ae::PF_Err_OUT_OF_MEMORY as ae::PF_Err;
        }
        if size as usize > old {
            grown.add(HEADER + old).write_bytes(0, size as usize - old);
        }
        (grown as *mut usize).write(size as usize);
        *master = grown.add(HEADER) as *mut c_void;
        0
    }
}

// ---- PICA basic suite ----

fn four_cc_error(code: &[u8; 4]) -> i32 {
    i32::from_be_bytes(*code)
}

unsafe extern "C" fn acquire_suite(name: *const c_char, version: i32, suite: *mut *const c_void) -> i32 {
    let name = if name.is_null() { String::new() } else { unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned() };
    match crate::suites::find(&name, version) {
        Some(table) => {
            log(format!("SUITE {name} v{version} provided"));
            unsafe { *suite = table };
            0
        }
        None => {
            log(format!("SUITE {name} v{version} missing"));
            unsafe { *suite = std::ptr::null() };
            four_cc_error(b"S!Fd")
        }
    }
}

unsafe extern "C" fn release_suite(_name: *const c_char, _version: i32) -> i32 {
    0
}

unsafe extern "C" fn is_equal(a: *const c_char, b: *const c_char) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    i32::from(unsafe { CStr::from_ptr(a) == CStr::from_ptr(b) })
}

unsafe extern "C" fn allocate_block(size: usize, block: *mut *mut c_void) -> i32 {
    let h = unsafe { new_handle(size as u64) };
    if h.is_null() {
        return four_cc_error(b"!MEM");
    }
    // The block is the handle's data; its master pointer stays allocated until FreeBlock.
    unsafe { *block = *h };
    0
}

unsafe extern "C" fn free_block(block: *mut c_void) -> i32 {
    if !block.is_null() {
        unsafe {
            let base = (block as *mut u8).sub(HEADER);
            dealloc(base, block_layout((base as *const usize).read()));
        }
    }
    0
}

unsafe extern "C" fn reallocate_block(block: *mut c_void, size: usize, out: *mut *mut c_void) -> i32 {
    unsafe {
        if block.is_null() {
            return allocate_block(size, out);
        }
        let base = (block as *mut u8).sub(HEADER);
        let old = (base as *const usize).read();
        let grown = realloc(base, block_layout(old), block_layout(size).size());
        if grown.is_null() {
            return four_cc_error(b"!MEM");
        }
        (grown as *mut usize).write(size);
        *out = grown.add(HEADER) as *mut c_void;
        0
    }
}

unsafe extern "C" fn undefined() -> i32 {
    0
}

// ---- interact callbacks ----

/// Parameters the plug-in declared in PARAMS_SETUP.
pub static PARAMS: Mutex<Vec<(String, i32)>> = Mutex::new(Vec::new());

unsafe extern "C" fn add_param(_effect: ae::PF_ProgPtr, _index: ae::PF_ParamIndex, def: ae::PF_ParamDefPtr) -> ae::PF_Err {
    if def.is_null() {
        return ae::PF_Err_BAD_CALLBACK_PARAM as ae::PF_Err;
    }
    let d = unsafe { &*def };
    let raw: Vec<u8> = d.name_do_not_use_directly.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    let name = String::from_utf8_lossy(&raw).into_owned();
    log(format!("PARAM {} type={}", name, d.param_type));
    if let Ok(mut p) = PARAMS.lock() {
        p.push((name, d.param_type));
    }
    0
}

/// The loaded plug-in's module and path, for `get_platform_data` (one plug-in per process).
static CURRENT: Mutex<Option<(usize, Vec<u16>)>> = Mutex::new(None);

unsafe extern "C" fn register_ui(_effect: ae::PF_ProgPtr, _info: *mut ae::PF_CustomUIInfo) -> ae::PF_Err {
    log("REGISTER_UI".into());
    0
}

unsafe extern "C" fn get_platform_data(_effect: ae::PF_ProgPtr, which: ae::PF_PlatDataID, data: *mut c_void) -> ae::PF_Err {
    if data.is_null() {
        return ae::PF_Err_BAD_CALLBACK_PARAM as ae::PF_Err;
    }
    let current = CURRENT.lock().ok().and_then(|c| c.clone());
    let write_path = |path: &[u16]| unsafe {
        let out = data as *mut u16;
        let n = path.len().min(259);
        std::ptr::copy_nonoverlapping(path.as_ptr(), out, n);
        out.add(n).write(0);
    };
    match which {
        ae::PF_PlatData_MAIN_WND => unsafe { (data as *mut usize).write(0) },
        ae::PF_PlatData_RES_DLLINSTANCE => unsafe { (data as *mut usize).write(current.as_ref().map_or(0, |c| c.0)) },
        ae::PF_PlatData_RES_FILE_PATH_W => write_path(current.as_ref().map_or(&[][..], |c| &c.1[..c.1.len().saturating_sub(1)])),
        ae::PF_PlatData_EXE_FILE_PATH_W => {
            let exe: Vec<u16> = std::env::current_exe().map(|p| p.to_string_lossy().encode_utf16().collect()).unwrap_or_default();
            write_path(&exe)
        }
        other => {
            log(format!("UNIMPLEMENTED get_platform_data({other})"));
            return ae::PF_Err_BAD_CALLBACK_PARAM as ae::PF_Err;
        }
    }
    0
}

/// Extra folders for the libraries plug-ins ship outside their own folder (Sapphire's `lib64`):
/// every folder in `AEX_DLL_DIRS` (separated by `;`) and, recursively, its subfolders.
fn add_dll_dirs() {
    use windows_sys::Win32::System::LibraryLoader::{AddDllDirectory, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_USER_DIRS, SetDefaultDllDirectories};
    let Ok(list) = std::env::var("AEX_DLL_DIRS") else { return };
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS | LOAD_LIBRARY_SEARCH_USER_DIRS) };
    let mut stack: Vec<std::path::PathBuf> = list.split(';').filter(|d| !d.is_empty()).map(Into::into).collect();
    while let Some(dir) = stack.pop() {
        let w = wide(&dir.to_string_lossy());
        unsafe { AddDllDirectory(w.as_ptr()) };
        if let Ok(entries) = std::fs::read_dir(&dir) {
            stack.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
    }
}

/// Host identity a plug-in sees in `appl_id`: Premiere (`PrMr`) or After Effects (`FXTC`).
#[derive(Clone, Copy, Debug)]
pub enum HostApp {
    Premiere,
    AfterEffects,
}

impl HostApp {
    fn id(self) -> i32 {
        i32::from_be_bytes(*match self {
            HostApp::Premiere => b"PrMr",
            HostApp::AfterEffects => b"FXTC",
        })
    }
}

type EntryFn = unsafe extern "C" fn(
    cmd: ae::PF_Cmd,
    in_data: *mut ae::PF_InData,
    out_data: *mut ae::PF_OutData,
    params: *mut *mut ae::PF_ParamDef,
    output: *mut ae::PF_LayerDef,
    extra: *mut c_void,
) -> ae::PF_Err;

/// A loaded `.aex` and the host state it runs in.
pub struct Plugin {
    _module: windows_sys::Win32::Foundation::HMODULE,
    pub pipl: Pipl,
    entry: EntryFn,
    pub in_data: Box<ae::PF_InData>,
    pub out_data: Box<ae::PF_OutData>,
    _utils: Box<[usize]>,
    _basic: Box<ae::SPBasicSuite>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_pipl(module: windows_sys::Win32::Foundation::HMODULE) -> Option<Pipl> {
    use windows_sys::Win32::System::LibraryLoader::{FindResourceW, LoadResource, LockResource, SizeofResource};
    let kind = wide("PiPL");
    for id in (16000u16..16010).chain(1..20) {
        unsafe {
            let res = FindResourceW(module, id as usize as *const u16, kind.as_ptr());
            if res.is_null() {
                continue;
            }
            let data = LoadResource(module, res);
            let size = SizeofResource(module, res) as usize;
            let ptr = LockResource(data) as *const u8;
            if ptr.is_null() || size == 0 {
                continue;
            }
            return pipl::parse(std::slice::from_raw_parts(ptr, size));
        }
    }
    None
}

impl Plugin {
    /// Loads `path` (its folder joins the DLL search path, for the libraries it ships with).
    pub fn load(path: &Path, host: HostApp) -> Result<Plugin, String> {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
        add_dll_dirs();
        let w = wide(&path.to_string_lossy());
        let flags = if std::env::var_os("AEX_DLL_DIRS").is_some() {
            windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_DEFAULT_DIRS
        } else {
            LOAD_WITH_ALTERED_SEARCH_PATH
        };
        let module = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), flags) };
        if module.is_null() {
            return Err(format!("LoadLibrary failed ({})", std::io::Error::last_os_error()));
        }
        let pipl = read_pipl(module).unwrap_or_default();
        if let Ok(mut c) = CURRENT.lock() {
            *c = Some((module as usize, w.clone()));
        }
        let mut names: Vec<String> = pipl.entry_point.iter().cloned().collect();
        names.extend(["EffectMain", "EntryPointFunc", "PluginMain", "xEffectMain"].map(String::from));
        let entry = names.iter().find_map(|n| {
            let c = std::ffi::CString::new(n.as_str()).ok()?;
            unsafe { GetProcAddress(module, c.as_ptr() as *const u8) }
        });
        let Some(entry) = entry else { return Err(format!("no entry point (PiPL says {:?})", pipl.entry_point)) };
        let entry: EntryFn = unsafe { std::mem::transmute(entry) };

        // Utility callbacks: every slot a logging stub, then the ones implemented.
        let slots = size_of::<ae::_PF_UtilCallbacks>() / 8;
        assert!(slots < 200, "utility table larger than the stub range");
        let mut utils: Box<[usize]> = crate::stubs::STUBS[..slots].iter().map(|f| *f as usize).collect();
        let set = |utils: &mut [usize], offset: usize, f: usize| utils[offset / 8] = f;
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, host_new_handle), new_handle as *const () as usize);
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, host_lock_handle), lock_handle as *const () as usize);
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, host_unlock_handle), unlock_handle as *const () as usize);
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, host_dispose_handle), dispose_handle as *const () as usize);
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, host_get_handle_size), handle_size as *const () as usize);
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, host_resize_handle), resize_handle as *const () as usize);
        crate::ansi::install(&mut utils);
        set(&mut utils, offset_of!(ae::_PF_UtilCallbacks, get_platform_data), get_platform_data as *const () as usize);

        let basic = Box::new(ae::SPBasicSuite {
            AcquireSuite: Some(acquire_suite),
            ReleaseSuite: Some(release_suite),
            IsEqual: Some(is_equal),
            AllocateBlock: Some(allocate_block),
            FreeBlock: Some(free_block),
            ReallocateBlock: Some(reallocate_block),
            Undefined: Some(undefined),
        });

        let mut in_data: Box<ae::PF_InData> = Box::new(unsafe { zeroed() });
        // Interact callbacks: logging stubs at 200+, add_param implemented.
        {
            let inter = &mut in_data.inter as *mut ae::PF_InteractCallbacks as *mut usize;
            for i in 0..size_of::<ae::PF_InteractCallbacks>() / 8 {
                unsafe { inter.add(i).write(crate::stubs::STUBS[200 + i.min(55)] as usize) };
            }
        }
        in_data.inter.add_param = Some(add_param);
        in_data.inter.register_ui = Some(register_ui);
        in_data.utils = utils.as_mut_ptr() as *mut ae::_PF_UtilCallbacks;
        in_data.effect_ref = 0x1000 as ae::PF_ProgPtr;
        in_data.version = ae::PF_SpecVersion { major: ae::PF_PLUG_IN_VERSION as i16, minor: ae::PF_PLUG_IN_SUBVERS as i16 };
        in_data.appl_id = host.id();
        in_data.what_cpu = 0;
        in_data.time_scale = 30000;
        in_data.time_step = 1001;
        in_data.local_time_step = 1001;
        in_data.total_time = 1001 * 300;
        in_data.width = 1920;
        in_data.height = 1080;
        in_data.extent_hint = ae::PF_Rect { left: 0, top: 0, right: 1920, bottom: 1080 };
        in_data.downsample_x = ae::PF_RationalScale { num: 1, den: 1 };
        in_data.downsample_y = ae::PF_RationalScale { num: 1, den: 1 };
        in_data.pixel_aspect_ratio = ae::PF_RationalScale { num: 1, den: 1 };
        in_data.shutter_angle = 180 << 16;
        in_data.pica_basicP = &*basic as *const ae::SPBasicSuite as *mut ae::SPBasicSuite;

        Ok(Plugin {
            _module: module,
            pipl,
            entry,
            in_data,
            out_data: Box::new(unsafe { zeroed() }),
            _utils: utils,
            _basic: basic,
        })
    }

    /// Sends `cmd` with no parameters or output world (setup commands).
    pub fn command(&mut self, cmd: ae::PF_Cmd) -> ae::PF_Err {
        unsafe {
            (self.entry)(
                cmd,
                &mut *self.in_data,
                &mut *self.out_data,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        }
    }
}
