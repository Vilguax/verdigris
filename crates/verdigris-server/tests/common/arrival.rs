use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Duration, timeout};

use verdigris_protocol::play::packet_ids::{clientbound, serverbound};
use verdigris_protocol::{build_compressed_packet, decode_compressed_frame, read_var_int};

const PATIENCE: Duration = Duration::from_secs(20);
const NEAR_CHUNKS: usize = 49;

pub async fn whole_view(stream: &mut TcpStream, buf: &mut Vec<u8>, threshold: usize) {
    let mut chunk = [0; 16 * 1024];
    let (mut start, mut chunks) = (0, 0);
    while chunks < NEAR_CHUNKS {
        if let Some((body, used)) = decode_compressed_frame(&buf[start..], threshold).unwrap() {
            start += used;
            match read_var_int(&body).unwrap().unwrap().0 {
                clientbound::LEVEL_CHUNK_WITH_LIGHT => chunks += 1,
                clientbound::CHUNK_BATCH_FINISHED => {
                    let pace = 64f32.to_be_bytes();
                    let id = serverbound::CHUNK_BATCH_RECEIVED;
                    let answer = build_compressed_packet(id, &pace, threshold).unwrap();
                    stream.write_all(&answer).await.unwrap();
                }
                _ => {}
            }
            continue;
        }
        let read = timeout(PATIENCE, stream.read(&mut chunk))
            .await
            .expect("vue incomplète")
            .unwrap();
        assert!(read > 0, "connexion fermée avant le terrain");
        buf.extend_from_slice(&chunk[..read]);
    }
}
