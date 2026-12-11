//! `retry_accept`: which accept errors are retried at once, and how long the
//! others wait before the listeners are polled again.
use super::retry_accept;
use std::io;
use std::time::{Duration, Instant};

#[test]
fn a_hung_up_client_or_a_signal_is_retried_at_once() {
    let start = Instant::now();
    assert!(retry_accept(&io::Error::from_raw_os_error(libc::ECONNABORTED), -1));
    assert!(retry_accept(&io::Error::from_raw_os_error(libc::EPROTO), -1));
    assert!(retry_accept(&io::Error::from(io::ErrorKind::Interrupted), -1));
    assert!(start.elapsed() < Duration::from_millis(20), "took {:?}", start.elapsed());
}

#[test]
fn out_of_descriptors_waits_50_ms_or_until_the_life_pipe_closes() {
    let start = Instant::now();
    assert!(!retry_accept(&io::Error::from_raw_os_error(libc::EMFILE), -1));
    assert!(start.elapsed() >= Duration::from_millis(45), "took {:?}", start.elapsed());

    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: fds is a two-element array for pipe(2).
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: fds[1] is the write end just created; closing it ends the sandbox's life.
    unsafe { libc::close(fds[1]) };
    let start = Instant::now();
    assert!(!retry_accept(&io::Error::from_raw_os_error(libc::ENFILE), fds[0]));
    assert!(start.elapsed() < Duration::from_millis(20), "took {:?}", start.elapsed());
    // SAFETY: fds[0] is the read end created above.
    unsafe { libc::close(fds[0]) };
}
