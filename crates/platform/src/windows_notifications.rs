#[cfg(target_os = "windows")]
use crate::windows_tray::show_tray_balloon;

/// Ensures `voicenote://` protocol is registered under HKCU so Windows Toast buttons
/// (`voicenote://complete/<id>`, `voicenote://snooze/<id>`) route back to VoiceNote.
#[cfg(target_os = "windows")]
fn ensure_hkcu_protocol_registered() {
    use crate::windows_sys_ops::to_wide;
    use std::ptr::null_mut;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let exe_str = exe.display().to_string();

        let set_sz = |subkey: &str, name: Option<&str>, val: &str| {
            let sub_w = to_wide(subkey);
            let mut hkey: HKEY = null_mut();
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    sub_w.as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    std::ptr::null(),
                    &mut hkey,
                    null_mut(),
                )
            };
            if rc != ERROR_SUCCESS {
                return;
            }
            let name_w = name.map(to_wide);
            let name_ptr = name_w.as_ref().map(|w| w.as_ptr()).unwrap_or(std::ptr::null());
            let val_w = to_wide(val);
            unsafe {
                let _ = RegSetValueExW(
                    hkey,
                    name_ptr,
                    0,
                    REG_SZ,
                    val_w.as_ptr().cast(),
                    (val_w.len() * 2) as u32,
                );
                RegCloseKey(hkey);
            }
        };

        set_sz("Software\\Classes\\voicenote", None, "URL:VoiceNote Protocol");
        set_sz("Software\\Classes\\voicenote", Some("URL Protocol"), "");
        set_sz(
            "Software\\Classes\\voicenote\\DefaultIcon",
            None,
            &format!("\"{exe_str}\",0"),
        );
        set_sz(
            "Software\\Classes\\voicenote\\shell\\open\\command",
            None,
            &format!("\"{exe_str}\" \"%1\""),
        );
    });
}

/// Posts a Windows notification respecting delivery mode (`overlay`, `system`, `both`), sound, and timeout.
pub fn show_windows_notification_with_options(
    title: &str,
    body: &str,
    note_id: &str,
    is_todo: bool,
    opts: &crate::NotificationOptions,
) {
    #[cfg(target_os = "windows")]
    {
        let use_overlay = opts.delivery_mode != "system";
        let use_system = opts.delivery_mode == "system" || opts.delivery_mode == "both";

        if use_overlay {
            crate::windows_overlay_toast::show_windows_overlay_toast(
                title, body, note_id, is_todo, opts,
            );
        }
        if use_system {
            dispatch_windows_system_toast(title, body, note_id, is_todo, opts.sound_enabled);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, body, note_id, is_todo, opts);
    }
}

/// Posts a Windows OS notification visible above all windows using default overlay+toast options.
pub fn show_windows_os_notification(title: &str, body: &str, note_id: &str, is_todo: bool) {
    let opts = crate::NotificationOptions::default();
    show_windows_notification_with_options(title, body, note_id, is_todo, &opts);
}

#[cfg(target_os = "windows")]
fn dispatch_windows_system_toast(
    title: &str,
    body: &str,
    note_id: &str,
    is_todo: bool,
    sound_enabled: bool,
) {
    ensure_hkcu_protocol_registered();
    show_tray_balloon(title, body);

    let title_owned = xml_escape(title);
    let body_owned = xml_escape(body);
    let nid = note_id.trim().to_string();
    let _ = std::thread::Builder::new()
        .name("voicenote-win-toast".into())
        .spawn(move || {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;

            let actions_xml = if is_todo && !nid.is_empty() {
                format!(
                    "<actions>\
                       <action content=\"Выполнить\" arguments=\"voicenote://complete/{nid}\" activationType=\"protocol\"/>\
                       <action content=\"Отложить 15м\" arguments=\"voicenote://snooze/{nid}\" activationType=\"protocol\"/>\
                     </actions>"
                )
            } else {
                String::new()
            };
            let audio_xml = if sound_enabled {
                ""
            } else {
                "<audio silent=\"true\"/>"
            };

            let xml = format!(
                "<toast launch=\"voicenote://focus\" activationType=\"protocol\">\
                   <visual><binding template=\"ToastGeneric\">\
                     <text>{title_owned}</text>\
                     <text>{body_owned}</text>\
                   </binding></visual>\
                   {audio_xml}\
                   {actions_xml}\
                 </toast>"
            );
            let xml_esc = xml.replace('\'', "''");
            let ps_script = format!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
                 [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
                 $doc = New-Object Windows.Data.Xml.Dom.XmlDocument; \
                 $doc.LoadXml('{xml_esc}'); \
                 $toast = [Windows.UI.Notifications.ToastNotification]::new($doc); \
                 $aumid = '{{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}}\\WindowsPowerShell\\v1.0\\powershell.exe'; \
                 [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($aumid).Show($toast)"
            );

            let _ = std::process::Command::new("powershell.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &ps_script,
                ])
                .output();
        });
}

#[cfg(target_os = "windows")]
fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
