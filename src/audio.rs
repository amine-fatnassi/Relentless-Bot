//! A YouTube song as a file songbird can read: 1 MB pieces, the next one fetched ahead.
use crate::stream::{Streams, CHUNK};
use songbird::input::{core::io::MediaSource, AudioStream, Input, LiveInput};
use std::io::{Error, Read, Seek, SeekFrom};
use std::sync::{mpsc::sync_channel, Arc};
use std::time::Duration;

pub struct Remote {
    streams: Arc<Streams>,
    runtime: tokio::runtime::Handle,
    id: String,
    len: u64,
    position: u64,
    piece: (u64, Vec<u8>),
}

impl Remote {
    /// Waits for the start of the song; the rest follows in the background.
    pub async fn open(streams: Arc<Streams>, id: &str) -> Result<Remote, String> {
        let (bytes, len, _) = streams.chunk(id, 0).await.map_err(|e| e.message)?;
        if len > CHUNK {
            drop(streams.fetch_ahead(id, len, 1));
        }
        Ok(Remote { streams, runtime: tokio::runtime::Handle::current(), id: id.into(), len, position: 0, piece: (0, bytes) })
    }

    pub fn into_input(self) -> Input {
        Input::Live(LiveInput::Raw(AudioStream { input: Box::new(self) }), None)
    }

    /// Runs on songbird's own threads. Waiting on a channel, unlike `block_on`, can't panic inside the runtime.
    fn load(&mut self, index: u64) -> std::io::Result<()> {
        let (tx, rx) = sync_channel(1);
        let (streams, id) = (self.streams.clone(), self.id.clone());
        let more = (index + 1) * CHUNK < self.len;
        self.runtime.spawn(async move {
            let _ = tx.send(streams.chunk(&id, index).await);
            if more {
                let _ = streams.chunk(&id, index + 1).await;
            }
        });
        let (bytes, len, _) = rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| Error::other("The song stopped arriving"))?
            .map_err(|e| Error::other(e.message))?;
        if len != self.len {
            return Err(Error::other("The song changed on the server"));
        }
        self.piece = (index, bytes);
        Ok(())
    }
}

impl Read for Remote {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.position >= self.len {
            return Ok(0);
        }
        let index = self.position / CHUNK;
        if self.piece.0 != index {
            self.load(index)?;
        }
        let from = (self.position % CHUNK) as usize;
        let n = out.len().min(self.piece.1.len().saturating_sub(from));
        out[..n].copy_from_slice(&self.piece.1[from..from + n]);
        self.position += n as u64;
        Ok(n)
    }
}

impl Seek for Remote {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Err(Error::other("This stream only plays forward"))
    }
}

impl MediaSource for Remote {
    /// No: the decoder would read a seekable song end to end before its first sound.
    fn is_seekable(&self) -> bool {
        false
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}
