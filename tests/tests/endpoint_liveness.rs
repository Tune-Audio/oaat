//! A connection that never says Hello must not hold the endpoint's single
//! session slot: the next controller gets in once the Hello timeout expires.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::sync::mpsc;

use oaat_controller::{ConnectedEndpoint, ControllerConfig};
use oaat_core::Message;
use oaat_core::format::AudioFormat;
use oaat_core::message::EndpointCapabilities;
use oaat_endpoint::{EndpointConfig, EndpointEvent, EndpointTransport};

fn capabilities() -> EndpointCapabilities {
    EndpointCapabilities {
        pcm_max_rate: 192000,
        pcm_max_bits: 24,
        dsd_max_rate: None,
        channels_max: 2,
        formats: vec![AudioFormat::PcmS16le],
        volume: None,
        gapless: true,
        seek: true,
    }
}

async fn spawn_endpoint() -> (
    mpsc::Sender<Message>,
    SocketAddr,
    mpsc::Receiver<EndpointEvent>,
) {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let control_addr = tcp.local_addr().unwrap();
    drop(tcp);

    let ep_config = EndpointConfig {
        endpoint_id: "liveness-ep".into(),
        endpoint_name: "Liveness Test Endpoint".into(),
        control_addr,
        audio_addr: "127.0.0.1:0".parse().unwrap(),
        clock_addr: "127.0.0.1:0".parse().unwrap(),
        capabilities: capabilities(),
        buffer_size_ms: 1000,
        tls: false,
        defer_format_accept: false,
    };
    let (event_tx, event_rx) = mpsc::channel(64);
    let (ctrl_tx, ctrl_rx) = mpsc::channel(32);
    tokio::spawn(async move {
        EndpointTransport::run(ep_config, event_tx, ctrl_rx)
            .await
            .ok();
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    (ctrl_tx, control_addr, event_rx)
}

fn controller_config() -> ControllerConfig {
    ControllerConfig {
        controller_id: "liveness-ctrl".into(),
        controller_name: "Liveness Controller".into(),
        features: vec![],
        clock_port: 9742,
        tls: false,
    }
}

#[tokio::test]
async fn a_silent_connection_does_not_hold_the_session_slot() {
    let (_ctrl_tx, control_addr, mut event_rx) = spawn_endpoint().await;

    // A peer that connects and never says Hello (a probe, a half-open
    // socket, a controller that died right after connecting).
    let _silent = tokio::net::TcpStream::connect(control_addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Without a bound on the Hello wait, this controller would queue behind
    // the silent peer forever.
    let endpoint = tokio::time::timeout(
        Duration::from_secs(10),
        ConnectedEndpoint::connect(&controller_config(), control_addr),
    )
    .await
    .expect("the silent connection still holds the session slot")
    .unwrap();
    assert_eq!(endpoint.info.endpoint_id, "liveness-ep");

    let connected = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match event_rx.recv().await {
                Some(EndpointEvent::Connected { .. }) => return true,
                Some(_) => continue,
                None => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(
        connected,
        "the application must hear about the real controller"
    );
}
