#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    fpt::server::run().await
}
