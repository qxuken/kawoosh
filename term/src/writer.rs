//! ConPTY can block an input write indefinitely while a program prints
//! queries without reading the replies. Keep a single ordered writer off
//! the frame thread. Never hold the queue lock across a pipe operation.

// Pasted or typed bytes may be private. Use the same best-effort wipe as
// text_buffer::wipe on delivery, on a broken pipe and on cancellation.
#[derive(Default)]
pub(super) struct Batch(pub(super) Vec<u8>);

impl Drop for Batch {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(windows)]
pub(super) use conpty::ConPtyWriter;

#[cfg(any(windows, test))]
mod conpty {
    use super::Batch;
    use std::io::{self, Write};
    use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
    use std::sync::{Arc, Mutex};

    // At most one pending batch and one batch being written. Leave room for
    // keys and pastes even if a program asks for a flood of terminal reports.
    const REPLY_LIMIT: usize = 64 * 1024;
    const INPUT_LIMIT: usize = 8 * 1024 * 1024;

    pub(crate) struct ConPtyWriter {
        pending: Arc<Mutex<Batch>>,
        wake: SyncSender<()>,
    }

    impl ConPtyWriter {
        pub(crate) fn new(mut writer: impl Write + Send + 'static) -> io::Result<Self> {
            let pending = Arc::new(Mutex::new(Batch::default()));
            let queue = Arc::downgrade(&pending);
            let (wake, ready) = sync_channel(1);
            std::thread::Builder::new()
                .name("conpty-input".into())
                .spawn(move || {
                    while ready.recv().is_ok() {
                        let Some(bytes) = queue
                            .upgrade()
                            .map(|q| std::mem::take(&mut *q.lock().unwrap()))
                        else {
                            break;
                        };
                        if !bytes.0.is_empty()
                            && writer
                                .write_all(&bytes.0)
                                .and_then(|_| writer.flush())
                                .is_err()
                        {
                            break;
                        }
                    }
                })?;
            Ok(Self { pending, wake })
        }

        pub(crate) fn send(&self, bytes: &[u8], input: bool) -> bool {
            let limit = if input { INPUT_LIMIT } else { REPLY_LIMIT };
            let mut pending = self.pending.lock().unwrap();
            let needed = pending.0.len().saturating_add(bytes.len());
            if needed > limit {
                return false;
            }
            if needed > pending.0.capacity() {
                // Drop (and wipe) the old allocation instead of reallocating.
                let mut larger = Batch(Vec::with_capacity(needed.next_power_of_two()));
                larger.0.extend_from_slice(&pending.0);
                *pending = larger;
            }
            pending.0.extend_from_slice(bytes);
            match self.wake.try_send(()) {
                Ok(()) | Err(TrySendError::Full(())) => true,
                Err(TrySendError::Disconnected(())) => {
                    *pending = Batch::default();
                    false
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::mpsc::{Receiver, Sender, channel};
        use std::time::Duration;

        struct Stalled(Sender<Vec<u8>>, Receiver<()>);

        impl Write for Stalled {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.send(bytes.to_vec()).unwrap();
                self.1.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        #[test]
        fn stalled_pipe_bounds_replies_and_preserves_ordered_input() {
            let (tx, writes) = channel();
            let (resume, rx) = channel();
            let writer = ConPtyWriter::new(Stalled(tx, rx)).unwrap();
            assert!(writer.send(b"first", false));
            assert_eq!(
                writes.recv_timeout(Duration::from_secs(5)).unwrap(),
                b"first"
            );
            let mut expected = vec![b'r'; REPLY_LIMIT];
            assert!(writer.send(&expected, false));
            assert!(!writer.send(b"excess reply", false));
            assert!(writer.send(b"a", true));
            assert!(!writer.send(&vec![b'x'; INPUT_LIMIT], true));
            assert!(writer.send(b"b", true));
            resume.send(()).unwrap();
            expected.extend_from_slice(b"ab");
            assert_eq!(
                writes.recv_timeout(Duration::from_secs(5)).unwrap(),
                expected
            );
            resume.send(()).unwrap();
        }

        #[cfg(windows)]
        #[test]
        fn oversized_bracketed_paste_sends_neither_bracket() {
            use crate::{PtyWriter, TermSize, Terminal};

            let (tx, writes) = channel();
            let (resume, rx) = channel();
            let writer = ConPtyWriter::new(Stalled(tx, rx)).unwrap();
            let mut term = Terminal::headless(TermSize { rows: 3, cols: 20 });
            term.writer = Some(PtyWriter::ConPty(writer));
            term.feed(b"\x1b[?2004h");
            assert!(term.input(b"first"));
            assert_eq!(
                writes.recv_timeout(Duration::from_secs(5)).unwrap(),
                b"first"
            );
            assert!(!term.paste(&"x".repeat(INPUT_LIMIT)));
            assert!(term.paste("next"));
            resume.send(()).unwrap();
            assert_eq!(
                writes.recv_timeout(Duration::from_secs(5)).unwrap(),
                b"\x1b[200~next\x1b[201~"
            );
            resume.send(()).unwrap();
        }
    }
}
