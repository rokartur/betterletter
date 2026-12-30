//! One app for one home. What a second start is given goes to the one that runs already, over a socket beside the mail.

use std::io::{self, Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use async_channel::Sender;

const SOCKET: &str = "socket";
/// More than this is no list of files anyone chose.
const MOST: u64 = 1 << 20;
const PATIENCE: Duration = Duration::from_secs(2);

/// Gives `words` to the app that runs, and tells whether it took them.
pub fn hand_over(home: &Path, words: &[String]) -> bool {
    // It may have started a moment ago and not listen yet.
    (0..20).any(|again| {
        if again > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        UnixStream::connect(home.join(SOCKET)).is_ok_and(|there| say(there, words).is_ok())
    })
}

fn say(mut there: UnixStream, words: &[String]) -> io::Result<()> {
    there.set_read_timeout(Some(PATIENCE))?;
    there.set_write_timeout(Some(PATIENCE))?;
    there.write_all(&serde_json::to_vec(words)?)?;
    there.shutdown(std::net::Shutdown::Write)?;
    there.read_exact(&mut [0])
}

/// Passes on what later starts are given, for as long as the app runs. Only the one that holds the lock may call this: a
/// socket that is there already is then left from one that is gone.
pub fn listen(home: &Path, hand: Sender<Vec<String>>) -> io::Result<()> {
    let path = home.join(SOCKET);
    let _ = std::fs::remove_file(&path);
    let socket = UnixListener::bind(path)?;
    std::thread::Builder::new().name("starts".into()).spawn(move || {
        for there in socket.incoming() {
            let Ok(there) = there else {
                // Such as no free descriptors: that does not pass by asking at once.
                std::thread::sleep(PATIENCE);
                continue;
            };
            if let Err(error) = hear(there, &hand) {
                eprintln!("betterletter: {error}");
            }
        }
    })?;
    Ok(())
}

fn hear(mut there: UnixStream, hand: &Sender<Vec<String>>) -> io::Result<()> {
    there.set_read_timeout(Some(PATIENCE))?;
    there.set_write_timeout(Some(PATIENCE))?;
    let mut text = Vec::new();
    (&there).take(MOST).read_to_end(&mut text)?;
    let words = serde_json::from_slice(&text)?;
    hand.try_send(words).map_err(io::Error::other)?;
    there.write_all(&[1])
}

#[cfg(test)]
mod tests {
    use super::{SOCKET, hand_over, listen};

    #[test]
    fn a_second_start_gives_its_words_to_the_first() {
        let home = std::env::temp_dir().join(format!("betterletter-instance-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // One that crashed leaves its socket behind.
        drop(std::os::unix::net::UnixListener::bind(home.join(SOCKET)).unwrap());
        let (hand, handed) = async_channel::unbounded();
        listen(&home, hand).unwrap();
        // Rubbish does not stop it.
        std::io::Write::write_all(&mut std::os::unix::net::UnixStream::connect(home.join(SOCKET)).unwrap(), b"{").unwrap();
        let words = ["mailto:zażółć@example.org".to_string(), "/a b.eml".to_string()];
        assert!(hand_over(&home, &words));
        assert_eq!(handed.try_recv().unwrap(), words);
        assert!(hand_over(&home, &[]));
        assert!(handed.try_recv().unwrap().is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }
}
