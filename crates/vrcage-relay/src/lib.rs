//! OSCQuery and OSC bridge between the sandbox and the host.
//!
//! Each half runs `vrchat_osc` in its own network namespace and mirrors the other
//! side's services as local proxies: the inner half announces VRChat on the host's
//! behalf, the host half announces host apps inside the sandbox. Packets cross as
//! [`proto::Msg`]s over one unix socket. Apps without OSCQuery use VRChat's standard
//! plain OSC ports, carried the same way.
//!
//! The inner half runs beside VRChat and is untrusted. The host half only sends to
//! services it discovered and verified itself (their OSCQuery tree fetch succeeded),
//! caps how many proxies the sandbox can create, and never opens or connects to
//! anything the inner half names, so other host services stay unreachable.

pub mod proto;
mod state;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::net::{UdpSocket, UnixStream};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use vrchat_osc::models::{OscNode, OscRootNode};
use vrchat_osc::rosc::{self, OscPacket};
use vrchat_osc::{ServiceType, VRChatOsc};

use proto::Msg;
use state::State;

/// Suffix on every proxy name, so a proxy never collides with the service it mirrors.
pub const PROXY_SUFFIX: &str = "-vrcage";
/// VRChat's standard plain OSC input port.
pub const OSC_IN: u16 = 9000;
/// VRChat's standard plain OSC output port.
pub const OSC_OUT: u16 = 9001;

/// The `relay` config section.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// VRChat's plain OSC input port.
    pub osc_in: u16,
    /// VRChat's plain OSC output port.
    pub osc_out: u16,
    /// Most proxies the inner half may make the host announce.
    pub max_proxies: usize,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if self.osc_in == 0 || self.osc_out == 0 || self.osc_in == self.osc_out {
            bail!("relay: osc_in and osc_out must be different nonzero ports");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Host,
    Inner,
}

impl Side {
    /// (port this half listens on for plain OSC, port it delivers plain OSC to).
    fn plain_ports(self) -> (u16, u16) {
        match self {
            Side::Host => (OSC_IN, OSC_OUT),
            Side::Inner => (OSC_OUT, OSC_IN),
        }
    }
}

/// Runs one half until the other closes the connection.
pub async fn run(side: Side, stream: UnixStream) -> Result<()> {
    let osc = Arc::new(VRChatOsc::new(None).await?);
    let (found_tx, mut found_rx) = mpsc::unbounded_channel();
    osc.on_connect(move |s| {
        let _ = found_tx.send(s);
    })
    .await;
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Msg>();
    let (tree_tx, mut tree_rx) = mpsc::unbounded_channel::<(String, SocketAddr, OscNode)>();
    let (mut rd, mut wr) = stream.into_split();
    // Reading lives in its own task: `proto::recv` is not cancel-safe, and as a
    // `select!` branch a half-read message would be dropped and the stream desynced.
    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<Result<Msg>>();
    let reader = tokio::spawn(async move {
        loop {
            let msg = proto::recv(&mut rd).await.transpose();
            let last = !matches!(msg, Some(Ok(_)));
            if let Some(msg) = msg
                && in_tx.send(msg).is_err()
            {
                break;
            }
            if last {
                break;
            }
        }
    });

    let (listen, deliver) = side.plain_ports();
    let plain = match UdpSocket::bind((Ipv4Addr::LOCALHOST, listen)).await {
        Ok(s) => Some(s),
        Err(e) => {
            warn!("plain OSC unavailable, port {listen} is taken: {e}");
            None
        }
    };
    let mut state = State::new(side);
    let mut buf = vec![0; 65536];

    loop {
        tokio::select! {
            Some(found) = found_rx.recv() => {
                let (service, query) = match found {
                    ServiceType::Osc(s) => (s, false),
                    ServiceType::OscQuery(s) => (s, true),
                    _ => continue,
                };
                let name = service.name().to_owned();
                if name.ends_with(PROXY_SUFFIX) {
                    continue;
                }
                if let Some((addr, query)) = state.discovered(&name, service.addr(), query) {
                    fetch(&osc, &tree_tx, name, addr, query);
                }
            }
            Some((name, osc_addr, tree)) = tree_rx.recv() => {
                state.verified(&name, osc_addr);
                proto::send(&mut wr, &Msg::ServiceUp { name, tree }).await?;
            }
            msg = in_rx.recv() => match msg.transpose()? {
                None => break,
                Some(Msg::ServiceUp { name, tree }) => {
                    if state.proxy_allowed(&name) {
                        proxy(&osc, &out_tx, &name, &tree).await;
                    } else {
                        warn!("proxy for {name} refused: limit reached");
                    }
                }
                Some(Msg::Osc { name, packet }) => match (state.target(&name), decode(&packet)) {
                    (Some(addr), Some(p)) => {
                        let _ = osc.send_to_addr(p, addr).await;
                    }
                    _ => debug!("dropped packet for unknown service {name}"),
                },
                Some(Msg::PlainOsc { packet }) => {
                    if let Some(s) = &plain {
                        let _ = s.send_to(&packet, (Ipv4Addr::LOCALHOST, deliver)).await;
                    }
                }
            },
            Some(msg) = out_rx.recv() => {
                refresh_on_avatar_change(&osc, &tree_tx, &state, &msg);
                proto::send(&mut wr, &msg).await?;
            }
            Ok((n, _)) = async { plain.as_ref().unwrap().recv_from(&mut buf).await }, if plain.is_some() => {
                let msg = Msg::PlainOsc { packet: buf[..n].to_vec() };
                refresh_on_avatar_change(&osc, &tree_tx, &state, &msg);
                proto::send(&mut wr, &msg).await?;
            }
        }
    }
    info!("relay connection closed");
    reader.abort();
    osc.shutdown().await;
    Ok(())
}

/// Fetches a service's OSCQuery tree in the background. Success is what makes it
/// a verified local service.
fn fetch(
    osc: &Arc<VRChatOsc>,
    tx: &mpsc::UnboundedSender<(String, SocketAddr, OscNode)>,
    name: String,
    osc_addr: SocketAddr,
    query: SocketAddr,
) {
    let (osc, tx) = (osc.clone(), tx.clone());
    tokio::spawn(async move {
        match osc.get_parameter_from_addr("/", query).await {
            Ok(tree) => {
                let _ = tx.send((name, osc_addr, tree));
            }
            Err(e) => debug!("ignoring {name}: no OSCQuery tree at {query}: {e}"),
        }
    });
}

/// Registers a local proxy for a service on the other side, or updates its tree in
/// place, so apps that already found the proxy keep its ports.
async fn proxy(osc: &VRChatOsc, out: &mpsc::UnboundedSender<Msg>, name: &str, tree: &OscNode) {
    let proxy_name = format!("{name}{PROXY_SUFFIX}");
    let root = tree
        .contents
        .values()
        .fold(OscRootNode::new(), |r, n| r.add_node(n.clone()));
    if osc.update_parameters(&proxy_name, root.clone()).await {
        return;
    }
    let (out, target) = (out.clone(), name.to_owned());
    let handler = move |p: OscPacket| {
        if let Ok(packet) = rosc::encoder::encode(&p) {
            let _ = out.send(Msg::Osc {
                name: target.clone(),
                packet,
            });
        }
    };
    match osc.register(&proxy_name, root, handler).await {
        Ok(()) => info!("proxying {name} as {proxy_name}"),
        Err(e) => warn!("could not register proxy {proxy_name}: {e}"),
    }
}

/// VRChat's tree changes with the avatar: refetch it when VRChat says so.
fn refresh_on_avatar_change(
    osc: &Arc<VRChatOsc>,
    tx: &mpsc::UnboundedSender<(String, SocketAddr, OscNode)>,
    state: &State,
    msg: &Msg,
) {
    let packet = match msg {
        Msg::Osc { packet, .. } | Msg::PlainOsc { packet } => packet,
        Msg::ServiceUp { .. } => return,
    };
    if state.side == Side::Inner && decode(packet).is_some_and(|p| mentions(&p, "/avatar/change")) {
        for (name, (osc_addr, query)) in state.vrchat_services() {
            fetch(osc, tx, name, osc_addr, query);
        }
    }
}

fn decode(packet: &[u8]) -> Option<OscPacket> {
    rosc::decoder::decode_udp(packet).ok().map(|(_, p)| p)
}

fn mentions(p: &OscPacket, addr: &str) -> bool {
    match p {
        OscPacket::Message(m) => m.addr == addr,
        OscPacket::Bundle(b) => b.content.iter().any(|p| mentions(p, addr)),
    }
}

#[test]
fn finds_messages_inside_bundles() {
    use rosc::{OscBundle, OscMessage, OscTime};
    let change = OscPacket::Message(OscMessage {
        addr: "/avatar/change".into(),
        args: vec![],
    });
    let bundle = OscPacket::Bundle(OscBundle {
        timetag: OscTime::from((0, 1)),
        content: vec![change],
    });
    assert!(mentions(&bundle, "/avatar/change"));
    assert!(!mentions(&bundle, "/chatbox/input"));
}
