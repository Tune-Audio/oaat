//! A member of a multi-endpoint zone disappears: the remaining endpoints
//! must be told (`ZoneUpdate`), or a lone survivor keeps believing it is
//! grouped and keeps correcting its drift (dropping or repeating samples).
//! Real controller `Zone`, real endpoint transports, no audio device.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use oaat_controller::{ConnectedEndpoint, ControllerConfig, EndpointResponse, Zone};
use oaat_core::format::AudioFormat;
use oaat_core::message::EndpointCapabilities;
use oaat_endpoint::{EndpointConfig, EndpointEvent, EndpointTransport};
use tokio::sync::mpsc;

struct Endpoint {
    addr: SocketAddr,
    events: mpsc::Receiver<EndpointEvent>,
    task: tokio::task::JoinHandle<()>,
    control: mpsc::Sender<oaat_core::Message>,
}

async fn endpoint(id: &str) -> Endpoint {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let config = EndpointConfig {
        endpoint_id: id.into(),
        endpoint_name: id.into(),
        control_addr: addr,
        audio_addr: "127.0.0.1:0".parse().unwrap(),
        clock_addr: "127.0.0.1:0".parse().unwrap(),
        capabilities: EndpointCapabilities {
            pcm_max_rate: 192_000,
            pcm_max_bits: 32,
            dsd_max_rate: None,
            channels_max: 2,
            formats: vec![AudioFormat::PcmS16le],
            volume: None,
            gapless: false,
            seek: false,
        },
        buffer_size_ms: 1000,
        tls: false,
        defer_format_accept: false,
    };
    let (event_tx, events) = mpsc::channel(256);
    let (control, control_rx) = mpsc::channel(32);
    let task = tokio::spawn(async move {
        let _ = EndpointTransport::run(config, event_tx, control_rx).await;
    });
    let end = Instant::now() + Duration::from_secs(10);
    while tokio::net::TcpStream::connect(addr).await.is_err() {
        assert!(Instant::now() < end, "endpoint {id} does not listen");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Endpoint {
        addr,
        events,
        task,
        control,
    }
}

/// Waits for a `ZoneUpdated` whose member list is exactly `members`.
async fn wait_members(ep: &mut Endpoint, members: &[&str]) -> bool {
    let mut want: Vec<String> = members.iter().map(|s| s.to_string()).collect();
    want.sort();
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(ev) = ep.events.recv().await {
            if let EndpointEvent::ZoneUpdated {
                mut endpoint_ids, ..
            } = ev
            {
                endpoint_ids.sort();
                if endpoint_ids == want {
                    return true;
                }
            }
        }
        false
    })
    .await
    .unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_member_is_announced_to_the_survivor() {
    let mut a = endpoint("survivor-a").await;
    let b = endpoint("member-b").await;
    let config = ControllerConfig {
        controller_id: "controller-test".into(),
        controller_name: "controller test".into(),
        features: vec![],
        clock_port: 0,
        tls: false,
    };
    let mut zone = Zone::new("zone-1".into(), "Zone".into(), config);
    zone.add_endpoint(a.addr).await.unwrap();
    zone.add_endpoint(b.addr).await.unwrap();
    assert!(
        wait_members(&mut a, &["survivor-a", "member-b"]).await,
        "A must first learn it is grouped"
    );

    // B reports stats for a while, then answers many format proposals (one
    // per track): more than the controller's 32-slot response channel, which
    // a zone never drains during a stream. Then it dies abruptly: its
    // transport (and its connection) goes away.
    for _ in 0..40 {
        b.control
            .send(oaat_core::Message::StreamStats(
                oaat_core::message::StreamStats {
                    stream_id: "s".into(),
                    buffer_frames: 0,
                    drift_us: 0,
                    corrections_net_frames: 0,
                    packets_lost: 0,
                    packets_recovered: 0,
                    bit_perfect: true,
                    underruns: 0,
                },
            ))
            .await
            .unwrap();
    }
    for track in 0..40 {
        b.control
            .send(oaat_core::Message::FormatAccept(
                oaat_core::message::FormatAccept {
                    stream_id: format!("track-{track}"),
                },
            ))
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.task.abort();
    let end = Instant::now() + Duration::from_secs(10);
    let mut pruned = Vec::new();
    while pruned.is_empty() {
        assert!(Instant::now() < end, "B never seen dead");
        tokio::time::sleep(Duration::from_millis(50)).await;
        for id in zone.check_health() {
            zone.mark_disconnected(&id);
        }
        pruned = zone.prune_disconnected_and_notify().await;
    }
    assert_eq!(pruned, vec!["member-b".to_string()]);
    assert!(
        wait_members(&mut a, &["survivor-a"]).await,
        "the survivor was not told it is alone"
    );
}

fn stats() -> oaat_core::Message {
    stats_n(0)
}

fn stats_n(n: u64) -> oaat_core::Message {
    oaat_core::Message::StreamStats(oaat_core::message::StreamStats {
        stream_id: "s".into(),
        buffer_frames: n,
        drift_us: 0,
        corrections_net_frames: 0,
        packets_lost: 0,
        packets_recovered: 0,
        bit_perfect: true,
        underruns: 0,
    })
}

/// The reader never blocks, yet no negotiation reply is ever lost: stats
/// fill the channel first, then more replies arrive than it has room for;
/// a caller that reads late still gets every one of them.
#[tokio::test(flavor = "multi_thread")]
async fn negotiation_replies_are_never_lost() {
    let b = endpoint("member-b").await;
    let config = ControllerConfig {
        controller_id: "controller-test".into(),
        controller_name: "controller test".into(),
        features: vec![],
        clock_port: 0,
        tls: false,
    };
    let mut conn = ConnectedEndpoint::connect(&config, b.addr).await.unwrap();
    for _ in 0..40 {
        b.control.send(stats()).await.unwrap();
    }
    for track in 0..40 {
        b.control
            .send(oaat_core::Message::FormatReject(
                oaat_core::message::FormatReject {
                    stream_id: format!("track-{track}"),
                    reason: "test".into(),
                },
            ))
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(conn.is_reader_alive(), "the reader must not be stuck");
    let mut rejects = Vec::new();
    while rejects.len() < 40 {
        let reply = tokio::time::timeout(Duration::from_secs(5), conn.response_rx.recv())
            .await
            .expect("a negotiation reply was lost")
            .expect("channel closed");
        if let EndpointResponse::FormatReject(r) = reply {
            rejects.push(r.stream_id);
        }
    }
    let want: Vec<String> = (0..40).map(|t| format!("track-{t}")).collect();
    assert_eq!(rejects, want, "every reply, in order");
}

/// Replies and stats keep the order they arrived in: a stat is dropped or
/// delivered, never ahead of a reply sent before it.
#[tokio::test(flavor = "multi_thread")]
async fn replies_and_stats_keep_their_order() {
    let b = endpoint("member-b").await;
    let config = ControllerConfig {
        controller_id: "controller-test".into(),
        controller_name: "controller test".into(),
        features: vec![],
        clock_port: 0,
        tls: false,
    };
    let mut conn = ConnectedEndpoint::connect(&config, b.addr).await.unwrap();
    for i in 0..60u64 {
        b.control
            .send(oaat_core::Message::FormatReject(
                oaat_core::message::FormatReject {
                    stream_id: i.to_string(),
                    reason: "test".into(),
                },
            ))
            .await
            .unwrap();
        b.control.send(stats_n(i)).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut last_reject: Option<u64> = None;
    let mut rejects = 0;
    while rejects < 60 {
        let reply = tokio::time::timeout(Duration::from_secs(5), conn.response_rx.recv())
            .await
            .expect("a negotiation reply was lost")
            .expect("channel closed");
        match reply {
            EndpointResponse::FormatReject(r) => {
                let i: u64 = r.stream_id.parse().unwrap();
                assert_eq!(i, rejects, "replies in order");
                last_reject = Some(i);
                rejects += 1;
            }
            EndpointResponse::StreamStats(ss) => {
                assert!(
                    last_reject.is_some_and(|r| r >= ss.buffer_frames),
                    "stat {} delivered ahead of the reply sent before it",
                    ss.buffer_frames
                );
            }
            _ => {}
        }
    }
}
