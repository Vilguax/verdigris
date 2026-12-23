use std::future::poll_fn;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use verdigris_protocol::crypt::{SharedSecret, StreamCiphers};

const KEPT_CAPACITY: usize = 256 * 1024;

pub(crate) struct ClientStream {
    socket: TcpStream,
    ciphers: Option<StreamCiphers>,
    waiting: Vec<u8>,
    gone: usize,
}

impl ClientStream {
    pub(crate) fn new(socket: TcpStream) -> Self {
        ClientStream {
            socket,
            ciphers: None,
            waiting: Vec::new(),
            gone: 0,
        }
    }

    pub(crate) fn encrypt(&mut self, secret: &SharedSecret) {
        self.ciphers = Some(StreamCiphers::new(secret));
    }

    pub(crate) fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.socket.peer_addr()
    }

    pub(crate) async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = poll_fn(|cx| {
            if let Poll::Ready(Err(err)) = self.poll_waiting(cx) {
                return Poll::Ready(Err(err));
            }
            let mut into = ReadBuf::new(buf);
            ready!(Pin::new(&mut self.socket).poll_read(cx, &mut into))?;
            Poll::Ready(Ok(into.filled().len()))
        })
        .await?;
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
        self.keep(bytes);
        poll_fn(|cx| match self.poll_waiting(cx) {
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            _ => Poll::Ready(Ok(())),
        })
        .await
    }

    fn keep(&mut self, bytes: &[u8]) {
        if self.gone * 2 >= self.waiting.len() {
            self.waiting.drain(..self.gone);
            self.gone = 0;
        }
        let start = self.waiting.len();
        self.waiting.extend_from_slice(bytes);
        if let Some(ciphers) = &mut self.ciphers {
            ciphers.encrypt(&mut self.waiting[start..]);
        }
    }

    fn poll_waiting(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.gone < self.waiting.len() {
            let rest = &self.waiting[self.gone..];
            match ready!(Pin::new(&mut self.socket).poll_write(cx, rest))? {
                0 => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                count => self.gone += count,
            }
        }
        self.gone = 0;
        self.waiting.clear();
        self.waiting.shrink_to(KEPT_CAPACITY);
        Poll::Ready(Ok(()))
    }

    pub(crate) async fn flush(&mut self) -> io::Result<()> {
        poll_fn(|cx| self.poll_waiting(cx)).await?;
        self.socket.flush().await
    }

    pub(crate) async fn shutdown(&mut self) -> io::Result<()> {
        self.flush().await?;
        self.socket.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, TcpSocket};
    use tokio::time::{Duration, timeout};

    use super::*;

    const PIECE: usize = 100_003;
    const PIECES: usize = 80;
    const PATIENCE: Duration = Duration::from_secs(20);

    async fn slow_pair() -> (ClientStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(8 * 1024).unwrap();
        let addr = listener.local_addr().unwrap();
        let (peer, accepted) = tokio::join!(socket.connect(addr), listener.accept());
        (ClientStream::new(accepted.unwrap().0), peer.unwrap())
    }

    fn piece(index: usize) -> Vec<u8> {
        (0..PIECE).map(|at| (at * 7 + index * 13) as u8).collect()
    }

    async fn fill(stream: &mut ClientStream) {
        for index in 0..PIECES {
            timeout(PATIENCE, stream.write_all(&piece(index)))
                .await
                .expect("écriture bloquée par un client qui ne lit pas")
                .unwrap();
        }
        assert!(stream.waiting.len() - stream.gone > PIECE);
    }

    async fn receive(mut peer: TcpStream, mut ciphers: Option<StreamCiphers>) -> TcpStream {
        let mut received = vec![0; PIECE];
        for index in 0..PIECES {
            peer.read_exact(&mut received).await.unwrap();
            if let Some(ciphers) = &mut ciphers {
                ciphers.decrypt(&mut received);
            }
            assert!(received == piece(index), "morceau {index}");
        }
        peer
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_never_blocks_a_write() {
        for secret in [None, Some(SharedSecret::new([7; 16]))] {
            let (mut stream, peer) = slow_pair().await;
            if let Some(secret) = &secret {
                stream.encrypt(secret);
            }
            fill(&mut stream).await;
            let ciphers = secret.as_ref().map(StreamCiphers::new);
            let reader = tokio::spawn(receive(peer, ciphers));
            timeout(PATIENCE, stream.flush()).await.unwrap().unwrap();
            assert!(stream.waiting.is_empty() && stream.waiting.capacity() <= KEPT_CAPACITY);
            reader.await.unwrap();
        }
    }

    #[tokio::test]
    async fn waiting_bytes_leave_while_the_server_reads() {
        let (mut stream, peer) = slow_pair().await;
        fill(&mut stream).await;
        let reader = tokio::spawn(async move {
            let mut peer = receive(peer, None).await;
            peer.write_all(b"fini").await.unwrap();
            peer
        });
        let mut answer = [0; 16];
        let read = timeout(PATIENCE, stream.read(&mut answer)).await.unwrap();
        assert_eq!(&answer[..read.unwrap()], b"fini");
        assert!(stream.waiting.is_empty());
        reader.await.unwrap();
    }

    #[tokio::test]
    async fn closing_sends_what_was_waiting() {
        let (mut stream, peer) = slow_pair().await;
        fill(&mut stream).await;
        let reader = tokio::spawn(async move {
            let mut peer = receive(peer, None).await;
            peer.read(&mut [0; 16]).await.unwrap()
        });
        timeout(PATIENCE, stream.shutdown()).await.unwrap().unwrap();
        assert_eq!(reader.await.unwrap(), 0);
    }
}
