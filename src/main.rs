#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _instance_lock = skript::instance_lock::InstanceLock::acquire()?;

    skript::hotkey::run().await
}
