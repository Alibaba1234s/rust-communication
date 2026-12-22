use rc_proto::{DEFAULT_TCP_PORT, DEFAULT_UDP_PORT};

#[tokio::main]
async fn main() {
    let tcp_addr = format!("0.0.0.0:{DEFAULT_TCP_PORT}");
    let udp_addr = format!("0.0.0.0:{DEFAULT_UDP_PORT}");
    println!("Rust Communication Sunucusu başlatılıyor -> TCP {tcp_addr} | UDP {udp_addr}");
    if let Err(e) = rc_server::run_server(&tcp_addr, &udp_addr, "Rust Communication".to_string()).await
    {
        eprintln!("Sunucu hatası: {e}");
    }
}
