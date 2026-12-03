use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

use crate::protocol::{JsonRpcRequest, VdpResponse};
use crate::{VdpRequest, VdpServerChannel};

pub struct VdpServer;

impl VdpServer {
    /// Start the VDP WebSocket server on a background thread.
    /// Returns immediately. The server runs until the process exits.
    pub fn start(port: u16, channel: VdpServerChannel) -> Result<()> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        tracing::info!("VDP server starting on ws://{}", addr);

        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("Failed to create VDP tokio runtime");

            rt.block_on(async move {
                if let Err(e) = run_server(addr, channel).await {
                    tracing::error!("VDP server error: {}", e);
                }
            });
        });

        Ok(())
    }
}

async fn run_server(addr: SocketAddr, channel: VdpServerChannel) -> Result<()> {
    let listener = TcpListener::bind(addr).await?;
    tracing::info!("VDP server listening on ws://{}", addr);

    // Accept one connection at a time (simple model for AI tool)
    let mut next_request_id = 0;
    loop {
        let (stream, peer) = listener.accept().await?;
        tracing::info!("VDP client connected: {}", peer);
        channel.client_connected.store(true, Ordering::Relaxed);
        if let Err(e) = handle_connection(stream, &channel, &mut next_request_id).await {
            tracing::warn!("VDP connection closed: {}", e);
        }
        channel.client_connected.store(false, Ordering::Relaxed);
        tracing::info!("VDP client disconnected: {}", peer);
    }
}

async fn handle_connection(
    stream: TcpStream,
    channel: &VdpServerChannel,
    next_request_id: &mut u64,
) -> Result<()> {
    let ws_stream = tokio_tungstenite::accept_async(stream).await?;
    let (mut write, mut read) = ws_stream.split();

    while let Some(msg) = read.next().await {
        let msg = msg?;
        match msg {
            Message::Text(text) => {
                // Parse JSON-RPC request
                let rpc_req: JsonRpcRequest = match serde_json::from_str(&text) {
                    Ok(req) => req,
                    Err(e) => {
                        let error = VdpResponse::error(
                            serde_json::Value::Null,
                            -32700,
                            format!("Parse error: {}", e),
                        );
                        let json = serde_json::to_string(&error)?;
                        write.send(Message::Text(json.into())).await?;
                        continue;
                    }
                };

                let response =
                    forward_request(channel, rpc_req, next_request_id, Duration::from_secs(5))?;
                let json = serde_json::to_string(&response)?;
                write.send(Message::Text(json.into())).await?;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    Ok(())
}

fn forward_request(
    channel: &VdpServerChannel,
    request: JsonRpcRequest,
    next_request_id: &mut u64,
    timeout: Duration,
) -> Result<VdpResponse> {
    // Clients can reuse their JSON-RPC IDs after reconnecting. The game
    // channel may still contain a reply to a request that timed out.
    let game_id = serde_json::Value::from(*next_request_id);
    *next_request_id = next_request_id.wrapping_add(1);
    channel.sender.send(VdpRequest {
        id: game_id.clone(),
        method: request.method,
        params: request.params,
    })?;
    let start = Instant::now();
    while let Some(remaining) = timeout.checked_sub(start.elapsed()) {
        let Ok(mut response) = channel.receiver.recv_timeout(remaining) else {
            break;
        };
        if response.id == game_id {
            response.id = request.id;
            return Ok(response);
        }
    }
    Ok(VdpResponse::error(
        request.id,
        -32000,
        "Timeout waiting for game response",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn late_probe_reply_cannot_satisfy_a_reconnected_clients_probe() -> Result<()> {
        let (game, server) = crate::create_channel();
        let mut next_request_id = 0;
        let probe = || JsonRpcRequest {
            jsonrpc: None,
            id: json!(1),
            method: "engine.info".into(),
            params: json!({}),
        };
        let timeout = forward_request(&server, probe(), &mut next_request_id, Duration::ZERO)?;
        assert_eq!(timeout.id, json!(1));
        assert!(timeout.error.is_some());

        let first_request = game.receiver.recv()?;
        game.sender
            .send(VdpResponse::success(first_request.id, json!("late")))?;
        let responder = std::thread::spawn(move || {
            let request = game.receiver.recv()?;
            game.sender
                .send(VdpResponse::success(request.id, json!("ready")))?;
            Ok::<_, anyhow::Error>(())
        });

        let reply = forward_request(
            &server,
            probe(),
            &mut next_request_id,
            Duration::from_secs(1),
        )?;
        responder.join().expect("game responder")?;
        assert_eq!(reply.id, json!(1));
        assert_eq!(reply.result, Some(json!("ready")));
        Ok(())
    }
}
