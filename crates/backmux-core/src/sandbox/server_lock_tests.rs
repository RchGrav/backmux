use super::{run_proxy_server, temp_dir, ProxyServerConfig};
use crate::sandbox::unix_sock::connect_unix_nofollow;
use std::io::Read;
use std::thread;

#[test]
fn second_proxy_failing_lock_does_not_remove_live_sandbox_dir_or_socket() {
    let dir = temp_dir("bm-proxy-lock-own");
    let mut ready1 = [-1i32; 2];
    let mut life1 = [-1i32; 2];
    unsafe {
        assert_eq!(libc::pipe(ready1.as_mut_ptr()), 0);
        assert_eq!(libc::pipe(life1.as_mut_ptr()), 0);
    }

    let dir1 = dir.clone();
    let t1 = thread::spawn(move || {
        run_proxy_server(ProxyServerConfig {
            sandbox_dir: dir1,
            network_name: "locktest".to_string(),
            allow_hosts: vec![],
            ports: vec![],
            allow_loopback: false,
            bind_tcp_proxy: false,
            ready_fd: ready1[1],
            life_fd: life1[0],
        })
        .unwrap();
    });

    let mut b = [0u8; 1];
    unsafe {
        assert_eq!(libc::read(ready1[0], b.as_mut_ptr().cast(), 1), 1);
        libc::close(ready1[0]);
    }
    assert_eq!(b[0], b'R');

    let proxy_sock = dir.join("bridge/proxy.sock");
    let ctl_sock = dir.join("ctl.sock");
    assert!(proxy_sock.exists());
    assert!(ctl_sock.exists());

    // Launch a second proxy against the same sandbox_dir; it must fail the lock
    // and leave the first proxy's folder and sockets completely intact.
    let mut ready2 = [-1i32; 2];
    unsafe {
        assert_eq!(libc::pipe(ready2.as_mut_ptr()), 0);
    }
    let res2 = run_proxy_server(ProxyServerConfig {
        sandbox_dir: dir.clone(),
        network_name: "locktest".to_string(),
        allow_hosts: vec![],
        ports: vec![],
        allow_loopback: false,
        bind_tcp_proxy: false,
        ready_fd: ready2[1],
        life_fd: -1,
    });
    assert!(res2.is_err());
    let mut err_buf = [0u8; 64];
    let n = unsafe { libc::read(ready2[0], err_buf.as_mut_ptr().cast(), err_buf.len()) };
    unsafe {
        libc::close(ready2[0]);
    }
    assert!(n > 0 && err_buf[0] == b'E');

    // First proxy's directory and sockets must still exist and accept connections.
    assert!(dir.is_dir(), "second proxy deleted live sandbox dir");
    assert!(proxy_sock.exists(), "second proxy deleted live proxy.sock");
    assert!(ctl_sock.exists(), "second proxy deleted live ctl.sock");
    let mut ctl = connect_unix_nofollow(&ctl_sock).expect("live ctl.sock should accept");
    let mut dummy = [0u8; 1];
    let _ = ctl.set_read_timeout(Some(std::time::Duration::from_millis(50)));
    let _ = ctl.read(&mut dummy);
    drop(ctl);

    // Shut down the first proxy cleanly; it owns the folder so it removes it.
    unsafe {
        libc::close(life1[1]);
    }
    t1.join().unwrap();
    assert!(!dir.exists(), "owning proxy should clean up on exit");
}
