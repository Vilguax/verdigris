use std::io;
use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use verdigris_protocol::crypt::{SharedSecret, StreamCiphers};

const SEALED_PIECE: usize = 32 * 1024;

pub(crate) struct ClientStream {
    socket: TcpStream,
    ciphers: Option<StreamCiphers>,
    sealed: Vec<u8>,
}

impl ClientStream {
    pub(crate) fn new(socket: TcpStream) -> Self {
        ClientStream {
            socket,
            ciphers: None,
            sealed: Vec::new(),
        }
    }

    pub(crate) fn encrypt(&mut self, secret: &SharedSecret) {
        self.ciphers = Some(StreamCiphers::new(secret));
    }

    pub(crate) fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.socket.peer_addr()
    }

    pub(crate) async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.socket.read(buf).await?;
        self.open(&mut buf[..read]);
        Ok(read)
    }

    pub(crate) fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.socket.try_read(buf)?;
        self.open(&mut buf[..read]);
        Ok(read)
    }

    fn open(&mut self, bytes: &mut [u8]) {
        if let Some(ciphers) = &mut self.ciphers {
            ciphers.decrypt(bytes);
        }
    }

    pub(crate) async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(ciphers) = &mut self.ciphers else {
            return self.socket.write_all(bytes).await;
        };
        for piece in bytes.chunks(SEALED_PIECE) {
            self.sealed.clear();
            self.sealed.extend_from_slice(piece);
            ciphers.encrypt(&mut self.sealed);
            self.socket.write_all(&self.sealed).await?;
        }
        Ok(())
    }

    pub(crate) async fn flush(&mut self) -> io::Result<()> {
        self.socket.flush().await
    }

    pub(crate) async fn shutdown(&mut self) -> io::Result<()> {
        self.socket.shutdown().await
    }
}
