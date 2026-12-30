//! Backmux executable. The platform linker supplies the startup code.
//! Exporting the C ABI entry preserves argv bytes, signal dispositions and
//! closed descriptors until Backmux handles them.
extern crate backmux;

mod agy;
mod bar;
mod bar_spot;
mod bar_menu;
#[cfg(unix)]
mod broker_tap;
mod cell;
mod live_rows;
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
pub mod fluitty;
mod fill;
mod fixed_id;
mod float_mgr;
mod float_shelf;
#[cfg(all(not(test), feature = "api-core"))]
mod help;
mod identity;
#[cfg(feature = "ai")]
mod launcher;
mod links;
mod message;
mod receipts;
#[cfg(any(not(feature = "ai"), not(feature = "web"), not(feature = "fx")))]
mod stubs;
mod terminal_messages;
#[cfg(feature = "ai")]
mod todo;
#[cfg(feature = "web")]
mod web_server;
#[cfg(all(not(test), feature = "api-core"))]
mod launch;
#[cfg(all(not(test), feature = "api-core"))]
mod layout;
#[cfg(all(not(test), feature = "api-core"))]
mod log_reader;
#[cfg(all(not(test), feature = "api-core"))]
mod pane_launch;
#[cfg(all(not(test), feature = "api-core"))]
mod process;
mod pty_msg;
mod record_index;
#[cfg(all(not(test), feature = "api-core"))]
mod recordings;
#[cfg(all(not(test), feature = "monty"))]
mod script;
#[cfg(all(not(test), feature = "api-core"))]
mod machines;
mod pipe_lines;
mod prefix_picker;
#[cfg(all(not(test), feature = "api-core"))]
mod settings;
#[cfg(all(not(test), feature = "api-core"))]
mod workspace;
#[cfg(feature = "fx")]
mod watermark;
mod zones;
mod zoom_motion;
mod zoom_peek;
mod viewport;

#[no_mangle]
pub extern "C" fn bm_console_use_fifo() -> bool {
    backmux::api::ConsoleProbe::inspect().uses_fifo()
}

fn password_prompt(question: &[u8]) -> bool {
    question
        .windows(8)
        .any(|word| word.eq_ignore_ascii_case(b"password"))
}

#[cfg(not(test))]
mod entry {
    use libc::{c_char, c_int};
    use std::ffi::CStr;

    extern "C" {
        fn backmux_platform_init_resolver() -> c_int;
        fn backmux_cli_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
        #[cfg(feature = "api-core")]
        fn backmux_show_help(topic: *const c_char) -> c_int;
    }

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
    unsafe extern "C" fn main(argc: c_int, argv: *mut *mut c_char) -> c_int {
        if backmux_platform_init_resolver() != 0 {
            eprintln!("backmux: failed to initialize the static name resolver");
            return 1;
        }
        // SSH_ASKPASS runs before the CLI acquires any other resources.
        let from = libc::getenv(c"BACKMUX_ASKPASS".as_ptr());
        if argc == 2 && !from.is_null() {
            return askpass(from, *argv.add(1));
        }
        // Keep files opened by the CLI from taking a closed standard descriptor.
        for fd in 0..=2 {
            if libc::fcntl(fd, libc::F_GETFD) == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::EBADF)
            {
                let mode = if fd == 0 {
                    libc::O_RDONLY
                } else {
                    libc::O_WRONLY
                };
                let opened = libc::open(c"/dev/null".as_ptr(), mode);
                if opened >= 0 && opened != fd {
                    libc::close(opened);
                }
            }
        }
        backmux::executable::capture_startup_self_bin();
        #[cfg(unix)]
        {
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
        #[cfg(feature = "api-core")]
        {
            if argc == 1
                && CStr::from_ptr(*argv).to_bytes() == backmux::api::launch::WORKER.as_bytes()
            {
                return super::launch::worker();
            }
            #[cfg(feature = "monty")]
            if argc == 1 && CStr::from_ptr(*argv).to_bytes() == backmux::api::script::WORKER.as_bytes() {
                return super::script::worker();
            }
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
            let _ = backmux::web::install_behavior_renderer(super::fluitty::behavior_frame);
        }
        if argc >= 2 {
            let arg = |i| CStr::from_ptr(*argv.add(i)).to_bytes();
            if arg(1) == b"export" {
                if (2..argc as usize).any(|i| matches!(arg(i), b"-h" | b"--help")) {
                    extern "C" { fn backmux_show_help(topic: *const c_char) -> c_int; }
                    return backmux_show_help(*argv.add(1));
                }
                let args: Vec<_> = (2..argc as usize)
                    .map(|i| String::from_utf8_lossy(arg(i)).into_owned())
                    .collect();
                return backmux::export::run_cli(&args).unwrap_or_else(|e| {
                    eprintln!("backmux: {e}");
                    1
                });
            }
            if matches!(arg(1), b"todo" | b"issue" | b"provider" | b"models" | b"api" | b"web" | b"peer" | b"_bmux_relay")
                || (arg(1) == b"acp" && argc >= 3 && arg(2) == b"test")
                || (arg(1) == b"console" && argc >= 3 && arg(2) == b"search")
            {
                #[cfg(not(feature = "api-core"))]
                {
                    let name = String::from_utf8_lossy(arg(1));
                    eprintln!("backmux: '{name}' is not enabled in this build.");
                    return 1;
                }
                #[cfg(feature = "api-core")]
                {
                    let skip_help = arg(1) == b"_bmux_relay"
                        || (arg(1) == b"peer" && argc >= 3 && arg(2) == b"_stdio");
                    if !skip_help
                        && (2..argc as usize)
                            .take_while(|&i| arg(i) != b"--")
                            .any(|i| matches!(arg(i), b"-h" | b"--help"))
                    {
                        return backmux_show_help(*argv.add(1));
                    }
                    let args: Vec<_> = (1..argc as usize)
                        .map(|i| String::from_utf8_lossy(arg(i)).into_owned())
                        .collect();
                    return backmux::bmux::operations::cli(&args).unwrap_or_else(|e| {
                        eprintln!("backmux: {e}");
                        1
                    });
                }
            }
        }
        backmux_cli_main(argc, argv)
    }
}

#[test]
fn askpass_only_answers_password_questions() {
    assert!(password_prompt(b"user@host's PaSsWoRd: "));
    assert!(!password_prompt(b"Enter passphrase for key"));
    assert!(!password_prompt(b"Continue connecting?"));
}
