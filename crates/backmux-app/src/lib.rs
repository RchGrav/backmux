//! Backmux executable. The platform linker supplies the startup code.
//! Exporting the C ABI entry preserves argv bytes, signal dispositions and
//! closed descriptors until Backmux handles them.
extern crate backmux;

mod agy;
mod bar;
mod bar_menu;
mod cell;
mod changes;
mod chat;
mod chat_history;
#[cfg(not(test))]
mod comp_capture;
mod compositor;
mod execution;
mod feedback;
mod fill;
mod fixed_id;
mod float_mgr;
mod float_shelf;
mod help;
mod identity;
mod launcher;
mod links;
mod message;
mod receipts;
mod terminal_messages;
mod todo;
mod web_server;
#[cfg(not(test))]
mod launch;
#[cfg(not(test))]
mod layout;
#[cfg(not(test))]
mod log_reader;
#[cfg(not(test))]
mod pane_launch;
#[cfg(not(test))]
mod process;
mod pty_msg;
#[cfg(not(test))]
mod recordings;
#[cfg(not(test))]
mod script;
#[cfg(not(test))]
mod machines;
mod pipe_lines;
#[cfg(not(test))]
mod settings;
#[cfg(not(test))]
mod workspace;
mod watermark;
mod zones;
mod zoom_peek;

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
        fn backmux_cli_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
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
        backmux::bmux::operations::cli(&args).unwrap_or_else(|e| {
            eprintln!("backmux: {e}");
            1
        })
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
        if argc == 1
            && CStr::from_ptr(*argv).to_bytes() == backmux::api::launch::WORKER.as_bytes()
        {
            return super::launch::worker();
        }
        if argc == 1 && CStr::from_ptr(*argv).to_bytes() == backmux::api::script::WORKER.as_bytes() {
            return super::script::worker();
        }
        let _ = backmux::api::script::install_worker(super::script::start);
        let _ = backmux::api::launch::install_worker(super::launch::start);
        let _ = backmux::api::install_command_help(super::help::command);
        let _ = backmux::api::install_process_source(&super::process::Processes);
        let _ = backmux::api::install_peer_resolver(super::machines::peer);
        let _ = backmux::api::install_transport_resolver(super::machines::transport);
        let _ = backmux::api::install_machine_service(super::machines::apply);
        let _ = backmux::api::install_settings_service(super::settings::apply);
        let _ = backmux::api::install_layout_editor(super::layout::edit);
        let _ = backmux::api::install_layout_list(super::workspace::list_layouts);
        let _ = backmux::api::install_layout_reader(super::workspace::read_layout);
        let _ = backmux::api::install_linked_holder(super::workspace::linked_holder);
        let _ = backmux::api::install_workspace_exchange(super::workspace::exchange);
        let _ = backmux::api::install_log_reader(super::log_reader::open);
        let _ = backmux::api::install_renderer(super::recordings::render);
        if argc >= 2 {
            let arg = |i| CStr::from_ptr(*argv.add(i)).to_bytes();
            if matches!(arg(1), b"todo" | b"issue" | b"provider" | b"models" | b"api" | b"web" | b"_bmux_relay")
                || (arg(1) == b"acp" && argc >= 3 && arg(2) == b"test")
            {
                if arg(1) != b"_bmux_relay"
                    && (2..argc as usize).any(|i| matches!(arg(i), b"-h" | b"--help"))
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
        backmux_cli_main(argc, argv)
    }
}

#[test]
fn askpass_only_answers_password_questions() {
    assert!(password_prompt(b"user@host's PaSsWoRd: "));
    assert!(!password_prompt(b"Enter passphrase for key"));
    assert!(!password_prompt(b"Continue connecting?"));
}
