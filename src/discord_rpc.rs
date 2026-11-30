//! Discord Social SDK Rich Presence integration (`RustudioAndroid - <Place Name>`).
//!
//! On Android, dynamically loads `libdiscord_partner_sdk.so` (bundled from the
//! Discord Social SDK AAR) via `dlopen`/`dlsym` using the pure C ABI from
//! `cdiscord.h`, so desktop builds and `cargo check` have zero link-time
//! dependency on the proprietary binary.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Public Discord Application ID for Rustudio Android.
pub const DISCORD_APP_ID: u64 = 1576945794349662238;

const CALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[cfg(target_os = "android")]
mod ffi {
    use std::ffi::{c_char, c_void};

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct DiscordString {
        pub ptr: *mut u8,
        pub size: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct DiscordClient {
        pub opaque: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct DiscordActivity {
        pub opaque: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct DiscordActivityTimestamps {
        pub opaque: *mut c_void,
    }

    #[repr(C)]
    pub struct DiscordClientResult {
        pub opaque: *mut c_void,
    }

    pub type FreeFn = Option<unsafe extern "C" fn(*mut c_void)>;
    pub type UpdateRichPresenceCb =
        Option<unsafe extern "C" fn(*mut DiscordClientResult, *mut c_void)>;

    pub const ACTIVITY_TYPE_PLAYING: i32 = 0;

    pub struct Lib {
        _handle: *mut c_void,
        pub run_callbacks: unsafe extern "C" fn(),
        pub client_init: unsafe extern "C" fn(*mut DiscordClient),
        pub client_drop: unsafe extern "C" fn(*mut DiscordClient),
        pub client_set_app_id: unsafe extern "C" fn(*mut DiscordClient, u64),
        pub client_update_rp: unsafe extern "C" fn(
            *mut DiscordClient,
            *mut DiscordActivity,
            UpdateRichPresenceCb,
            FreeFn,
            *mut c_void,
        ),
        pub client_clear_rp: unsafe extern "C" fn(*mut DiscordClient),
        pub activity_init: unsafe extern "C" fn(*mut DiscordActivity),
        pub activity_drop: unsafe extern "C" fn(*mut DiscordActivity),
        pub activity_set_type: unsafe extern "C" fn(*mut DiscordActivity, i32),
        pub activity_set_state: unsafe extern "C" fn(*mut DiscordActivity, *mut DiscordString),
        pub activity_set_details: unsafe extern "C" fn(*mut DiscordActivity, *mut DiscordString),
        pub activity_set_timestamps:
            unsafe extern "C" fn(*mut DiscordActivity, *mut DiscordActivityTimestamps),
        pub timestamps_init: unsafe extern "C" fn(*mut DiscordActivityTimestamps),
        pub timestamps_drop: unsafe extern "C" fn(*mut DiscordActivityTimestamps),
        pub timestamps_set_start: unsafe extern "C" fn(*mut DiscordActivityTimestamps, u64),
        pub result_successful: Option<unsafe extern "C" fn(*mut DiscordClientResult) -> bool>,
    }

    // SAFETY: Discord Social SDK client is driven strictly from the UI thread in RustudioApp.
    unsafe impl Send for Lib {}

    unsafe fn sym<T>(handle: *mut c_void, name: &[u8]) -> Option<T> {
        let ptr = libc::dlsym(handle, name.as_ptr() as *const c_char);
        if ptr.is_null() {
            log::warn!(
                "discord_rpc: missing symbol {}",
                String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
            );
            None
        } else {
            Some(std::mem::transmute_copy(&ptr))
        }
    }

    impl Lib {
        pub fn load() -> Option<Self> {
            unsafe {
                let handle = libc::dlopen(
                    b"libdiscord_partner_sdk.so\0".as_ptr() as *const c_char,
                    libc::RTLD_NOW | libc::RTLD_GLOBAL,
                );
                if handle.is_null() {
                    log::info!("discord_rpc: libdiscord_partner_sdk.so not available");
                    return None;
                }
                Some(Self {
                    _handle: handle,
                    run_callbacks: sym(handle, b"Discord_RunCallbacks\0")?,
                    client_init: sym(handle, b"Discord_Client_Init\0")?,
                    client_drop: sym(handle, b"Discord_Client_Drop\0")?,
                    client_set_app_id: sym(handle, b"Discord_Client_SetApplicationId\0")?,
                    client_update_rp: sym(handle, b"Discord_Client_UpdateRichPresence\0")?,
                    client_clear_rp: sym(handle, b"Discord_Client_ClearRichPresence\0")?,
                    activity_init: sym(handle, b"Discord_Activity_Init\0")?,
                    activity_drop: sym(handle, b"Discord_Activity_Drop\0")?,
                    activity_set_type: sym(handle, b"Discord_Activity_SetType\0")?,
                    activity_set_state: sym(handle, b"Discord_Activity_SetState\0")?,
                    activity_set_details: sym(handle, b"Discord_Activity_SetDetails\0")?,
                    activity_set_timestamps: sym(handle, b"Discord_Activity_SetTimestamps\0")?,
                    timestamps_init: sym(handle, b"Discord_ActivityTimestamps_Init\0")?,
                    timestamps_drop: sym(handle, b"Discord_ActivityTimestamps_Drop\0")?,
                    timestamps_set_start: sym(handle, b"Discord_ActivityTimestamps_SetStart\0")?,
                    result_successful: sym(handle, b"Discord_ClientResult_Successful\0"),
                })
            }
        }
    }

    pub unsafe extern "C" fn on_update_rp(
        result: *mut DiscordClientResult,
        user_data: *mut c_void,
    ) {
        if result.is_null() || user_data.is_null() {
            return;
        }
        let check: unsafe extern "C" fn(*mut DiscordClientResult) -> bool =
            std::mem::transmute(user_data);
        if check(result) {
            log::debug!("discord_rpc: Rich Presence updated");
        } else {
            log::debug!("discord_rpc: Rich Presence update returned non-success");
        }
    }
}

pub struct DiscordRpc {
    #[cfg(target_os = "android")]
    lib: Option<ffi::Lib>,
    #[cfg(target_os = "android")]
    client: Option<ffi::DiscordClient>,
    #[cfg(target_os = "android")]
    load_attempted: bool,
    active: bool,
    last_details: String,
    last_state: String,
    last_poll: Instant,
    #[allow(dead_code)]
    session_start_ms: u64,
}

impl Default for DiscordRpc {
    fn default() -> Self {
        let start_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            #[cfg(target_os = "android")]
            lib: None,
            #[cfg(target_os = "android")]
            client: None,
            #[cfg(target_os = "android")]
            load_attempted: false,
            active: false,
            last_details: String::new(),
            last_state: String::new(),
            last_poll: Instant::now(),
            session_start_ms: start_ms,
        }
    }
}

impl DiscordRpc {
    /// Drives callbacks at a low rate (~4 Hz) and pushes Rich Presence updates
    /// whenever `enabled` or the active project name changes.
    pub fn tick(&mut self, enabled: bool, place_name: Option<&str>) {
        if !enabled {
            if self.active {
                self.clear();
            }
            return;
        }

        let details = match place_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => {
                let mut s = format!("Editing {name}");
                if s.len() > 120 {
                    s.truncate(120);
                }
                s
            }
            None => "Browsing Start Page".to_string(),
        };
        let state = "RustudioAndroid".to_string();

        #[cfg(target_os = "android")]
        {
            if !self.load_attempted {
                self.load_attempted = true;
                self.lib = ffi::Lib::load();
            }
            let Some(lib) = self.lib.as_ref() else {
                return;
            };
            if self.client.is_none() {
                let mut client = ffi::DiscordClient {
                    opaque: std::ptr::null_mut(),
                };
                unsafe {
                    (lib.client_init)(&mut client);
                    (lib.client_set_app_id)(&mut client, DISCORD_APP_ID);
                }
                self.client = Some(client);
                self.last_details.clear();
                self.last_state.clear();
                log::info!("discord_rpc: initialized client for app {DISCORD_APP_ID}");
            }
            if let Some(client) = self.client.as_mut() {
                if !self.active || self.last_details != details || self.last_state != state {
                    self.last_details = details.clone();
                    self.last_state = state.clone();
                    self.active = true;
                    unsafe {
                        let mut act = ffi::DiscordActivity {
                            opaque: std::ptr::null_mut(),
                        };
                        (lib.activity_init)(&mut act);
                        (lib.activity_set_type)(&mut act, ffi::ACTIVITY_TYPE_PLAYING);

                        let mut details_bytes = details.into_bytes();
                        let mut details_str = ffi::DiscordString {
                            ptr: details_bytes.as_mut_ptr(),
                            size: details_bytes.len(),
                        };
                        (lib.activity_set_details)(&mut act, &mut details_str);

                        let mut state_bytes = state.into_bytes();
                        let mut state_str = ffi::DiscordString {
                            ptr: state_bytes.as_mut_ptr(),
                            size: state_bytes.len(),
                        };
                        (lib.activity_set_state)(&mut act, &mut state_str);

                        let mut ts = ffi::DiscordActivityTimestamps {
                            opaque: std::ptr::null_mut(),
                        };
                        (lib.timestamps_init)(&mut ts);
                        (lib.timestamps_set_start)(&mut ts, self.session_start_ms);
                        (lib.activity_set_timestamps)(&mut act, &mut ts);
                        (lib.timestamps_drop)(&mut ts);

                        let (cb, ud): (ffi::UpdateRichPresenceCb, *mut std::ffi::c_void) =
                            match lib.result_successful {
                                Some(fn_ptr) => (
                                    Some(ffi::on_update_rp),
                                    fn_ptr as *const () as *mut std::ffi::c_void,
                                ),
                                None => (None, std::ptr::null_mut()),
                            };
                        (lib.client_update_rp)(client, &mut act, cb, None, ud);
                        (lib.activity_drop)(&mut act);
                    }
                }
                if self.last_poll.elapsed() >= CALLBACK_POLL_INTERVAL {
                    self.last_poll = Instant::now();
                    unsafe {
                        (lib.run_callbacks)();
                    }
                }
            }
        }

        #[cfg(not(target_os = "android"))]
        {
            if !self.active || self.last_details != details || self.last_state != state {
                self.last_details = details;
                self.last_state = state;
                self.active = true;
            }
            if self.last_poll.elapsed() >= CALLBACK_POLL_INTERVAL {
                self.last_poll = Instant::now();
            }
        }
    }

    pub fn clear(&mut self) {
        self.active = false;
        self.last_details.clear();
        self.last_state.clear();
        #[cfg(target_os = "android")]
        if let (Some(lib), Some(client)) = (self.lib.as_ref(), self.client.as_mut()) {
            unsafe {
                (lib.client_clear_rp)(client);
                (lib.run_callbacks)();
            }
        }
    }
}

impl Drop for DiscordRpc {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        if let (Some(lib), Some(mut client)) = (self.lib.as_ref(), self.client.take()) {
            unsafe {
                if self.active {
                    (lib.client_clear_rp)(&mut client);
                }
                (lib.client_drop)(&mut client);
            }
        }
    }
}
