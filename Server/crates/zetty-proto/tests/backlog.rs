//! A socket whose server has stopped accepting (a holder stopped with
//! SIGSTOP) fills its listen queue: connections closed before they were
//! accepted keep their place. On Linux a blocking connect to it then waits
//! for room for ever; a connect must give up within its caller's timeout.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use zetty_proto::client::Conn;

#[test]
fn a_connect_to_a_full_queue_gives_up_in_time() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("s.sock");
    let listener = UnixListener::bind(&path).unwrap();
    // SAFETY: listen again on our own socket, with the smallest queue.
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
    // Fill the queue with connections closed before any is accepted,
    // each made without blocking (a blocking one would wait on Linux).
    for _ in 0..64 {
        // SAFETY: a fresh socket of ours, closed before the next.
        let connected = unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            let mut addr: libc::sockaddr_un = std::mem::zeroed();
            addr.sun_family = libc::AF_UNIX as _;
            for (i, b) in path.as_os_str().as_encoded_bytes().iter().enumerate() {
                addr.sun_path[i] = *b as _;
            }
            let r = libc::connect(
                fd,
                (&raw const addr).cast(),
                std::mem::size_of::<libc::sockaddr_un>() as _,
            );
            libc::close(fd);
            r == 0
        };
        if !connected {
            break;
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let p = path.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        let r = Conn::connect_within(&p, "t", Duration::from_secs(1));
        let _ = tx.send((r.is_err(), start.elapsed()));
    });
    let (failed, took) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the connect still waits after 10 s");
    assert!(failed);
    assert!(took < Duration::from_secs(5), "{took:?}");
    drop(listener);
}
