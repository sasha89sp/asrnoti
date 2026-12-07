//! System-wide Windows 10/11 Core Audio (WASAPI) auto-ducking during voice recording.
//! Attenuates other applications' audio sessions to 20% and restores their exact volumes afterwards.

/// Attenuates other Windows audio sessions via WASAPI `IAudioSessionManager2` and restores them on stop/drop.
pub struct WindowsAutoDucker {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    saved_sessions: Vec<(u32, f32)>,
}

impl WindowsAutoDucker {
    pub fn new() -> Self {
        Self {
            saved_sessions: Vec::new(),
        }
    }

    pub fn duck(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if !self.saved_sessions.is_empty() {
                return;
            }
            // Run COM on a dedicated MTA thread so we never alter the Slint/winit STA thread.
            if let Ok(saved) = std::thread::spawn(wasapi::duck_other_sessions).join() {
                self.saved_sessions = saved;
            }
        }
    }

    pub fn restore(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if self.saved_sessions.is_empty() {
                return;
            }
            let to_restore = std::mem::take(&mut self.saved_sessions);
            let _ = std::thread::spawn(move || wasapi::restore_sessions(&to_restore)).join();
        }
    }
}

impl Default for WindowsAutoDucker {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowsAutoDucker {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(target_os = "windows")]
mod wasapi {
    use core::ffi::c_void;
    use std::ptr::null_mut;
    use windows_sys::core::{GUID, HRESULT};
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;

    const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    const IID_IAUDIO_SESSION_MANAGER2: GUID = GUID {
        data1: 0x77AA_99A0,
        data2: 0x1BD6,
        data3: 0x484F,
        data4: [0x8B, 0xC7, 0x2C, 0x65, 0x4C, 0x9A, 0x9B, 0x6F],
    };
    const IID_IAUDIO_SESSION_CONTROL2: GUID = GUID {
        data1: 0xBFB7_FF88,
        data2: 0x7239,
        data3: 0x4FC9,
        data4: [0x8F, 0xA2, 0x07, 0xC9, 0x50, 0xBE, 0x9C, 0x6D],
    };
    const IID_ISIMPLE_AUDIO_VOLUME: GUID = GUID {
        data1: 0x87CE_5498,
        data2: 0x68D6,
        data3: 0x44E5,
        data4: [0x92, 0x15, 0x6D, 0xA4, 0x7E, 0xF8, 0x83, 0xD8],
    };

    const E_RENDER: i32 = 0;
    const E_MULTIMEDIA: i32 = 1;
    const AUDIO_SESSION_STATE_ACTIVE: i32 = 1;

    #[repr(C)]
    struct ComObj {
        vtbl: *const *const c_void,
    }

    unsafe fn vtbl_fn<T: Copy>(obj: *mut c_void, idx: usize) -> T {
        let vtbl = (*(obj as *const ComObj)).vtbl;
        std::mem::transmute_copy(&*vtbl.add(idx))
    }

    unsafe fn com_release(obj: *mut c_void) {
        if !obj.is_null() {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = vtbl_fn(obj, 2);
            release(obj);
        }
    }

    unsafe fn com_qi(obj: *mut c_void, iid: &GUID) -> Option<*mut c_void> {
        let qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
            vtbl_fn(obj, 0);
        let mut out: *mut c_void = null_mut();
        if qi(obj, iid, &mut out) >= 0 && !out.is_null() {
            Some(out)
        } else {
            None
        }
    }

    unsafe fn with_session_enumerator<F: FnOnce(*mut c_void)>(f: F) {
        let hr_init = CoInitializeEx(null_mut(), COINIT_MULTITHREADED as u32);
        let should_uninit = hr_init >= 0;

        let mut enumerator: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_MM_DEVICE_ENUMERATOR,
            null_mut(),
            CLSCTX_ALL,
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut enumerator,
        );
        if hr >= 0 && !enumerator.is_null() {
            let get_default: unsafe extern "system" fn(
                *mut c_void,
                i32,
                i32,
                *mut *mut c_void,
            ) -> HRESULT = vtbl_fn(enumerator, 4);
            let mut device: *mut c_void = null_mut();
            if get_default(enumerator, E_RENDER, E_MULTIMEDIA, &mut device) >= 0
                && !device.is_null()
            {
                let activate: unsafe extern "system" fn(
                    *mut c_void,
                    *const GUID,
                    u32,
                    *mut c_void,
                    *mut *mut c_void,
                ) -> HRESULT = vtbl_fn(device, 3);
                let mut mgr2: *mut c_void = null_mut();
                if activate(
                    device,
                    &IID_IAUDIO_SESSION_MANAGER2,
                    CLSCTX_ALL,
                    null_mut(),
                    &mut mgr2,
                ) >= 0
                    && !mgr2.is_null()
                {
                    let get_sess_enum: unsafe extern "system" fn(
                        *mut c_void,
                        *mut *mut c_void,
                    ) -> HRESULT = vtbl_fn(mgr2, 5);
                    let mut sess_enum: *mut c_void = null_mut();
                    if get_sess_enum(mgr2, &mut sess_enum) >= 0 && !sess_enum.is_null() {
                        f(sess_enum);
                        com_release(sess_enum);
                    }
                    com_release(mgr2);
                }
                com_release(device);
            }
            com_release(enumerator);
        }

        if should_uninit {
            CoUninitialize();
        }
    }

    pub(super) fn duck_other_sessions() -> Vec<(u32, f32)> {
        let mut saved = Vec::new();
        let own_pid = unsafe { GetCurrentProcessId() };
        unsafe {
            with_session_enumerator(|sess_enum| {
                let get_count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
                    vtbl_fn(sess_enum, 3);
                let get_session: unsafe extern "system" fn(
                    *mut c_void,
                    i32,
                    *mut *mut c_void,
                ) -> HRESULT = vtbl_fn(sess_enum, 4);

                let mut count: i32 = 0;
                if get_count(sess_enum, &mut count) < 0 {
                    return;
                }
                for idx in 0..count {
                    let mut ctrl: *mut c_void = null_mut();
                    if get_session(sess_enum, idx, &mut ctrl) < 0 || ctrl.is_null() {
                        continue;
                    }
                    let get_state: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
                        vtbl_fn(ctrl, 3);
                    let mut state: i32 = 0;
                    let is_active =
                        get_state(ctrl, &mut state) >= 0 && state == AUDIO_SESSION_STATE_ACTIVE;
                    if is_active {
                        if let (Some(ctrl2), Some(vol)) = (
                            com_qi(ctrl, &IID_IAUDIO_SESSION_CONTROL2),
                            com_qi(ctrl, &IID_ISIMPLE_AUDIO_VOLUME),
                        ) {
                            let get_pid: unsafe extern "system" fn(
                                *mut c_void,
                                *mut u32,
                            ) -> HRESULT = vtbl_fn(ctrl2, 14);
                            let mut pid: u32 = 0;
                            if get_pid(ctrl2, &mut pid) >= 0 && pid != 0 && pid != own_pid {
                                let get_vol: unsafe extern "system" fn(
                                    *mut c_void,
                                    *mut f32,
                                ) -> HRESULT = vtbl_fn(vol, 4);
                                let set_vol: unsafe extern "system" fn(
                                    *mut c_void,
                                    f32,
                                    *const GUID,
                                ) -> HRESULT = vtbl_fn(vol, 3);
                                let mut orig: f32 = 1.0;
                                if get_vol(vol, &mut orig) >= 0 && orig > 0.08 {
                                    let target = (orig * 0.20).clamp(0.05, orig);
                                    if set_vol(vol, target, std::ptr::null()) >= 0 {
                                        if !saved.iter().any(|(p, _)| *p == pid) {
                                            saved.push((pid, orig));
                                        }
                                    }
                                }
                            }
                            com_release(vol);
                            com_release(ctrl2);
                        }
                    }
                    com_release(ctrl);
                }
            });
        }
        saved
    }

    pub(super) fn restore_sessions(saved: &[(u32, f32)]) {
        if saved.is_empty() {
            return;
        }
        unsafe {
            with_session_enumerator(|sess_enum| {
                let get_count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
                    vtbl_fn(sess_enum, 3);
                let get_session: unsafe extern "system" fn(
                    *mut c_void,
                    i32,
                    *mut *mut c_void,
                ) -> HRESULT = vtbl_fn(sess_enum, 4);

                let mut count: i32 = 0;
                if get_count(sess_enum, &mut count) < 0 {
                    return;
                }
                for idx in 0..count {
                    let mut ctrl: *mut c_void = null_mut();
                    if get_session(sess_enum, idx, &mut ctrl) < 0 || ctrl.is_null() {
                        continue;
                    }
                    if let (Some(ctrl2), Some(vol)) = (
                        com_qi(ctrl, &IID_IAUDIO_SESSION_CONTROL2),
                        com_qi(ctrl, &IID_ISIMPLE_AUDIO_VOLUME),
                    ) {
                        let get_pid: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT =
                            vtbl_fn(ctrl2, 14);
                        let mut pid: u32 = 0;
                        if get_pid(ctrl2, &mut pid) >= 0 {
                            if let Some((_, orig)) = saved.iter().find(|(p, _)| *p == pid) {
                                let set_vol: unsafe extern "system" fn(
                                    *mut c_void,
                                    f32,
                                    *const GUID,
                                ) -> HRESULT = vtbl_fn(vol, 3);
                                let _ = set_vol(vol, orig.clamp(0.0, 1.0), std::ptr::null());
                            }
                        }
                        com_release(vol);
                        com_release(ctrl2);
                    }
                    com_release(ctrl);
                }
            });
        }
    }
}
