//! irohprobe listen            prints an address and answers forever
//! irohprobe connect ADDR MODE measures; MODE: direct | relay | id
use std::time::{Duration, Instant};

use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, RelayMode, TransportAddr};

const ALPN: &[u8] = b"arc/0";

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::main]
async fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().collect();
    match args[1].as_str() {
        "listen" => {
            let start = Instant::now();
            let mut builder = Endpoint::builder(presets::N0).alpns(vec![ALPN.to_vec()]);
            if args.get(2).is_some_and(|it| it == "alone") {
                builder = builder.relay_mode(RelayMode::Disabled);
            }
            let ep = builder.bind().await?;
            eprintln!("bound after {:?}", start.elapsed());
            if args.get(2).is_none() {
                match tokio::time::timeout(Duration::from_secs(15), ep.online()).await {
                    Ok(()) => eprintln!("online after {:?}", start.elapsed()),
                    Err(_) => eprintln!("no relay in 15 s"),
                }
            }
            println!("{}", serde_json::to_string(&ep.addr())?);
            while let Some(incoming) = ep.accept().await {
                tokio::spawn(async move {
                    let Ok(conn) = incoming.await else { return };
                    while let Ok((mut to, mut from)) = conn.accept_bi().await {
                        let _ = tokio::io::copy(&mut from, &mut to).await;
                        let _ = to.finish();
                    }
                });
            }
        }
        "connect" => {
            let mut addr: EndpointAddr = serde_json::from_str(&args[2])?;
            let mode = args[3].as_str();
            addr.addrs.retain(|it| match mode {
                "direct" => matches!(it, TransportAddr::Ip(_)),
                "relay" => matches!(it, TransportAddr::Relay(_)),
                _ => false,
            });
            let mut times = Vec::new();
            for _ in 0..7 {
                let start = Instant::now();
                let mut builder = Endpoint::builder(presets::N0);
                if mode == "direct" {
                    builder = builder.relay_mode(RelayMode::Disabled);
                }
                // As one call of arc: everything begins anew.
                let ep = builder.bind().await?;
                let bound = start.elapsed();
                let conn = ep.connect(addr.clone(), ALPN).await?;
                let connected = start.elapsed();
                let (mut to, mut from) = conn.open_bi().await?;
                to.write_all(b"ping").await?;
                to.finish()?;
                from.read_to_end(16).await?;
                let answered = start.elapsed();
                conn.close(0u32.into(), b"");
                let closing = Instant::now();
                ep.close().await;
                println!("{mode}: bound {bound:?}, connected {connected:?}, answered {answered:?}, closed in {:?}", closing.elapsed());
                times.push(answered);
            }
            times.sort();
            println!("{mode}: median {:?}, slowest {:?}", times[times.len() / 2], times.last().unwrap());
        }
        _ => panic!(),
    }
    Ok(())
}
