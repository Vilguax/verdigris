use verdigris_server::{init_logging, serve};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    init_logging();
    serve(std::env::args().nth(1).as_deref()).await
}
