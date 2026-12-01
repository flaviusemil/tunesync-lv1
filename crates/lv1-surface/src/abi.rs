//! The structs LV1 and a surface driver exchange (interface version 6).
//!
//! Ported from Headlink's `tools/surfaceprobe/wmsd_abi.h` (spike/fader-surface, 85d906e),
//! which was reverse-engineered from LV1 17.3.50 (Mac MixerCoreSG + Mackie_Control with
//! symbols; Windows MixerCoreSG.dll checked against the same constants) and proven on the
//! rig with LV1 17.3 and 16.5. Waves builds with `#pragma pack(1)`, so every struct here
//! is packed and its size is checked at compile time. The layouts are the same on Windows
//! and macOS: none of them holds a `long`.
//!
//! Only what a driver needs to read and write mixer controls is here; meters, the patch
//! and the inventory (also in the C header) are not.
use std::ffi::{c_long, c_void};
use std::ptr::addr_of_mut;

/// `WCSurfaceDriverManager::LoadSurfaceDriverFromPath` requires exactly this.
pub const INTERFACE_VERSION: i32 = 6;

/// `WMSD_GetAvailableControllerInfo(ControllerInfo*)`. LV1 zeroes the 0x602 bytes and
/// writes the driver's own path at +0x202 before the call. An empty `type_` means "list
/// nothing" (how LV1's own GUI driver stays out of Setup -> Control Surfaces).
#[repr(C, packed)]
pub struct ControllerInfo {
    /// +0x000 Mackie: "Mackie"
    pub name: [u8; 0x80],
    /// +0x080 Mackie: "Surface"
    pub category: [u8; 0x80],
    /// +0x100 the key: prefs `<ControllerType>`
    pub type_: [u8; 0x80],
    /// +0x180
    pub extra: [u8; 0x80],
    /// +0x200 Mackie sets 1
    pub flag200: u8,
    pub flag201: u8,
    /// +0x202 in: this driver's path
    pub path: [u8; 0x400],
}
const _: () = assert!(std::mem::size_of::<ControllerInfo>() == 0x602);

/// One host callback: MixerCoreSG's exported `<Name>Wrapper(core, struct*)`.
pub type HostFn = unsafe extern "C" fn(core: *mut c_void, arg: *mut c_void) -> i32;

/// Arg 3 of `WMSD_CreateControllerForType`: MixerCoreSG's seven exported wrappers, each
/// tail-calling the WCMixerCore virtual of the same name.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CoreCallbacks {
    pub set_mixer_control: Option<HostFn>,
    pub get_mixer_control: Option<HostFn>,
    pub set_mixer_assignments: Option<HostFn>,
    pub get_mixer_assignments: Option<HostFn>,
    pub set_mixer_param: Option<HostFn>,
    pub get_mixer_param: Option<HostFn>,
    pub send_mixer_command: Option<HostFn>,
}
const _: () = assert!(std::mem::size_of::<CoreCallbacks>() == 7 * 8);

/// The names MixerCoreSG exports the seven wrappers under, in table order.
pub const CALLBACK_EXPORTS: [&str; 7] = [
    "SetMixerControlWrapper",
    "GetMixerControlWrapper",
    "SetMixerAssignmentsWrapper",
    "GetMixerAssignmentsWrapper",
    "SetMixerParamWrapper",
    "GetMixerParamWrapper",
    "SendMixerCommandWrapper",
];

/// `wvMixerNS::WEControlType`, at MixerControl +0x20.
pub mod ctl {
    pub const CONTROL: u32 = 0;
    pub const DISPLAY: u32 = 7;
    pub const REGISTER: u32 = 14;
    pub const TOUCH: u32 = 15;
    pub const RELEASE: u32 = 16;
}

/// `WSSectionControlID.section` (sWESectionType).
pub mod section {
    pub const INPUT: u32 = 0;
    pub const PLUGINS: u32 = 4;
    pub const OUTPUT: u32 = 7;
    pub const NAME: u32 = 8;
}

/// `WSTrackID.type`.
pub mod track {
    pub const CH: u32 = 0;
    pub const GP: u32 = 1;
    pub const FX: u32 = 2;
    pub const MAIN: u32 = 3;
    pub const DCA: u32 = 12;
}

/// `wvMixerNS::WSControlID`, 0x20 bytes. -1 (u32::MAX) = n/a.
#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct ControlId {
    pub size: u32,
    pub f04: u32,
    pub track_type: u32,
    pub track_index: u32,
    pub section: u32,
    pub section_index: u32,
    pub channel: u32,
    pub control_id: u32,
}
const _: () = assert!(std::mem::size_of::<ControlId>() == 0x20);

/// `wvMixerNS::WSMixerControl`, 0x1D8 bytes: what SetMixerControl / GetMixerControl take
/// and what `WMSD_ControllerDisplayUpdate` hands every surface.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct MixerControl {
    /// +0x000 0x1D8
    pub size: u32,
    /// +0x004 0 = control (SetMixerControl refuses anything else)
    pub struct_type: u32,
    pub flags: u32,
    /// +0x00C set by Mackie only in do-by-group mode
    pub sender: u64,
    pub f14: [u8; 0x0C],
    /// +0x020 [`ctl`]
    pub ctl_type: u32,
    /// +0x024
    pub id: ControlId,
    /// +0x044 0 = absolute real-world (the only kind Set accepts)
    pub value_type: u32,
    /// +0x048
    pub value: f64,
    /// +0x050 the display string (section Name: the track name)
    pub text: [u8; 0x180],
    /// +0x1D0 do-by-group track, -1/-1 = none
    pub grp_type: u32,
    pub grp_index: u32,
}
const _: () = assert!(std::mem::size_of::<MixerControl>() == 0x1D8);

impl MixerControl {
    /// A control addressed to (track, section, control id); sectionIndex and channel -1.
    pub fn new(ctl_type: u32, track_type: u32, track_index: u32, section: u32, control_id: u32) -> Self {
        MixerControl {
            size: 0x1D8,
            struct_type: 0,
            flags: 0,
            sender: 0,
            f14: [0; 0x0C],
            ctl_type,
            id: ControlId { size: 0x20, f04: 0, track_type, track_index, section, section_index: u32::MAX, channel: u32::MAX, control_id },
            value_type: 0,
            value: 0.0,
            text: [0; 0x180],
            grp_type: u32::MAX,
            grp_index: u32::MAX,
        }
    }

    /// The text field as UTF-8 (lossy), up to its NUL.
    pub fn text(&self) -> String {
        let t = self.text;
        let n = t.iter().position(|&b| b == 0).unwrap_or(t.len());
        String::from_utf8_lossy(&t[..n]).into_owned()
    }

    /// Sets the text field (truncated, always NUL-terminated).
    pub fn set_text(&mut self, s: &str) {
        let mut t = [0u8; 0x180];
        let b = s.as_bytes();
        let n = b.len().min(t.len() - 1);
        t[..n].copy_from_slice(&b[..n]);
        self.text = t;
    }
}

/// `wvMixerNS::WEMixerParamType`: what a WSMixerParam's +0x28 names.
///
/// Decoded from MixerCoreSG-win.dll 17.3.50's `ToString(WEMixerParamType)` (the same table
/// gives the ids the probes used on the rig: 7034 MetersBatch, 7048 RegisterMeters).
pub mod param {
    /// LV1's system tempo (Top Bar BPM, Setup > Mixer Settings > Tempo): a
    /// [`MixerParamDouble`](super::MixerParamDouble) in BPM. Setting it runs
    /// `WCMixerCore::SetParamMixerSettingsTempo` -> every tempo-listening plug-in.
    pub const MIXER_SETTING_TEMPO: u32 = 4019;
    /// What Setup > Control Surfaces shows beside a surface: a
    /// [`MixerParamSurfaceStatus`](super::MixerParamSurfaceStatus). Mackie sends it every
    /// 2 s: "ON" when its MIDI device is connected, "N/A" otherwise.
    pub const SURFACE_STATUS: u32 = 7031;
    /// `WSMixerParamSurfacesData`: the surfaces' per-show data (the show file's
    /// `surface_data` rows). At every show load LV1 broadcasts it to every surface with
    /// [`PARAM_ON_SESSION_LOAD`](super::PARAM_ON_SESSION_LOAD) set, then waits up to 10 s
    /// for each one's [`SURFACE_DATA_PROCESSED`](super::command::SURFACE_DATA_PROCESSED).
    pub const SURFACES_DATA: u32 = 7040;
}

/// A param's flags (+0x08): LV1 is loading a show (`LoadParamSurfaceData` sets it).
pub const PARAM_ON_SESSION_LOAD: u32 = 0x4;

/// What a [`MixerCommand`]'s +0x20 names (MixerCoreSG 17.3.50; LV1 16.5's MIDI_Control.dll
/// sends the same two).
pub mod command {
    /// "This surface has the show's surface data": MixerCoreSG's
    /// `SetMixerCommandSurfaceData` takes the controller off the list
    /// `WaitForProcessingSurfaceData` waits on (10 s, then "finished with timeout").
    pub const SURFACE_DATA_PROCESSED: u32 = 4034;
    /// The answer to [`MIXER_START`](super::message::MIXER_START):
    /// `HandleMixerConfigStartWasAppliedBySurfaceDriverCommand`, which
    /// `WaitForMixerStartWasAppliedBySurfaceDrivers` waits on (10 s).
    pub const MIXER_START_APPLIED: u32 = 4059;
}

/// What a message `WMSD_MixerMessageSent` delivers has at +0x20.
pub mod message {
    /// The mixer started: answer with [`MIXER_START_APPLIED`](super::command::MIXER_START_APPLIED).
    pub const MIXER_START: u32 = 36;
}

/// A mixer command a surface sends LV1 (SendMixerCommand), 0x451 bytes, laid out as LV1
/// 16.5's MIDI_Control.dll builds both of its replies (MixerCoreSG 17.3 reads +0x20 and
/// +0x449 of them).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct MixerCommand {
    /// 0x451
    pub size: u32,
    /// 3
    pub kind: u64,
    pub f0c: [u8; 0x14],
    /// +0x20 [`command`]
    pub command: u32,
    pub f24: [u8; 0x10],
    /// +0x34 1
    pub f34: u32,
    /// +0x38 0x100
    pub f38: u16,
    /// +0x3A -1
    pub f3a: u32,
    /// +0x3E 0x100
    pub f3e: u16,
    /// +0x40 -1
    pub f40: u32,
    pub f44: u32,
    pub f48: [u8; 0x401],
    /// +0x449 the surface: the controller `WMSD_CreateControllerForType` returned
    pub controller: u64,
}
const _: () = assert!(std::mem::size_of::<MixerCommand>() == 0x451);

impl MixerCommand {
    /// A surface's reply `command` (see [`command`]) for the surface `controller`.
    pub fn reply(command: u32, controller: *mut c_void) -> Self {
        MixerCommand {
            size: 0x451,
            kind: 3,
            f0c: [0; 0x14],
            command,
            f24: [0; 0x10],
            f34: 1,
            f38: 0x100,
            f3a: u32::MAX,
            f3e: 0x100,
            f40: u32::MAX,
            f44: 0,
            f48: [0; 0x401],
            controller: controller as u64,
        }
    }
}

/// `wvMixerNS::WSMixerParam`, the 0x35-byte header every mixer param starts with, as
/// `WSMixerParam(WEMixerParamType)` writes it (Mac MyMon_Control 17.3.50; the Windows
/// MixerCoreSG 17.3.50 constructors write the same).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct ParamHeader {
    pub f00: u32,
    /// 2
    pub f04: u32,
    pub f08: [u8; 0x20],
    /// +0x28 [`param`]
    pub type_: u32,
    /// -1
    pub f2c: u32,
    pub f30: u32,
    /// 1
    pub f34: u8,
}
const _: () = assert!(std::mem::size_of::<ParamHeader>() == 0x35);

impl ParamHeader {
    pub fn new(type_: u32) -> Self {
        ParamHeader { f00: 0, f04: 2, f08: [0; 0x20], type_, f2c: u32::MAX, f30: 0, f34: 1 }
    }
}

/// `wvMixerNS::WSMixerParamDouble`, 0x3D bytes: the header and a double.
/// `GetParamTrait` / `SetParamMixerSettingsTempo` read and write the value at +0x35. LV1's
/// own MyMon driver sets the tempo with exactly this.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct MixerParamDouble {
    pub head: ParamHeader,
    /// +0x35
    pub value: f64,
}
const _: () = assert!(std::mem::size_of::<MixerParamDouble>() == 0x3D);

impl MixerParamDouble {
    pub fn new(type_: u32, value: f64) -> Self {
        MixerParamDouble { head: ParamHeader::new(type_), value }
    }
}

/// Waves' `WCFixedString<B - 1>`: a pointer to the text, the capacity, a pointer to its
/// NUL, then the `B` bytes the pointers point into. LV1 reads the text through the first
/// pointer, so whatever holds one must stay put after [`FixedStr::set`] (hence the Box in
/// [`MixerParamSurfaceStatus::new`]).
#[repr(C, packed)]
pub struct FixedStr<const B: usize> {
    pub begin: *mut u8,
    pub cap: usize,
    pub end: *mut u8,
    pub buf: [u8; B],
}

impl<const B: usize> FixedStr<B> {
    fn empty() -> Self {
        FixedStr { begin: std::ptr::null_mut(), cap: B - 1, end: std::ptr::null_mut(), buf: [0; B] }
    }

    /// `s` (truncated, NUL-terminated), with both pointers into this string's own bytes.
    pub fn set(&mut self, s: &str) {
        let mut buf = [0u8; B];
        put_cstr(&mut buf, s);
        let n = buf.iter().position(|&b| b == 0).unwrap_or(B - 1);
        self.buf = buf; // by value: a packed struct's field can't be borrowed
        let begin = addr_of_mut!(self.buf) as *mut u8;
        self.begin = begin;
        self.end = begin.wrapping_add(n);
    }

    /// The text up to its NUL, read through `begin` as LV1 does ("" when unset).
    pub fn text(&self) -> String {
        let begin = self.begin;
        if begin.is_null() {
            return String::new();
        }
        // SAFETY: `begin` points into `buf` (set() put it there), which holds a NUL.
        unsafe { std::ffi::CStr::from_ptr(begin as *const std::ffi::c_char) }.to_string_lossy().into_owned()
    }
}

/// `wvMixerNS::WSMixerParamSurfaceStatus`: what a driver sends with SetMixerParam to set
/// the status Setup > Control Surfaces shows beside it.
///
/// LV1 17.3.50 (`WCMixerCore::SetParamSurfaceDriverStatus` ->
/// `WCSurfaceDriverManager::SetSurfaceStatusInfo(type, status, const long& color, extra)`)
/// finds the surface by `surface_type` (what `WMSD_GetAvailableControllerInfo` gave as the
/// type), keeps 12 characters of `status`, the colour and `extra`, and does nothing when the
/// type is empty. Mackie sends "ON" with 0xFF00 and "N/A" with 0xFF0000 and no `extra`.
///
/// `extra` is the tile's picture: LV1's GUI (`WCSystemInventoryLogic_Base::RefreshSurfaceGUI`
/// and `HandleSurfaceDriverStatusChanged(QString, QString, long, QString)`) hands a non-empty
/// one to `WCDeviceControl::SetDeviceImagePath`, a stylesheet `border-image: url(path)` over
/// a 100x64 frame (Qt takes `name@2x.png` beside it on a HiDPI screen). There is no fallback:
/// a path to a missing file leaves the frame blank.
///
/// `color` is a C `long`: 8 bytes on macOS, 4 on Windows, so everything after it sits 4
/// bytes earlier on Windows (read from both MixerCoreSGs' constructors and handlers).
#[repr(C, packed)]
pub struct MixerParamSurfaceStatus {
    pub head: ParamHeader,
    /// +0x035
    pub surface_type: FixedStr<0x400>,
    /// +0x44D -1
    pub f44d: u32,
    /// +0x451 0xRRGGBB
    pub color: c_long,
    /// +0x459 (Windows +0x455)
    pub status: FixedStr<0x10>,
    /// +0x481 (Windows +0x47D): the picture LV1 shows on the surface's tile in Setup >
    /// System Inventory > CONTROLS, an absolute path; empty = LV1's generic one
    pub extra: FixedStr<0x400>,
}
const _: () = assert!(std::mem::size_of::<MixerParamSurfaceStatus>() == if cfg!(windows) { 0x895 } else { 0x899 });

impl MixerParamSurfaceStatus {
    /// Boxed, so the strings' pointers keep pointing into it.
    pub fn new(surface_type: &str, status: &str, color: u32, extra: &str) -> Box<Self> {
        let mut p = Box::new(MixerParamSurfaceStatus {
            head: ParamHeader::new(param::SURFACE_STATUS),
            surface_type: FixedStr::empty(),
            f44d: u32::MAX,
            color: color as c_long,
            status: FixedStr::empty(),
            extra: FixedStr::empty(),
        });
        p.surface_type.set(surface_type);
        p.status.set(status);
        p.extra.set(extra);
        p
    }
}

/// Waves' `WCStMemObj`: a block of `size` bytes at `ptr` (room for `cap`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct MemObj {
    pub ptr: *mut u8,
    pub size: u64,
    pub cap: u64,
}

/// `wvMixerNS::WSSurfaceData`, 0x1E0 bytes: one row of the show file's `surface_data`
/// table, keyed by (driver id, mapper id).
#[repr(C, packed)]
pub struct SurfaceData {
    pub driver_id: FixedStr<0x80>,
    /// +0x098
    pub mapper_id: FixedStr<0x80>,
    /// +0x130 the row's data (a BLOB in the show file)
    pub data: MemObj,
    /// +0x148 (LV1 stores it, never reads it)
    pub driver_version: FixedStr<0x80>,
}

/// `wvMixerNS::WSMixerParamSurfacesData` (param 7040), 0x52 bytes.
#[repr(C, packed)]
pub struct MixerParamSurfacesData {
    pub head: ParamHeader,
    /// +0x35 1 (0 in a show load: a show from before surface data)
    pub valid: u8,
    /// +0x36 1 = add or replace these rows; 0 = these are all the rows (what LV1 sends at
    /// a show load)
    pub merge: u32,
    /// +0x3A the rows, [`SurfaceData`] each
    pub entries: MemObj,
}

/// One surface's row, ready for SetMixerParam: the param, its one entry and the data,
/// each in a box of its own so the pointers between them stay put (LV1 copies them before
/// SetMixerParam returns).
pub struct ShowData {
    param: Box<MixerParamSurfacesData>,
    _entry: Box<SurfaceData>,
    _data: Vec<u8>,
}

impl ShowData {
    /// `driver_id`, `mapper_id` and `version` are kept to 127 bytes (LV1's own limit).
    pub fn new(driver_id: &str, mapper_id: &str, version: &str, data: &[u8]) -> ShowData {
        let mut data = data.to_vec();
        let n = data.len() as u64;
        let mut entry = Box::new(SurfaceData {
            driver_id: FixedStr::empty(),
            mapper_id: FixedStr::empty(),
            data: MemObj { ptr: data.as_mut_ptr(), size: n, cap: n },
            driver_version: FixedStr::empty(),
        });
        entry.driver_id.set(driver_id);
        entry.mapper_id.set(mapper_id);
        entry.driver_version.set(version);
        let rows = std::mem::size_of::<SurfaceData>() as u64;
        let p = Box::new(MixerParamSurfacesData {
            head: ParamHeader::new(param::SURFACES_DATA),
            valid: 1,
            merge: 1,
            entries: MemObj { ptr: &mut *entry as *mut SurfaceData as *mut u8, size: rows, cap: rows },
        });
        ShowData { param: p, _entry: entry, _data: data }
    }

    pub fn param_ptr(&mut self) -> *mut c_void {
        &mut *self.param as *mut MixerParamSurfacesData as *mut c_void
    }
}

/// Copies `s` into a fixed C string field, truncated, NUL-terminated.
pub fn put_cstr(dst: &mut [u8], s: &str) {
    let b = s.as_bytes();
    let n = b.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&b[..n]);
    if n < dst.len() {
        dst[n] = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn layout_matches_the_c_header() {
        assert_eq!(offset_of!(ControllerInfo, category), 0x080);
        assert_eq!(offset_of!(ControllerInfo, type_), 0x100);
        assert_eq!(offset_of!(ControllerInfo, flag200), 0x200);
        assert_eq!(offset_of!(ControllerInfo, path), 0x202);
        assert_eq!(offset_of!(MixerControl, sender), 0x00C);
        assert_eq!(offset_of!(MixerControl, ctl_type), 0x020);
        assert_eq!(offset_of!(MixerControl, id), 0x024);
        assert_eq!(offset_of!(MixerControl, value_type), 0x044);
        assert_eq!(offset_of!(MixerControl, value), 0x048);
        assert_eq!(offset_of!(MixerControl, text), 0x050);
        assert_eq!(offset_of!(MixerControl, grp_type), 0x1D0);
        assert_eq!(offset_of!(ControlId, section), 0x10);
        assert_eq!(offset_of!(ControlId, control_id), 0x1C);
        assert_eq!(offset_of!(ParamHeader, type_), 0x28);
        assert_eq!(offset_of!(ParamHeader, f34), 0x34);
        assert_eq!(offset_of!(MixerParamDouble, value), 0x35);
        let (status, extra) = if cfg!(windows) { (0x455, 0x47D) } else { (0x459, 0x481) };
        assert_eq!(offset_of!(MixerParamSurfaceStatus, surface_type), 0x035);
        assert_eq!(offset_of!(MixerParamSurfaceStatus, f44d), 0x44D);
        assert_eq!(offset_of!(MixerParamSurfaceStatus, color), 0x451);
        assert_eq!(offset_of!(MixerParamSurfaceStatus, status), status);
        assert_eq!(offset_of!(MixerParamSurfaceStatus, extra), extra);
    }

    #[test]
    fn a_double_param_is_what_lv1_builds() {
        let p = MixerParamDouble::new(param::MIXER_SETTING_TEMPO, 128.0);
        let b: [u8; 0x3D] = unsafe { std::mem::transmute(p) };
        assert_eq!(&b[0..8], &[0, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(&b[0x28..0x35], &[0xB3, 0x0F, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 1]);
        assert_eq!(&b[0x35..], &128.0f64.to_le_bytes());
    }

    #[test]
    fn a_surface_status_is_what_mackie_builds() {
        let p = MixerParamSurfaceStatus::new("TuneSync", "ON", 0xFF00, "");
        let base = &*p as *const MixerParamSurfaceStatus as *const u8;
        // SAFETY: reading the header bytes of the boxed struct.
        let head = unsafe { std::slice::from_raw_parts(base, 0x35) };
        assert_eq!(&head[0..8], &[0, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(&head[0x28..0x35], &[0x77, 0x1B, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 1]);
        assert_eq!(p.surface_type.text(), "TuneSync");
        assert_eq!(p.status.text(), "ON");
        assert_eq!(p.extra.text(), "");
        let (st, ty) = (&p.status, &p.surface_type);
        assert_eq!(st.begin as usize, base as usize + std::mem::offset_of!(MixerParamSurfaceStatus, status) + 0x18, "into its own bytes");
        assert_eq!(({ ty.end } as usize) - ({ ty.begin } as usize), 8, "end at the NUL");
        assert_eq!(({ st.cap }, { ty.cap }), (0xF, 0x3FF));
        assert_eq!(({ p.f44d }, { p.color }), (u32::MAX, 0xFF00));
        assert_eq!(MixerParamSurfaceStatus::new("TuneSync", "a status far too long", 0, "").status.text().len(), 15, "truncated, NUL kept");
        assert_eq!(MixerParamSurfaceStatus::new("TuneSync", "ON", 0, r"C:\M\tunesync-surface.png").extra.text(), r"C:\M\tunesync-surface.png");
    }

    /// LV1 16.5's MIDI_Control.dll builds both replies on its stack exactly so (its
    /// handlers for message 36 and for a 7040 param with flag 0x4), then sends them.
    #[test]
    fn a_reply_is_what_lv1s_midi_surface_builds() {
        let ctrl = 0x1122_3344_5566_7788usize as *mut std::ffi::c_void;
        let c = MixerCommand::reply(command::SURFACE_DATA_PROCESSED, ctrl);
        assert_eq!(std::mem::size_of::<MixerCommand>(), 0x451);
        // SAFETY: reading the bytes of a plain packed struct.
        let b: &[u8] = unsafe { std::slice::from_raw_parts(&c as *const MixerCommand as *const u8, 0x451) };
        assert_eq!(&b[0..0x0C], &[0x51, 0x04, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0]);
        assert!(b[0x0C..0x20].iter().all(|&x| x == 0));
        assert_eq!(&b[0x20..0x24], &[0xC2, 0x0F, 0, 0], "4034");
        assert!(b[0x24..0x34].iter().all(|&x| x == 0));
        assert_eq!(&b[0x34..0x48], &[1, 0, 0, 0, 0, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
        assert!(b[0x48..0x449].iter().all(|&x| x == 0));
        assert_eq!(&b[0x449..0x451], &0x1122_3344_5566_7788u64.to_le_bytes(), "the controller LV1 knows the surface by");
        let s = MixerCommand::reply(command::MIXER_START_APPLIED, ctrl);
        // SAFETY: as above.
        let b: &[u8] = unsafe { std::slice::from_raw_parts(&s as *const MixerCommand as *const u8, 0x451) };
        assert_eq!(&b[0x20..0x24], &[0xDB, 0x0F, 0, 0], "4059");
    }

    /// The row a surface keeps in the show file, sent as LV1 16.5's MIDI_Control.dll builds
    /// `WSMixerParamSurfacesData` (+0x35 valid 1, +0x36 merge 1, the entries at +0x3A).
    #[test]
    fn a_show_data_param_is_what_lv1s_midi_surface_builds() {
        assert_eq!((std::mem::size_of::<MemObj>(), std::mem::size_of::<SurfaceData>(), std::mem::size_of::<MixerParamSurfacesData>()), (0x18, 0x1E0, 0x52));
        assert_eq!((offset_of!(SurfaceData, mapper_id), offset_of!(SurfaceData, data), offset_of!(SurfaceData, driver_version)), (0x98, 0x130, 0x148));
        assert_eq!((offset_of!(MixerParamSurfacesData, valid), offset_of!(MixerParamSurfacesData, merge), offset_of!(MixerParamSurfacesData, entries)), (0x35, 0x36, 0x3A));
        let mut d = ShowData::new("io.github.flaviusemil.TuneSync", "TuneSync", "0.1.18", b"[tune-remote]\nchannel=5\n");
        let p = d.param_ptr() as *const u8;
        // SAFETY: the param is 0x52 bytes behind the pointer.
        let b = unsafe { std::slice::from_raw_parts(p, 0x52) };
        assert_eq!(&b[0..8], &[0, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(&b[0x28..0x3A], &[0x80, 0x1B, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0], "7040, valid, merge into LV1's rows");
        // SAFETY: as above.
        let param = unsafe { &*(p as *const MixerParamSurfacesData) };
        let e = param.entries;
        assert_eq!(({ e.size }, { e.cap }), (0x1E0, 0x1E0), "one entry");
        // SAFETY: the entry the param points at, kept alive by `d`.
        let entry = unsafe { &*(e.ptr as *const SurfaceData) };
        assert_eq!((entry.driver_id.text(), entry.mapper_id.text(), entry.driver_version.text()), ("io.github.flaviusemil.TuneSync".into(), "TuneSync".into(), "0.1.18".into()));
        assert_eq!(({ entry.mapper_id.cap }, { entry.driver_id.cap }), (0x7F, 0x7F));
        let data = entry.data;
        // SAFETY: the data block, kept alive by `d`.
        let got = unsafe { std::slice::from_raw_parts(data.ptr, data.size as usize) };
        assert_eq!((got, { data.cap }), (&b"[tune-remote]\nchannel=5\n"[..], data.size));
    }

    #[test]
    fn control_init_and_text() {
        let mut c = MixerControl::new(ctl::CONTROL, track::CH, 42, section::PLUGINS, 11);
        let id = c.id;
        assert_eq!({ c.size }, 0x1D8);
        assert_eq!(({ id.track_index }, { id.section }, { id.section_index }, { id.control_id }), (42, 4, u32::MAX, 11));
        assert_eq!(({ c.grp_type }, { c.grp_index }), (u32::MAX, u32::MAX));
        c.set_text("Tune RT");
        assert_eq!(c.text(), "Tune RT");
        c.set_text(&"x".repeat(1000));
        assert_eq!(c.text().len(), 0x17F, "truncated, NUL kept");
        let mut buf = [0xAAu8; 8];
        put_cstr(&mut buf, "TuneSyncX");
        assert_eq!(&buf, b"TuneSyn\0");
    }
}
