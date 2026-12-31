//! Backmux executable. Blood (`blood/cabi/src/entry.blood`) owns `main` and
//! core state machines; this crate supplies the Rust host callbacks, C ABI
//! integration glue, and unit tests exercising the Blood exports.
extern crate backmux;

mod agy;
mod bar;
mod bar_menu;
mod bar_spot;
mod blood_abi;
#[cfg(unix)]
mod broker_tap;
mod cell;
#[cfg(feature = "ai")]
mod changes;
mod chat;
mod chat_history;
mod clipboard;
#[cfg(not(test))]
mod comp_capture;
mod compositor;
mod execution;
mod features;
mod feedback;
mod fill;
mod float_mgr;
mod float_shelf;
pub mod fluitty;
#[cfg(feature = "api-core")]
mod help;
mod identity;
#[cfg(all(not(test), feature = "api-core"))]
mod launch;
#[cfg(feature = "ai")]
mod launcher;
#[cfg(all(not(test), feature = "api-core"))]
mod layout;
mod links;
mod live_rows;
#[cfg(all(not(test), feature = "api-core"))]
mod log_reader;
#[cfg(all(not(test), feature = "api-core"))]
mod machines;
mod message;
#[cfg(all(not(test), feature = "api-core"))]
mod pane_launch;
mod pipe_lines;
mod prefix_picker;
#[cfg(all(not(test), feature = "api-core"))]
mod process;
mod pty_msg;
mod receipts;
mod record_index;
#[cfg(all(not(test), feature = "api-core"))]
mod recordings;
#[cfg(all(not(test), feature = "monty"))]
mod script;
#[cfg(all(not(test), feature = "api-core"))]
mod settings;
#[cfg(any(not(feature = "ai"), not(feature = "web"), not(feature = "fx")))]
mod stubs;
mod terminal_messages;
#[cfg(feature = "ai")]
mod todo;
mod viewport;
#[cfg(feature = "fx")]
mod watermark;
#[cfg(feature = "web")]
mod web_server;
#[cfg(all(not(test), feature = "api-core"))]
mod workspace;
mod zones;
mod zoom_motion;
mod zoom_peek;

#[no_mangle]
pub extern "C" fn bm_console_use_fifo() -> bool {
    backmux::api::ConsoleProbe::inspect().uses_fifo()
}

fn password_prompt(question: &[u8]) -> bool {
    unsafe { blood_abi::bm_blood_password_prompt(question.as_ptr(), question.len()) }
}

mod entry {
    use libc::{c_char, c_int};
    use std::ffi::CStr;

    const RC_SHOW_HELP: c_int = 1000;

    #[no_mangle]
    pub unsafe extern "C" fn bm_cli_operation(
        verb: *const c_char,
        argc: c_int,
        argv: *const *mut c_char,
    ) -> c_int {
        if verb.is_null() || (argc > 0 && argv.is_null()) {
            return 1;
        }
        let verb_bytes = CStr::from_ptr(verb).to_bytes();
        let mut args = Vec::with_capacity(1 + argc.max(0) as usize);
        args.push(String::from_utf8_lossy(verb_bytes).into_owned());
        for i in 0..argc.max(0) as usize {
            let ptr = *argv.add(i);
            if !ptr.is_null() {
                args.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
            }
        }
        if verb_bytes != b"_bmux_relay"
            && args[1..].iter().any(|a| a == "-h" || a == "--help")
        {
            return RC_SHOW_HELP;
        }
        #[cfg(unix)]
        if verb_bytes == b"holder" {
            return backmux::holder::cli::run_cli(&args[1..]).unwrap_or_else(|e| {
                eprintln!("backmux: {e}");
                1
            });
        }
        #[cfg(unix)]
        if verb_bytes == b"export" {
            return backmux::export::run_cli(&args[1..]).unwrap_or_else(|e| {
                eprintln!("backmux: {e}");
                1
            });
        }
        #[cfg(feature = "api-core")]
        {
            backmux::bmux::operations::cli(&args).unwrap_or_else(|e| {
                eprintln!("backmux: {e}");
                1
            })
        }
        #[cfg(not(feature = "api-core"))]
        {
            let name = args.first().map_or("operation", String::as_str);
            eprintln!("backmux: '{name}' is not enabled in this build.");
            1
        }
    }

    unsafe fn askpass(path: *const c_char, question: *const c_char) -> c_int {
        if !super::password_prompt(CStr::from_ptr(question).to_bytes()) {
            return 1;
        }
        let fd = libc::open(path, libc::O_RDONLY | libc::O_NOFOLLOW);
        if fd < 0 {
            return 1;
        }
        let mut password = [0u8; 256];
        let n = libc::read(fd, password.as_mut_ptr().cast(), password.len() - 1);
        libc::close(fd);
        if n < 0 {
            return 1;
        }
        libc::puts(password.as_ptr().cast());
        0
    }

    #[no_mangle]
    pub unsafe extern "C" fn bm_rust_try_askpass(argc: c_int, argv_raw: u64) -> c_int {
        let from = libc::getenv(c"BACKMUX_ASKPASS".as_ptr());
        if argc == 2 && !from.is_null() && argv_raw != 0 {
            let argv = argv_raw as *mut *mut c_char;
            return askpass(from, *argv.add(1));
        }
        -1
    }

    #[no_mangle]
    pub unsafe extern "C" fn bm_rust_sanitize_stdio_and_locale() {
        for fd in 0..=2 {
            if libc::fcntl(fd, libc::F_GETFD) == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::EBADF)
            {
                let mode = if fd == 0 { libc::O_RDONLY } else { libc::O_WRONLY };
                let opened = libc::open(c"/dev/null".as_ptr(), mode);
                if opened >= 0 && opened != fd {
                    libc::close(opened);
                }
            }
        }
        #[cfg(unix)]
        for loc in [c"C.UTF-8", c"UTF-8", c"en_US.UTF-8", c""] {
            let p = libc::setlocale(libc::LC_CTYPE, loc.as_ptr());
            if !p.is_null() {
                let cs = libc::nl_langinfo(libc::CODESET);
                if !cs.is_null()
                    && CStr::from_ptr(cs)
                        .to_bytes()
                        .eq_ignore_ascii_case(b"UTF-8")
                {
                    break;
                }
            }
        }
    }

    #[no_mangle]
    pub extern "C" fn bm_rust_capture_self_bin() {
        backmux::executable::capture_startup_self_bin();
    }

    #[no_mangle]
    pub unsafe extern "C" fn bm_rust_try_worker(argc: c_int, argv_raw: u64) -> c_int {
        #[cfg(all(not(test), feature = "api-core"))]
        if argc == 1 && argv_raw != 0 {
            let argv = argv_raw as *mut *mut c_char;
            let arg0 = CStr::from_ptr(*argv).to_bytes();
            if arg0 == backmux::api::launch::WORKER.as_bytes() {
                return super::launch::worker();
            }
            #[cfg(feature = "monty")]
            if arg0 == backmux::api::script::WORKER.as_bytes() {
                return super::script::worker();
            }
        }
        let _ = (argc, argv_raw);
        -1
    }

    #[no_mangle]
    pub extern "C" fn bm_rust_init_services() {
        #[cfg(all(not(test), feature = "api-core"))]
        {
            #[cfg(feature = "monty")]
            let _ = backmux::api::script::install_worker(super::script::start);
            let _ = backmux::api::launch::install_worker(super::launch::start);
            let _ = backmux::api::install_command_help(super::help::command);
            let _ = backmux::api::install_process_source(&super::process::Processes);
            let _ = backmux::api::install_peer_resolver(super::machines::peer);
            let _ = backmux::api::install_machine_service(super::machines::apply);
            let _ = backmux::api::install_settings_service(super::settings::apply);
            let _ = backmux::api::install_layout_editor(super::layout::edit);
            let _ = backmux::api::install_layout_list(super::workspace::list_layouts);
            let _ = backmux::api::install_layout_reader(super::workspace::read_layout);
            let _ = backmux::api::install_linked_holder(super::workspace::linked_holder);
            let _ = backmux::api::install_workspace_exchange(super::workspace::exchange);
            let _ = backmux::api::install_log_reader(super::log_reader::open);
            let _ = backmux::api::install_renderer(super::recordings::render);
            #[cfg(all(feature = "web", feature = "fx"))]
            let _ = backmux::web::install_behavior_renderer(super::fluitty::render_archive);
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn bm_rust_run_export_cli(argc: c_int, argv_raw: u64) -> c_int {
        if argc < 2 || argv_raw == 0 {
            return 1;
        }
        let argv = argv_raw as *mut *mut c_char;
        let args: Vec<_> = (2..argc as usize)
            .map(|i| CStr::from_ptr(*argv.add(i)).to_string_lossy().into_owned())
            .collect();
        backmux::export::run_cli(&args).unwrap_or_else(|e| {
            eprintln!("backmux: {e}");
            1
        })
    }

    #[no_mangle]
    pub unsafe extern "C" fn bm_rust_run_operations_cli(argc: c_int, argv_raw: u64) -> c_int {
        if argc < 2 || argv_raw == 0 {
            return 1;
        }
        let argv = argv_raw as *mut *mut c_char;
        #[cfg(not(feature = "api-core"))]
        {
            let name = CStr::from_ptr(*argv.add(1)).to_string_lossy();
            eprintln!("backmux: '{name}' is not enabled in this build.");
            1
        }
        #[cfg(feature = "api-core")]
        {
            let args: Vec<_> = (1..argc as usize)
                .map(|i| CStr::from_ptr(*argv.add(i)).to_string_lossy().into_owned())
                .collect();
            backmux::bmux::operations::cli(&args).unwrap_or_else(|e| {
                eprintln!("backmux: {e}");
                1
            })
        }
    }

    /// Executable entry point: activates Blood VT and delegates immediately to Blood's `bm_blood_main`.
    #[cfg(not(test))]
    #[no_mangle]
    unsafe extern "C" fn main(argc: c_int, argv: *mut *mut c_char) -> c_int {
        extern "C" {
            fn backmux_platform_init_resolver() -> c_int;
            fn backmux_cli_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
            fn backmux_show_help(topic: *const c_char) -> c_int;
            fn backmux_screen_enable_blood_vt();
        }
        backmux_screen_enable_blood_vt();
        let host = super::blood_abi::BmHostFns {
            init_resolver: backmux_platform_init_resolver as *const () as usize as u64,
            cli_main: backmux_cli_main as *const () as usize as u64,
            show_help: backmux_show_help as *const () as usize as u64,
            sanitize_stdio_and_locale: bm_rust_sanitize_stdio_and_locale as *const () as usize as u64,
            capture_self_bin: bm_rust_capture_self_bin as *const () as usize as u64,
            init_services: bm_rust_init_services as *const () as usize as u64,
            try_askpass: bm_rust_try_askpass as *const () as usize as u64,
            try_worker: bm_rust_try_worker as *const () as usize as u64,
            run_export: bm_rust_run_export_cli as *const () as usize as u64,
            run_operations: bm_rust_run_operations_cli as *const () as usize as u64,
        };
        super::blood_abi::bm_blood_main(argc, argv as usize as u64, &host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn askpass_only_answers_password_questions() {
        assert!(password_prompt(b"user@host's PaSsWoRd: "));
        assert!(!password_prompt(b"Enter passphrase for key"));
        assert!(!password_prompt(b"Continue connecting?"));
    }

    #[test]
    fn blood_bt_selftest_and_vault_roundtrip() {
        let mut beat = 0u64;
        assert_eq!(unsafe { blood_abi::bm_blood_bt_selftest(&mut beat) }, 0);
        assert_eq!(beat, 1_382_400);

        let mid = b"test-machine-id-0123456789abcdef";
        let user = b"rich";
        let salt = [7u8; 16];
        let nonce = [9u8; 24];
        let pt = b"sk-ant-api03-super-secret-token";
        let mut blob = [0u8; 256];
        let mut blob_len = 0u64;
        let rc = unsafe {
            blood_abi::bm_blood_vault_seal(
                mid.as_ptr(),
                mid.len(),
                501,
                user.as_ptr(),
                user.len(),
                salt.as_ptr(),
                salt.len(),
                nonce.as_ptr(),
                nonce.len(),
                pt.as_ptr(),
                pt.len(),
                blob.as_mut_ptr(),
                blob.len(),
                &mut blob_len,
            )
        };
        assert_eq!(rc, 0);
        assert_eq!(&blob[..4], b"BMV1");

        let mut out = [0u8; 256];
        let mut out_len = 0u64;
        let rc_open = unsafe {
            blood_abi::bm_blood_vault_open(
                mid.as_ptr(),
                mid.len(),
                501,
                user.as_ptr(),
                user.len(),
                blob.as_ptr(),
                blob_len as usize,
                out.as_mut_ptr(),
                out.len(),
                &mut out_len,
            )
        };
        assert_eq!(rc_open, 0);
        assert_eq!(&out[..out_len as usize], pt);
    }
}
