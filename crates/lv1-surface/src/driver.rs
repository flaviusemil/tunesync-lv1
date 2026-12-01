//! A surface driver in Rust: implement [`SurfaceDriver`], then
//! `lv1_surface::export_surface_driver!(MyDriver);` in the cdylib generates the 18 C
//! exports LV1 resolves by name in every `Modules\*Control.dll` (`Modules/*Control.bundle`
//! on macOS).
//!
//! Every export returns at once and never lets a panic cross into LV1. LV1 calls them on
//! its own threads, the UI thread among them, so a driver must not wait on anything in
//! them: start its own threads in `create`, post to them from `show_config_window`. The
//! broadcasts LV1 sends every surface (controls, params, assignments, messages) are
//! ignored, except the two LV1 waits on: the surface data it broadcasts at every show
//! load, and the mixer-start message. Those are answered from a thread of their own
//! ([`Answer`]), even by a surface that stays passive: LV1 waits for every surface it
//! created, 10 s each time (its log: "WaitForProcessingSurfaceData() finished with
//! timeout").
use std::ffi::{c_char, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use crate::abi::{command, message, param, put_cstr, ControllerInfo, CoreCallbacks, MixerCommand, PARAM_ON_SESSION_LOAD};

/// The row a surface keeps in show files (the `surface_data` table): LV1 keys it by driver
/// and mapper id, 127 bytes each at most.
#[derive(Clone, Copy, Debug)]
pub struct ShowDataKey {
    pub driver_id: &'static str,
    pub mapper_id: &'static str,
    pub version: &'static str,
}
use crate::host::{safe_copy, verify_callbacks, Fault, Lv1};

/// What LV1 waited for and got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// A show loaded: the surface data was received.
    ShowLoaded,
    /// The mixer started.
    MixerStarted,
}

/// What Setup -> Control Surfaces lists.
pub struct DriverInfo {
    pub name: &'static str,
    /// Mackie and LV1's MIDI driver say "Surface".
    pub category: &'static str,
    /// The key LV1 stores as the surface's `<ControllerType>`.
    pub type_: &'static str,
}

pub trait SurfaceDriver: Send + Sync + Sized + 'static {
    fn info() -> DriverInfo;
    /// LV1 created a surface and its callback table is MixerCoreSG's own. `None` = this
    /// surface stays passive (say why yourself).
    fn create(lv1: Arc<Lv1>) -> Option<Self>;
    /// The surface stays passive: no callbacks, or a table that is not MixerCoreSG's.
    fn passive(why: &str);
    /// Setup -> Control Surfaces -> the settings button. Post and return.
    fn show_config_window(&self) {}
    /// LV1 destroys the surface (it closes, or the surface was removed). Stop the
    /// driver's threads, bounded. Nothing is freed afterwards: LV1 may still call late.
    fn destroy(&self) {}
    /// What LV1 stores as this surface's preset in its preferences.
    fn preset() -> &'static [u8] {
        b"WMSD\0\0\0\0"
    }
    /// LV1 was answered (from a thread of its own); `rc` is SendMixerCommand's result.
    fn answered(&self, _what: Answer, _rc: Result<i32, Fault>) {}
    /// The row this surface keeps in show files, if it keeps one: send it with
    /// [`Lv1::set_show_data`] whenever it changes, and get it back in [`Self::show_loaded`].
    fn show_data_key() -> Option<ShowDataKey> {
        None
    }
    /// LV1 loaded a show: this surface's row in it, `None` when the show has none. Called
    /// from a thread of its own once LV1 was answered.
    fn show_loaded(&self, _data: Option<Vec<u8>>) {}
}

/// What LV1 holds as the controller pointer.
pub struct Controller<D> {
    driver: Option<D>,
    /// LV1, when its callbacks were MixerCoreSG's: kept for answering even when the
    /// driver itself stays passive.
    lv1: Option<Arc<Lv1>>,
}

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// # Safety
/// `info` from LV1 (0x602 bytes).
pub unsafe fn get_available_controller_info<D: SurfaceDriver>(info: *mut ControllerInfo) -> i32 {
    guard(-1, || {
        let Some(info) = info.as_mut() else { return -1 };
        let i = D::info();
        put_cstr(&mut info.name, i.name);
        put_cstr(&mut info.category, i.category);
        put_cstr(&mut info.type_, i.type_);
        info.flag200 = 1;
        0
    })
}

/// # Safety
/// The arguments of `WMSD_CreateControllerForType`.
pub unsafe fn create_controller_for_type<D: SurfaceDriver>(core: *mut c_void, cb: *const CoreCallbacks) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let mut c = Controller::<D> { driver: None, lv1: None };
        let mut table = std::mem::MaybeUninit::<CoreCallbacks>::zeroed();
        if core.is_null() || !safe_copy(table.as_mut_ptr() as *mut u8, cb as *const u8, std::mem::size_of::<CoreCallbacks>()) {
            D::passive("LV1 passed no surface callbacks");
        } else {
            let table = table.assume_init();
            match verify_callbacks(&table) {
                Err(why) => D::passive(&format!("LV1's surface interface is not the one this driver knows ({why})")),
                Ok(()) => {
                    let lv1 = Arc::new(Lv1::new(core, table));
                    c.lv1 = Some(lv1.clone());
                    c.driver = D::create(lv1);
                }
            }
        }
        Box::into_raw(Box::new(c)) as *mut c_void
    })
}

/// # Safety
/// `ctrl` from create_controller_for_type.
pub unsafe fn destroy_controller<D: SurfaceDriver>(ctrl: *mut c_void) -> i32 {
    guard(0, || {
        if let Some(d) = (ctrl as *const Controller<D>).as_ref().and_then(|c| c.driver.as_ref()) {
            d.destroy();
        }
        0 // the controller stays allocated on purpose: LV1 may still deliver a late callback
    })
}

/// # Safety
/// `ctrl` from create_controller_for_type.
pub unsafe fn show_config_window<D: SurfaceDriver>(ctrl: *mut c_void) -> i32 {
    guard(0, || {
        if let Some(d) = (ctrl as *const Controller<D>).as_ref().and_then(|c| c.driver.as_ref()) {
            d.show_config_window();
        }
        0
    })
}

/// # Safety
/// The arguments of `WMSD_GetPreset`: `buf == NULL` is a size query.
pub unsafe fn get_preset<D: SurfaceDriver>(buf: *mut u8, size: u32, io_size: *mut u32, ver: *mut c_char, ver_len: u32) -> i32 {
    guard(0, || {
        let p = D::preset();
        if let Some(s) = io_size.as_mut() {
            *s = p.len() as u32;
        }
        if !buf.is_null() && size as usize >= p.len() {
            std::ptr::copy_nonoverlapping(p.as_ptr(), buf, p.len());
        }
        if !ver.is_null() && ver_len > 4 {
            let v = std::slice::from_raw_parts_mut(ver as *mut u8, ver_len as usize);
            put_cstr(v, "1.0");
        }
        0
    })
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The reply a param broadcast calls for, from its first 0x2C bytes: the surface data of a
/// show being loaded (type 7040 with flag 0x4).
pub fn reply_to_param(head: &[u8]) -> Option<u32> {
    let (flags, type_) = (u32_at(head, 0x08)?, u32_at(head, 0x28)?);
    (type_ == param::SURFACES_DATA && flags & PARAM_ON_SESSION_LOAD != 0).then_some(command::SURFACE_DATA_PROCESSED)
}

/// The reply a message calls for, from its first 0x24 bytes: the mixer start (36).
pub fn reply_to_message(msg: &[u8]) -> Option<u32> {
    (u32_at(msg, 0x20)? == message::MIXER_START).then_some(command::MIXER_START_APPLIED)
}

/// The most rows LV1 hands over (its Get refuses 256 or more) and the most data one row may
/// carry here.
const MAX_ROWS: usize = 256;
const MAX_ROW_DATA: usize = 1 << 20;

// A WCFixedString's text, read through its pointer as LV1 does (at most 127 bytes).
unsafe fn text_at(begin: *const u8) -> Option<String> {
    let mut b = [0u8; 0x80];
    if !safe_copy(b.as_mut_ptr(), begin, b.len()) {
        return None;
    }
    let n = b.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&b[..n]).into_owned())
}

/// This surface's row in a show load's surface data (param 7040 with merge 0: every row of
/// the show), found by driver and mapper id; `None` when the show has none, or when
/// `param` is not such a load. Everything is read through [`safe_copy`], and only while
/// LV1's call lasts: LV1 frees it afterwards.
///
/// # Safety
/// `param` from LV1 (or null).
pub unsafe fn find_show_data(param: *const c_void, driver_id: &str, mapper_id: &str) -> Option<Vec<u8>> {
    use crate::abi::{MixerParamSurfacesData, SurfaceData};
    let mut p = std::mem::MaybeUninit::<MixerParamSurfacesData>::uninit();
    if !safe_copy(p.as_mut_ptr() as *mut u8, param as *const u8, std::mem::size_of::<MixerParamSurfacesData>()) {
        return None;
    }
    let p = p.assume_init();
    if { p.head.type_ } != param::SURFACES_DATA || { p.merge } != 0 {
        return None;
    }
    let (rows, row) = (p.entries, std::mem::size_of::<SurfaceData>());
    let size = rows.size as usize;
    if !size.is_multiple_of(row) || size / row >= MAX_ROWS {
        return None;
    }
    for i in 0..size / row {
        let mut r = std::mem::MaybeUninit::<SurfaceData>::uninit();
        if !safe_copy(r.as_mut_ptr() as *mut u8, rows.ptr.wrapping_add(i * row), row) {
            return None;
        }
        let r = r.assume_init();
        if text_at(r.driver_id.begin).as_deref() != Some(driver_id) || text_at(r.mapper_id.begin).as_deref() != Some(mapper_id) {
            continue;
        }
        let d = r.data;
        let n = d.size as usize;
        if n > MAX_ROW_DATA {
            return None;
        }
        let mut v = vec![0u8; n];
        return (n == 0 || safe_copy(v.as_mut_ptr(), d.ptr, n)).then_some(v);
    }
    None
}

/// Sends `command` for the controller `ctrl` from a thread of its own (a driver never
/// calls LV1 inside one of LV1's broadcasts). LV1 sets up what it waits on before it
/// broadcasts, so a reply a moment later counts.
/// `show`: for a show load, the driver's row from it (copied during LV1's call), handed to
/// [`SurfaceDriver::show_loaded`] after the answer.
unsafe fn answer<D: SurfaceDriver>(ctrl: *mut c_void, command: u32, what: Answer, show: Option<Option<Vec<u8>>>) {
    let Some(c) = (ctrl as *const Controller<D>).as_ref() else { return };
    let Some(lv1) = c.lv1.clone() else { return };
    let at = ctrl as usize;
    let _ = std::thread::Builder::new().name("lv1-surface-answer".into()).spawn(move || {
        let rc = lv1.send_command(&MixerCommand::reply(command, at as *mut c_void));
        // SAFETY: a controller is never freed (destroy_controller leaves it allocated).
        if let Some(d) = unsafe { (at as *const Controller<D>).as_ref() }.and_then(|c| c.driver.as_ref()) {
            d.answered(what, rc);
            if let Some(row) = show {
                d.show_loaded(row);
            }
        }
    });
}

/// # Safety
/// `ctrl` from create_controller_for_type; `param` from LV1 (only read through safe_copy).
pub unsafe fn mixer_param_was_changed<D: SurfaceDriver>(ctrl: *mut c_void, param: *const c_void) -> i32 {
    guard(0, || {
        let mut head = [0u8; 0x2C];
        if safe_copy(head.as_mut_ptr(), param as *const u8, head.len()) {
            if let Some(cmd) = reply_to_param(&head) {
                let show = D::show_data_key().map(|k| find_show_data(param, k.driver_id, k.mapper_id));
                answer::<D>(ctrl, cmd, Answer::ShowLoaded, show);
            }
        }
        0
    })
}

/// # Safety
/// `ctrl` from create_controller_for_type; `msg` from LV1 (only read through safe_copy).
pub unsafe fn mixer_message_sent<D: SurfaceDriver>(ctrl: *mut c_void, msg: *const c_void) -> i32 {
    guard(0, || {
        let mut head = [0u8; 0x24];
        if safe_copy(head.as_mut_ptr(), msg as *const u8, head.len()) {
            if let Some(cmd) = reply_to_message(&head) {
                answer::<D>(ctrl, cmd, Answer::MixerStarted, None);
            }
        }
        0
    })
}

/// Generates the 18 `WMSD_*` exports for a [`SurfaceDriver`].
#[macro_export]
macro_rules! export_surface_driver {
    ($d:ty) => {
        const _: () = {
            use ::std::ffi::{c_char, c_void};
            use $crate::abi::{ControllerInfo, CoreCallbacks};

            #[no_mangle]
            pub extern "C" fn WMSD_QueryInterfaceVersion() -> i32 {
                $crate::abi::INTERFACE_VERSION
            }
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_GetAvailableControllerInfo(info: *mut ControllerInfo) -> i32 {
                $crate::driver::get_available_controller_info::<$d>(info)
            }
            #[no_mangle]
            pub extern "C" fn WMSD_TestControllerForType(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
                0
            }
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_CreateControllerForType(
                _app: *const c_char,
                core: *mut c_void,
                cb: *const CoreCallbacks,
                _engine: *mut c_void,
                _config: *const c_void,
                _out: *mut bool,
            ) -> *mut c_void {
                $crate::driver::create_controller_for_type::<$d>(core, cb)
            }
            #[no_mangle]
            pub extern "C" fn WMSD_InitControllerForType(_: *mut c_void) -> i32 {
                0
            }
            #[no_mangle]
            pub extern "C" fn WMSD_GetTypeForController(_: *mut c_void, _: *mut c_char) -> i32 {
                0
            }
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_DestroyController(ctrl: *mut c_void, _: bool) -> i32 {
                $crate::driver::destroy_controller::<$d>(ctrl)
            }
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_ShowConfigWindow(ctrl: *mut c_void) -> i32 {
                $crate::driver::show_config_window::<$d>(ctrl)
            }
            #[no_mangle]
            pub extern "C" fn WMSD_LockConfigWindow(_: *mut c_void) -> i32 {
                0
            }
            #[no_mangle]
            pub extern "C" fn WMSD_UnlockConfigWindow(_: *mut c_void) -> i32 {
                0
            }
            #[no_mangle]
            pub extern "C" fn WMSD_IdentifyController(_: *mut c_void, _: bool) -> i32 {
                0
            }
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_GetPreset(_ctrl: *mut c_void, buf: *mut u8, size: u32, io_size: *mut u32, ver: *mut c_char, ver_len: u32) -> i32 {
                $crate::driver::get_preset::<$d>(buf, size, io_size, ver, ver_len)
            }
            #[no_mangle]
            pub extern "C" fn WMSD_SetPreset(_: *mut c_void, _: *const c_void, _: u32, _: *const c_char) -> i32 {
                0
            }
            #[no_mangle]
            pub extern "C" fn WMSD_CommandStatusUpdate(_: *mut c_void, _: *mut c_void) -> i32 {
                0
            }
            /// Meters arrive here ~23/s: only the first 0x2C bytes are read, for the show-load
            /// broadcast LV1 waits on.
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_MixerParamWasChanged(ctrl: *mut c_void, param: *const c_void) -> i32 {
                $crate::driver::mixer_param_was_changed::<$d>(ctrl, param)
            }
            #[no_mangle]
            pub extern "C" fn WMSD_MixerAssignmentsChanged(_: *mut c_void, _: *const c_void) -> i32 {
                0
            }
            /// Every control LV1 broadcasts: not read.
            #[no_mangle]
            pub extern "C" fn WMSD_ControllerDisplayUpdate(_: *mut c_void, _: *const c_void) -> i32 {
                0
            }
            #[no_mangle]
            pub unsafe extern "C" fn WMSD_MixerMessageSent(ctrl: *mut c_void, msg: *const c_void) -> i32 {
                $crate::driver::mixer_message_sent::<$d>(ctrl, msg)
            }
        };
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{command, message, param, ParamHeader, PARAM_ON_SESSION_LOAD};

    fn head(type_: u32, flags: u32) -> [u8; 0x35] {
        let mut h = ParamHeader::new(type_);
        h.f08[0..4].copy_from_slice(&flags.to_le_bytes());
        // SAFETY: a plain packed struct as bytes.
        unsafe { std::mem::transmute(h) }
    }

    /// A show load's surface data as LV1 hands it over: every row of the show, ours among
    /// Waves' own. Ours is found by driver and mapper id, through the strings' pointers.
    #[test]
    fn our_row_is_found_in_a_show_load() {
        use crate::abi::{MemObj, MixerParamSurfacesData, SurfaceData};
        let rows: [(&str, &str, &[u8]); 3] = [
            ("com.Waves.Controller.MIDI", "com.Waves.Controller.MIDI", b"<MIDI/>"),
            ("io.github.flaviusemil.TuneSync", "TuneSync", b"[tune-remote]\nchannel=5\n"),
            ("com.waves.MixerController_MyMon_Control", "MyRemote", b"1003;528;"),
        ];
        let mut data: Vec<Vec<u8>> = rows.iter().map(|r| r.2.to_vec()).collect();
        // SAFETY: SurfaceData is plain bytes and pointers; zeroed then filled in place.
        let mut entries: Vec<SurfaceData> = (0..3).map(|_| unsafe { std::mem::zeroed() }).collect();
        for (i, (d, m, _)) in rows.iter().enumerate() {
            entries[i].driver_id.set(d);
            entries[i].mapper_id.set(m);
            entries[i].data = MemObj { ptr: data[i].as_mut_ptr(), size: data[i].len() as u64, cap: data[i].len() as u64 };
        }
        let load = |n: usize, merge: u32| MixerParamSurfacesData {
            head: { let mut h = ParamHeader::new(param::SURFACES_DATA); h.f08[0] = 4; h },
            valid: 1,
            merge,
            entries: MemObj { ptr: entries.as_ptr() as *mut u8, size: (n * 0x1E0) as u64, cap: (n * 0x1E0) as u64 },
        };
        let key = ("io.github.flaviusemil.TuneSync", "TuneSync");
        let find = |p: &MixerParamSurfacesData| unsafe { find_show_data(p as *const MixerParamSurfacesData as *const c_void, key.0, key.1) };
        assert_eq!(find(&load(3, 0)), Some(b"[tune-remote]\nchannel=5\n".to_vec()));
        assert_eq!(find(&load(1, 0)), None, "a show without TuneSync's row");
        assert_eq!(find(&load(3, 1)), None, "a surface's own update, not a load");
        assert_eq!(unsafe { find_show_data(std::ptr::null(), key.0, key.1) }, None);
        let mut broken = load(3, 0);
        broken.entries.size = 0x1E0 * 3 + 7;
        assert_eq!(find(&broken), None, "a size that is not whole rows");
        broken.entries.size = 0x1E0 * 300;
        assert_eq!(find(&broken), None, "more rows than LV1 ever sends");
        assert_eq!(unsafe { find_show_data(&load(3, 0) as *const _ as *const c_void, key.0, "Other") }, None, "the mapper must match too");
    }

    /// LV1 waits up to 10 s, at every show load, for each surface to answer the surface
    /// data it broadcasts (7040 with flag 0x4), and at its start for message 36.
    #[test]
    fn what_lv1_waits_for_gets_an_answer() {
        assert_eq!(reply_to_param(&head(param::SURFACES_DATA, PARAM_ON_SESSION_LOAD)), Some(command::SURFACE_DATA_PROCESSED));
        assert_eq!(reply_to_param(&head(param::SURFACES_DATA, PARAM_ON_SESSION_LOAD | 1)), Some(command::SURFACE_DATA_PROCESSED));
        assert_eq!(reply_to_param(&head(param::SURFACES_DATA, 0)), None, "a surface's own update, not a show load");
        assert_eq!(reply_to_param(&head(7034, PARAM_ON_SESSION_LOAD)), None, "another param loaded with the show");
        assert_eq!(reply_to_param(&[0u8; 0x10]), None, "too short to be a param");
        let mut msg = [0u8; 0x24];
        msg[0x20..0x24].copy_from_slice(&message::MIXER_START.to_le_bytes());
        assert_eq!(reply_to_message(&msg), Some(command::MIXER_START_APPLIED));
        msg[0x20] = 35;
        assert_eq!(reply_to_message(&msg), None);
        assert_eq!(reply_to_message(&[0u8; 8]), None);
    }
}
