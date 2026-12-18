use std::{
    fs::OpenOptions,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// The locking mechanism that gives this application ownership of the single-instance mechanic.
/// Once released, the system file that enables applications to respect the single-instance is removed and new instances can establish a lock.
pub struct InstanceLock {
    lock_path: PathBuf,
    stop_signal: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Enum returned when [`InstanceLock::acquire`] does not fail outright (though it may not have acquired the lock).
pub(crate) enum Response {
    /// This is the first instance of the application. The lock was acquired.
    PrimaryInstance(InstanceLock),
    /// This is not the first instance of the application.
    SecondaryInstance,
    /// This instance was unable to notify whatever owns the existing lock. Its unknown if this is the primary instance.
    FailedToContactPrimaryInstance(Error),
}

/// A message sent to an established primary instance of the application through the lock's message channel.
pub(crate) enum Event {
    /// A secondary instance has tried to launch.
    TriggeredBySecondaryInstance,
    /// Something has caused an error to the lock's message channel.
    ListenerStopped {
        lock_path: PathBuf,
        error: std::io::Error,
    },
}

#[derive(thiserror::Error, Debug)]
pub(crate) enum Error {
    #[error(transparent)]
    IO(#[from] std::io::Error),
    #[error(transparent)]
    ParsingPort(std::num::ParseIntError),
}

impl InstanceLock {
    /// Attempts to establish a lock, and therefore ownership over a file at `lock_path`.
    /// If established, the callback will be executed with updates when this app receives messages from other apps or the channel is dropped.
    pub(crate) fn acquire(
        lock_path: PathBuf,
        message_listener: impl Fn(Event) + Send + 'static,
    ) -> Result<Response, Error> {
        // Adapted from: https://github.com/Far-Beyond-Pulsar/WGPUI/commit/05101e3d332b11f753bf88dd7091ff9823614dbd
        // which was born from https://github.com/Far-Beyond-Pulsar/WGPUI/issues/33
        // and adapted from: https://github.com/tauri-apps/plugins-workspace/tree/v2/plugins/single-instance
        // and https://github.com/MegalithOfficial/tauri-plugin-single-window
        let mut has_initiated_retry = false;
        loop {
            let file_result = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path);
            return match file_result {
                Ok(mut lock_file) => {
                    // from docs: Binding with a port number of 0 will request that the OS assigns a port to this listener.
                    let listener = TcpListener::bind(("127.0.0.1", 0))?;
                    let port = listener.local_addr()?.port();
                    writeln!(lock_file, "{port}")?;
                    listener.set_nonblocking(true)?;

                    let stop = Arc::new(AtomicBool::new(false));
                    let thread_stop = stop.clone();
                    let thread_lock_path = lock_path.clone();
                    let listener_thread = std::thread::spawn(move || {
                        while !thread_stop.load(Ordering::SeqCst) {
                            // send_activation causes bytes to be written to the channel, whose port is stored in the file. This reads from the channel to receive activation notices.
                            match listener.accept() {
                                Ok((mut stream, _)) => {
                                    let mut buffer = [0u8; 16];
                                    let _ = stream.read(&mut buffer);
                                    message_listener(Event::TriggeredBySecondaryInstance);
                                }
                                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                                    std::thread::sleep(std::time::Duration::from_millis(50));
                                }
                                Err(err) => {
                                    message_listener(Event::ListenerStopped {
                                        lock_path: thread_lock_path,
                                        error: err,
                                    });
                                    break;
                                }
                            }
                        }
                    });

                    Ok(Response::PrimaryInstance(InstanceLock {
                        lock_path,
                        stop_signal: stop,
                        thread: Some(listener_thread),
                    }))
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    match Self::send_activation(&lock_path) {
                        Ok(()) => Ok(Response::SecondaryInstance),
                        Err(err) => {
                            match has_initiated_retry {
                                // file could be stale (e.g. caller doesnt remove file when application closes, or application closed unexpectedly).
                                // attempt to reacquire the lock.
                                false => {
                                    has_initiated_retry = true;
                                    match std::fs::remove_file(&lock_path) {
                                        Ok(()) => continue, // file was stale, we can retry on the next loop iteration
                                        Err(_err) => Ok(Response::SecondaryInstance),
                                    }
                                }
                                // already retried and we still failed to send activation to whatever currently owns the lock.
                                true => Ok(Response::FailedToContactPrimaryInstance(err)),
                            }
                        }
                    }
                }
                Err(err) => Err(err.into()),
            };
        }
    }

    fn send_activation(lock_path: &Path) -> Result<(), Error> {
        let port_text = std::fs::read_to_string(lock_path)?;
        let port: u16 = port_text
            .trim()
            .parse()
            .map_err(|err| Error::ParsingPort(err))?;

        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.write_all(b"activate")?;
        stream.flush()?;
        Ok(())
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        self.stop_signal.store(true, Ordering::SeqCst);
        if let Some(listener_thread) = self.thread.take() {
            let _ = listener_thread.join();
        }
        let _ = std::fs::remove_file(&self.lock_path);
    }
}
